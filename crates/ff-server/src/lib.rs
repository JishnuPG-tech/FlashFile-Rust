use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Json, Response},
    routing::get,
    Router,
};
use ff_core::Config;
use ff_db::Database;
use ff_tg::{bounded_chunk_stream, stream_message_range, ByteRange, ClientPool};
use serde_json::json;
use std::sync::Arc;
use tower_http::{cors::CorsLayer, services::ServeDir};

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: Database,
    pub tg_pool: ClientPool,
}

pub fn build_router(state: AppState) -> Router {
    let mut router = Router::new()
        .route("/health", get(health_handler))
        .route("/dl/{hash}", get(download_handler))
        .route("/f/{hash}", get(download_handler))
        .route("/f/{hash}/{_name}", get(download_handler_with_name))
        .route("/watch/{hash}", get(watch_handler))
        .route("/watch/f/{hash}", get(watch_handler))
        .route("/watch/f/{hash}/{_name}", get(watch_handler_with_name))
        .layer(CorsLayer::permissive())
        .with_state(state);

    if std::path::Path::new("webapp/dist").exists() {
        router = router.fallback_service(ServeDir::new("webapp/dist"));
    }

    router
}

async fn health_handler(State(state): State<AppState>) -> impl IntoResponse {
    Json(json!({
        "status": "ok",
        "service": "FlashFile-Rust",
        "tg_clients": state.tg_pool.client_count(),
    }))
}

async fn download_handler(
    State(state): State<AppState>,
    Path(hash): Path<String>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let Ok(Some(file)) = state.db.get_file(&hash).await else {
        return (StatusCode::NOT_FOUND, "File not found").into_response();
    };

    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());
    let Ok(range) = ByteRange::parse(range_hdr, file.file_size) else {
        return (StatusCode::RANGE_NOT_SATISFIABLE, "Invalid Range").into_response();
    };

    let status = if range_hdr.is_some() {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };

    let Ok(slot) = state.tg_pool.least_loaded() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "No Telegram clients available").into_response();
    };

    let Ok(rx) = stream_message_range(
        slot,
        state.config.bin_channel,
        file.message_id,
        range,
        state.config.chunk_size,
    )
    .await
    else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Failed to start stream").into_response();
    };

    let mut resp = Response::new(Body::from_stream(bounded_chunk_stream(rx)));
    *resp.status_mut() = status;
    let hdrs = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&file.mime_type) {
        hdrs.insert(header::CONTENT_TYPE, v);
    }
    hdrs.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(v) = HeaderValue::from_str(&range.len().to_string()) {
        hdrs.insert(header::CONTENT_LENGTH, v);
    }
    if range_hdr.is_some() {
        let cr = format!("bytes {}-{}/{}", range.start, range.end, file.file_size);
        if let Ok(v) = HeaderValue::from_str(&cr) {
            hdrs.insert(header::CONTENT_RANGE, v);
        }
    }
    let cd = format!("attachment; filename=\"{}\"", file.file_name);
    if let Ok(v) = HeaderValue::from_str(&cd) {
        hdrs.insert(header::CONTENT_DISPOSITION, v);
    }
    resp
}

async fn download_handler_with_name(
    state: State<AppState>,
    Path((hash, _name)): Path<(String, String)>,
    headers: HeaderMap,
) -> impl IntoResponse {
    download_handler(state, Path(hash), headers).await
}

async fn watch_handler_with_name(
    state: State<AppState>,
    Path((hash, _name)): Path<(String, String)>,
) -> impl IntoResponse {
    watch_handler(state, Path(hash)).await
}

async fn watch_handler(
    State(state): State<AppState>,
    Path(hash): Path<String>,
) -> impl IntoResponse {
    let Ok(Some(file)) = state.db.get_file(&hash).await else {
        return (StatusCode::NOT_FOUND, Html("<h1>404 - File Not Found</h1>".to_string()))
            .into_response();
    };
    let dl_url = format!("{}/f/{}/{}", state.config.base_url(), file.hash, file.file_name);
    if let Ok(tpl) = tokio::fs::read_to_string("templates/req.html").await {
        let rendered = tpl
            .replace("{{file_name}}", &file.file_name)
            .replace("{{file_url}}", &dl_url)
            .replace("{{file_size}}", &ff_core::utils::human_bytes(file.file_size));
        return Html(rendered).into_response();
    }
    let html = format!(
        "<!DOCTYPE html><html><head><title>{}</title></head><body style='background:#0b0f19;color:#fff;font-family:sans-serif;text-align:center;padding:2rem;'><h2>{}</h2><video controls autoplay style='max-width:90%;max-height:75vh;' src='{}'></video><p><a href='{}' style='color:#38bdf8;'>Direct Download</a></p></body></html>",
        file.file_name, file.file_name, dl_url, dl_url
    );
    Html(html).into_response()
}
