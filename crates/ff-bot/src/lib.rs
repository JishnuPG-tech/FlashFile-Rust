use chrono::Utc;
use dashmap::DashSet;
use ff_core::{
    utils::{format_duration, human_bytes, random_token},
    Config, Result,
};
use ff_db::{Database, FileRecord};
use ff_tg::ClientPool;
use grammers_client::{
    button, reply_markup,
    types::{Media, Message},
    Client, InputMessage, Update,
};
use std::sync::Arc;
use std::time::Instant;
use tracing::{error, info};

pub async fn run_bot(config: Arc<Config>, db: Database, pool: ClientPool) -> Result<()> {
    info!(
        "Starting FlashFile-Rust bot with {} Telegram client(s)",
        pool.client_count()
    );

    let start_time = Instant::now();
    let slot = pool.least_loaded()?;
    let client = slot.client.clone();
    let batch_users: Arc<DashSet<i64>> = Arc::new(DashSet::new());

    loop {
        match client.next_update().await {
            Ok(Update::NewMessage(msg)) if !msg.outgoing() => {
                let client = client.clone();
                let config = Arc::clone(&config);
                let db = db.clone();
                let pool = pool.clone();
                let batch_users = Arc::clone(&batch_users);
                tokio::spawn(async move {
                    handle_update(client, config, db, pool, batch_users, start_time, msg).await;
                });
            }
            Ok(_) => {}
            Err(e) => {
                error!("Telegram update error: {e}");
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
    }
}

async fn handle_update(
    client: Client,
    config: Arc<Config>,
    db: Database,
    pool: ClientPool,
    batch_users: Arc<DashSet<i64>>,
    start_time: Instant,
    msg: Message,
) {
                let text = msg.text().trim().to_string();
                let sender_id = msg.sender().map(|s| s.id()).unwrap_or(0);
                let _ = db.upsert_user(sender_id).await;

                if db.is_banned(sender_id).await.unwrap_or(false) && sender_id != config.owner_id {
                    let _ = msg.reply("You are banned from using this bot.").await;
                    return;
                }

                if text == "/start" {
                    let first_name = msg
                        .sender()
                        .map(|s| s.name().to_string())
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| "there".to_string());
                    let welcome = format!(
                        "👋 Welcome, {first_name}!\n\n\
I'm FlashFile ⚡\n\
I convert your Telegram files into direct high-speed download links (for Chrome, IDM, or any browser) and provide instant 4K streaming.\n\n\
How to use:\n\
1. Send or forward any file to me to get instant download & stream links.\n\
2. In groups, reply to a file with /link.\n\n\
📢 Updates Channel: @flashfilez\n\
🛠️ Developer: @JishnuPG-tech\n\n\
» Use /help for all commands & pro tips.\n\n\
Send or forward a file to begin!"
                    );
                    let _ = msg.reply(welcome).await;
                } else if text == "/help" {
                    let _ = msg
                        .reply("Commands:\n/start - Welcome\n/ping - Check status\n/status (/stats) - Server stats\n/about - Bot info\n/dc - Datacenter info\n/batch (/b) - Toggle batch mode\n/help - Show help\n\nSend any document, video, or audio to generate a link.")
                        .await;
                } else if text == "/about" {
                    let _ = msg
                        .reply(InputMessage::html(
                            "⚡ <b>FlashFile-Rust</b>\n\nHigh-speed Telegram File-to-Link & 4K Streaming Server written in Rust.\n\n📢 Updates: @flashfilez\n🛠️ Developer: @JishnuPG-tech"
                        ))
                        .await;
                } else if text == "/dc" {
                    let dc_info = format!("Your Telegram ID: `{sender_id}`\nBot Pool Clients: `{}`", pool.client_count());
                    let _ = msg.reply(dc_info).await;
                } else if text == "/ping" {
                    let _ = msg.reply("Pong! FlashFile-Rust is running.").await;
                } else if text == "/speedtest" && sender_id == config.owner_id {
                    let t0 = Instant::now();
                    let ok = reqwest::get("https://speed.cloudflare.com/__down?bytes=5000000")
                        .await
                        .map(|r| r.status().is_success())
                        .unwrap_or(false);
                    let secs = t0.elapsed().as_secs_f64().max(0.001);
                    let mbps = (5.0 * 8.0) / secs;
                    let reply = if ok {
                        format!("Speedtest: {mbps:.2} Mbps (5 MB in {secs:.2}s)")
                    } else {
                        "Speedtest failed.".to_string()
                    };
                    let _ = msg.reply(reply).await;
                } else if text == "/status" || text == "/stats" {
                    let uptime = format_duration(start_time.elapsed().as_secs());
                    let users = db.count_users().await.unwrap_or(0);
                    let files = db.count_files().await.unwrap_or(0);
                    let reply = format!(
                        "FlashFile-Rust Status\nUptime: {uptime}\nUsers: {users}\nFiles: {files}\nTG Clients: {}",
                        pool.client_count()
                    );
                    let _ = msg.reply(reply).await;
                } else if text == "/batch" || text == "/b" {
                    if batch_users.contains(&sender_id) {
                        batch_users.remove(&sender_id);
                        let _ = msg.reply("Batch mode disabled.").await;
                    } else {
                        batch_users.insert(sender_id);
                        let _ = msg.reply("Batch mode enabled. Send multiple files, then send /batch again to stop.").await;
                    }
                } else if sender_id == config.owner_id && text.starts_with("/ban ") {
                    if let Ok(uid) = text.trim_start_matches("/ban ").trim().parse::<i64>() {
                        let _ = db.set_banned(uid, true).await;
                        let _ = msg.reply(format!("Banned user {uid}.")).await;
                    }
                } else if sender_id == config.owner_id && text.starts_with("/unban ") {
                    if let Ok(uid) = text.trim_start_matches("/unban ").trim().parse::<i64>() {
                        let _ = db.set_banned(uid, false).await;
                        let _ = msg.reply(format!("Unbanned user {uid}.")).await;
                    }
                } else if sender_id == config.owner_id && text.starts_with("/authorize ") {
                    if let Ok(uid) = text.trim_start_matches("/authorize ").trim().parse::<i64>() {
                        let _ = db.set_authorized(uid, true).await;
                        let _ = msg.reply(format!("Authorized user `{uid}`.")).await;
                    }
                } else if sender_id == config.owner_id && text.starts_with("/deauthorize ") {
                    if let Ok(uid) = text.trim_start_matches("/deauthorize ").trim().parse::<i64>() {
                        let _ = db.set_authorized(uid, false).await;
                        let _ = msg.reply(format!("Deauthorized user `{uid}`.")).await;
                    }
                } else if sender_id == config.owner_id && text == "/listauth" {
                    let ids = db.list_authorized().await.unwrap_or_default();
                    let _ = msg.reply(format!("Authorized users ({}): {:?}", ids.len(), ids)).await;
                } else if sender_id == config.owner_id && (text == "/preview_milestone" || text == "/post_milestone") {
                    let users = db.count_users().await.unwrap_or(0);
                    let files = db.count_files().await.unwrap_or(0);
                    let m = format!("⚡ <b>FlashFile Weekly Milestone</b>\n\n👥 Total Users: <code>{users}</code>\n📁 Total Files: <code>{files}</code>\n🚀 Powered by @flashfilezbot");
                    let _ = msg.reply(InputMessage::html(m)).await;
                } else if sender_id == config.owner_id && (text == "/ott_status" || text == "/post_ott") {
                    let _ = msg.reply("🎬 OTT Autopilot is active. Send or forward any OTT release to generate instant links.").await;
                } else if text == "/link" {
                    if let Ok(Some(replied)) = msg.get_reply().await {
                        if let Some(media) = replied.media() {
                            handle_media(&client, &config, &db, &replied, media, sender_id).await;
                        } else {
                            let _ = msg.reply("Reply to a file/media message with /link.").await;
                        }
                    } else {
                        let _ = msg.reply("Reply to a file/media message with /link.").await;
                    }
                } else if sender_id == config.owner_id && text == "/users" {
                    let users = db.count_users().await.unwrap_or(0);
                    let _ = msg.reply(format!("Total users: {users}")).await;
                } else if sender_id == config.owner_id && text == "/restart" {
                    let _ = msg.reply("Restarting FlashFile-Rust...").await;
                    std::process::exit(0);
                } else if sender_id == config.owner_id && text == "/test_channel" {
                    match ff_tg::resolve_bin_channel(&client, config.bin_channel).await {
                        Some(_) => {
                            let _ = msg.reply(format!("BIN_CHANNEL `{}` is reachable.", config.bin_channel)).await;
                        }
                        None => {
                            let _ = msg.reply(format!("BIN_CHANNEL `{}` NOT found.", config.bin_channel)).await;
                        }
                    }
                } else if sender_id == config.owner_id && text.starts_with("/shell ") {
                    let cmd = text.trim_start_matches("/shell ").trim().to_string();
                    let out = tokio::process::Command::new("sh")
                        .arg("-c")
                        .arg(&cmd)
                        .output()
                        .await;
                    let reply = match out {
                        Ok(o) => {
                            let stdout = String::from_utf8_lossy(&o.stdout);
                            let stderr = String::from_utf8_lossy(&o.stderr);
                            let combined = format!("{stdout}{stderr}");
                            let trimmed: String = combined.chars().take(3800).collect();
                            if trimmed.is_empty() {
                                "(no output)".to_string()
                            } else {
                                trimmed
                            }
                        }
                        Err(e) => format!("Shell error: {e}"),
                    };
                    let _ = msg.reply(reply).await;
                } else if sender_id == config.owner_id && text.starts_with("/broadcast ") {
                    let body = text.trim_start_matches("/broadcast ").trim().to_string();
                    let ids = db.list_user_ids().await.unwrap_or_default();
                    let _ = msg.reply(format!("Broadcasting to {} users...", ids.len())).await;
                    // Broadcast asynchronously
                    let c = client.clone();
                    tokio::spawn(async move {
                        for uid in ids {
                            if let Ok(Some(chat)) = c.resolve_username(&uid.to_string()).await {
                                let _ = c.send_message(&chat, body.as_str()).await;
                            }
                        }
                    });
                } else if let Some(media) = msg.media() {
                    if let Some(fc_id) = config.force_channel_id {
                        if sender_id != config.owner_id
                            && !ff_tg::is_channel_member(&client, fc_id, sender_id).await
                        {
                            let join_url = std::env::var("FORCE_CHANNEL_URL")
                                .unwrap_or_else(|_| "https://t.me/flashfilez".to_string());
                            let markup = reply_markup::inline(vec![vec![button::url(
                                "📢 Join Channel",
                                join_url,
                            )]]);
                            let _ = msg
                                .reply(
                                    InputMessage::text(
                                        "📢 FlashFile Official Hub: 🔒 Join this channel to use the bot.",
                                    )
                                    .reply_markup(&markup),
                                )
                                .await;
                            return;
                        }
                    }
                    handle_media(&client, &config, &db, &msg, media, sender_id).await;
                }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

async fn handle_media(
    client: &Client,
    config: &Config,
    db: &Database,
    msg: &Message,
    media: Media,
    sender_id: i64,
) {
    let hash = random_token(8);
    let (file_name, file_size, mime_type) = match &media {
        Media::Document(doc) => (
            if doc.name().is_empty() {
                format!("file_{hash}")
            } else {
                doc.name().to_string()
            },
            doc.size() as u64,
            doc.mime_type()
                .unwrap_or("application/octet-stream")
                .to_string(),
        ),
        Media::Photo(photo) => (
            format!("photo_{}.jpg", photo.id()),
            photo.size() as u64,
            "image/jpeg".to_string(),
        ),
        _ => (
            format!("media_{hash}"),
            0,
            "application/octet-stream".to_string(),
        ),
    };

    // Forward to BIN_CHANNEL if resolvable, otherwise fallback to original message ID
    let stored_msg_id = match ff_tg::resolve_bin_channel(client, config.bin_channel).await {
        Some(bin_chat) => match msg.forward_to(&bin_chat).await {
            Ok(fwd) => fwd.id(),
            Err(_) => msg.id(),
        },
        None => msg.id(),
    };

    let record = FileRecord {
        hash: hash.clone(),
        file_unique_id: hash.clone(),
        public_hash: hash.clone(),
        canonical_message_id: stored_msg_id,
        message_id: stored_msg_id,
        file_name: file_name.clone(),
        file_size,
        mime_type,
        owner_id: sender_id,
        created_at: Utc::now(),
    };

    if let Err(e) = db.save_file(record).await {
        error!("Failed to save file record: {e}");
        let _ = msg.reply("Failed to save file metadata.").await;
        return;
    }

    let base = config.base_url();
    let url_name = file_name.replace(' ', "%20").replace('&', "%26");
    let dl_url = shorten_if_configured(config, &format!("{base}/f/{hash}/{url_name}")).await;
    let watch_url = format!("{base}/watch/f/{hash}/{url_name}");
    let safe_name = escape_html(&file_name);

    if let Some(bin_chat) = ff_tg::resolve_bin_channel(client, config.bin_channel).await {
        let sender_name = escape_html(
            &msg.sender()
                .map(|s| s.name().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "User".to_string()),
        );
        let log_text = format!(
            "<blockquote>👤 <b>Source:</b> <a href=\"tg://user?id={sender_id}\">{sender_name}</a>\n\
🆔 <b>ID:</b> <code>{sender_id}</code></blockquote>\n\n\
🚀 <b>Download:</b> <code>{}</code>\n\n\
🖥️ <b>Stream:</b> <code>{}</code>",
            escape_html(&dl_url),
            escape_html(&watch_url)
        );
        let _ = client
            .send_message(
                &bin_chat,
                InputMessage::html(log_text).reply_to(Some(stored_msg_id)),
            )
            .await;
    }
    let reply = format!(
        "⚡ <b>FlashFile</b>\n\n\
<blockquote><b>File:</b> <code>{safe_name}</code>\n\
<b>Size:</b> <code>{}</code></blockquote>\n\n\
🔗 <b>Direct Download Link:</b>\n\
<code>{}</code>\n\n\
▶️ <b>Instant Stream Link:</b>\n\
<code>{}</code>\n\n\
• High-Speed Resumable • Chrome, IDM & VLC Ready\n\
• Powered by @flashfilezbot",
        human_bytes(file_size),
        escape_html(&dl_url),
        escape_html(&watch_url)
    );
    let markup = reply_markup::inline(vec![vec![
        button::url("📥 Fast Download", dl_url.clone()),
        button::url("▶️ Stream Online", watch_url.clone()),
    ]]);
    if let Err(e) = msg
        .reply(InputMessage::html(reply).reply_markup(&markup))
        .await
    {
        error!("Failed to send file link reply: {e}");
    }
}

async fn shorten_if_configured(config: &Config, url: &str) -> String {
    let (Some(site), Some(api)) = (&config.shortener_site, &config.shortener_api) else {
        return url.to_string();
    };
    let endpoint = format!("https://{site}/api?api={api}&url={url}");
    if let Ok(resp) = reqwest::get(&endpoint).await {
        if let Ok(json) = resp.json::<serde_json::Value>().await {
            if let Some(short) = json.get("shortenedUrl").and_then(|v| v.as_str()) {
                return short.to_string();
            }
        }
    }
    url.to_string()
}
