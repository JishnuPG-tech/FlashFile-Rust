use chrono::Utc;
use ff_core::{utils::random_token, Config, Result};
use ff_db::{Database, FileRecord};
use ff_tg::ClientPool;
use grammers_client::Update;
use std::sync::Arc;
use tracing::{error, info};

pub async fn run_bot(config: Arc<Config>, db: Database, pool: ClientPool) -> Result<()> {
    info!(
        "Starting FlashFile-Rust bot with {} Telegram client(s)",
        pool.client_count()
    );

    let slot = pool.least_loaded()?;
    let client = slot.client.clone();

    loop {
        match client.next_update().await {
            Ok(Update::NewMessage(msg)) if !msg.outgoing() => {
                let text = msg.text().trim().to_string();
                let sender_id = msg.sender().map(|s| s.id()).unwrap_or(0);
                let _ = db.upsert_user(sender_id).await;

                if text == "/start" {
                    let _ = msg
                        .reply("Welcome to FlashFile-Rust! Send any file to get a high-speed stream & download link.")
                        .await;
                } else if text == "/help" {
                    let _ = msg
                        .reply("Commands:\n/start - Welcome\n/ping - Check status\n/help - Show help\n\nSend any document, video, or audio to generate a link.")
                        .await;
                } else if text == "/ping" {
                    let _ = msg.reply("Pong! FlashFile-Rust is running.").await;
                } else if msg.media().is_some() {
                    let hash = random_token(8);
                    let record = FileRecord {
                        hash: hash.clone(),
                        message_id: msg.id(),
                        file_name: format!("file_{hash}"),
                        file_size: 0,
                        mime_type: "application/octet-stream".to_string(),
                        owner_id: sender_id,
                        created_at: Utc::now(),
                    };
                    if let Err(e) = db.save_file(record).await {
                        error!("Failed to save file record: {e}");
                        let _ = msg.reply("Failed to save file metadata.").await;
                    } else {
                        let base = config.base_url();
                        let reply = format!(
                            "Direct Download: {base}/dl/{hash}\nWatch Online: {base}/watch/{hash}"
                        );
                        let _ = msg.reply(reply).await;
                    }
                }
            }
            Ok(_) => {}
            Err(e) => {
                error!("Telegram update error: {e}");
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
    }
}
