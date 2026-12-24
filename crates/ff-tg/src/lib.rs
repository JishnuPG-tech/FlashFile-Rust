use bytes::Bytes;
use dashmap::DashMap;
use ff_core::{FfError, Result};
use futures::Stream;
use grammers_client::{types::Downloadable, Client, Config as TgConfig, InitParams};
use grammers_session::Session;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

impl ByteRange {
    /// Parse an HTTP `Range: bytes=START-END` header against `total_size`.
    pub fn parse(header: Option<&str>, total_size: u64) -> Result<Self> {
        if total_size == 0 {
            return Ok(Self { start: 0, end: 0 });
        }
        let Some(raw) = header else {
            return Ok(Self {
                start: 0,
                end: total_size - 1,
            });
        };
        let spec = raw
            .strip_prefix("bytes=")
            .ok_or_else(|| FfError::InvalidRange(raw.to_string()))?;
        let (s, e) = spec
            .split_once('-')
            .ok_or_else(|| FfError::InvalidRange(raw.to_string()))?;

        let start = if s.is_empty() {
            let suffix: u64 = e
                .parse()
                .map_err(|_| FfError::InvalidRange(raw.to_string()))?;
            total_size.saturating_sub(suffix)
        } else {
            s.parse()
                .map_err(|_| FfError::InvalidRange(raw.to_string()))?
        };

        let end = if e.is_empty() || s.is_empty() {
            total_size - 1
        } else {
            e.parse::<u64>()
                .map_err(|_| FfError::InvalidRange(raw.to_string()))?
                .min(total_size - 1)
        };

        if start > end || start >= total_size {
            return Err(FfError::InvalidRange(raw.to_string()));
        }
        Ok(Self { start, end })
    }

    pub fn len(&self) -> u64 {
        self.end - self.start + 1
    }
}

pub struct ClientSlot {
    pub client: Client,
    pub active_streams: AtomicUsize,
}

#[derive(Clone)]
pub struct ClientPool {
    slots: Arc<DashMap<usize, Arc<ClientSlot>>>,
}

impl ClientPool {
    pub fn new() -> Self {
        Self {
            slots: Arc::new(DashMap::new()),
        }
    }

    pub async fn connect_bot(&self, index: usize, api_id: i32, api_hash: &str, token: &str) -> Result<()> {
        let session = Session::load_file_or_create(format!("ff_client_{index}.session"))
            .map_err(|e| FfError::Telegram(e.to_string()))?;
        let client = Client::connect(TgConfig {
            session,
            api_id,
            api_hash: api_hash.to_string(),
            params: InitParams::default(),
        })
        .await
        .map_err(|e| FfError::Telegram(e.to_string()))?;

        if !client
            .is_authorized()
            .await
            .map_err(|e| FfError::Telegram(e.to_string()))?
        {
            client
                .bot_sign_in(token)
                .await
                .map_err(|e| FfError::Telegram(e.to_string()))?;
        }

        self.slots.insert(
            index,
            Arc::new(ClientSlot {
                client,
                active_streams: AtomicUsize::new(0),
            }),
        );
        Ok(())
    }

    /// Pick the least-loaded client in the pool.
    pub fn least_loaded(&self) -> Result<Arc<ClientSlot>> {
        self.slots
            .iter()
            .min_by_key(|entry| entry.value().active_streams.load(Ordering::Relaxed))
            .map(|entry| Arc::clone(entry.value()))
            .ok_or_else(|| FfError::Telegram("No Telegram clients available in pool".into()))
    }

    pub fn client_count(&self) -> usize {
        self.slots.len()
    }
}

/// Bounded chunk stream (4 chunks max in flight) to keep RAM < 5 MB per stream.
pub fn bounded_chunk_stream(
    rx: mpsc::Receiver<std::result::Result<Bytes, std::io::Error>>,
) -> Pin<Box<dyn Stream<Item = std::result::Result<Bytes, std::io::Error>> + Send>> {
    Box::pin(futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }))
}

/// Spawn a bounded background task that streams `[range.start..=range.end]` from Telegram.
pub async fn stream_message_range(
    slot: Arc<ClientSlot>,
    bin_channel: i64,
    message_id: i32,
    range: ByteRange,
    chunk_size: usize,
) -> Result<mpsc::Receiver<std::result::Result<Bytes, std::io::Error>>> {
    let chat = resolve_bin_channel(&slot.client, bin_channel)
        .await
        .ok_or_else(|| {
            tracing::error!("BIN_CHANNEL {bin_channel} not found in bot dialogs");
            FfError::NotFound("BIN_CHANNEL chat not found".into())
        })?;

    let msgs = slot
        .client
        .get_messages_by_id(&chat, &[message_id])
        .await
        .map_err(|e| {
            tracing::error!("get_messages_by_id({message_id}) failed: {e}");
            FfError::Telegram(e.to_string())
        })?;

    let msg = msgs
        .into_iter()
        .next()
        .flatten()
        .ok_or_else(|| {
            tracing::error!("Message {message_id} not found in BIN_CHANNEL {bin_channel}");
            FfError::NotFound("Message not found in BIN_CHANNEL".into())
        })?;

    let media = msg
        .media()
        .ok_or_else(|| FfError::NotFound("Message has no downloadable media".into()))?;

    let (tx, rx) = mpsc::channel(4);
    slot.active_streams.fetch_add(1, Ordering::Relaxed);

    tokio::spawn(async move {
        let _guard = StreamGuard {
            slot: Arc::clone(&slot),
        };

        let downloadable = Downloadable::Media(media);
        let mut current_offset = range.start;
        let mut remaining = range.len();
        let mut retries = 0u8;

        while remaining > 0 {
            let mut download = slot
                .client
                .iter_download(&downloadable)
                .skip_chunks((current_offset / chunk_size as u64) as i32)
                .chunk_size(chunk_size as i32);
            let mut first_offset = (current_offset % chunk_size as u64) as usize;
            let mut retry_needed = false;

            while remaining > 0 {
                match download.next().await {
                    Ok(Some(chunk)) => {
                        retries = 0;
                        let slice = if first_offset > 0 {
                            let start = first_offset.min(chunk.len());
                            first_offset = 0;
                            &chunk[start..]
                        } else {
                            &chunk[..]
                        };
                        let take = (remaining as usize).min(slice.len());
                        if take > 0 {
                            if tx
                                .send(Ok(Bytes::copy_from_slice(&slice[..take])))
                                .await
                                .is_err()
                            {
                                return;
                            }
                            remaining -= take as u64;
                            current_offset += take as u64;
                        }
                    }
                    Ok(None) => return,
                    Err(e) => {
                        retries += 1;
                        if retries <= 5 {
                            tracing::warn!("Stream chunk error at offset {current_offset} (retry {retries}/5): {e}");
                            tokio::time::sleep(std::time::Duration::from_millis(300 * retries as u64)).await;
                            retry_needed = true;
                            break;
                        } else {
                            let _ = tx
                                .send(Err(std::io::Error::new(
                                    std::io::ErrorKind::Other,
                                    e.to_string(),
                                )))
                                .await;
                            return;
                        }
                    }
                }
            }
            if !retry_needed {
                break;
            }
        }
    });

    Ok(rx)
}

struct StreamGuard {
    slot: Arc<ClientSlot>,
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.slot.active_streams.fetch_sub(1, Ordering::Relaxed);
    }
}

pub async fn resolve_bin_channel(
    client: &Client,
    bin_channel: i64,
) -> Option<grammers_client::types::Chat> {
    static BIN_CHAT_CACHE: tokio::sync::OnceCell<grammers_client::types::Chat> =
        tokio::sync::OnceCell::const_new();
    if let Some(cached) = BIN_CHAT_CACHE.get() {
        return Some(cached.clone());
    }
    use grammers_tl_types as tl;
    let raw_id = bin_channel
        .to_string()
        .strip_prefix("-100")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or_else(|| bin_channel.abs());

    let req = tl::functions::channels::GetChannels {
        id: vec![tl::enums::InputChannel::Channel(tl::types::InputChannel {
            channel_id: raw_id,
            access_hash: 0,
        })],
    };
    if let Ok(tl::enums::messages::Chats::Chats(chats)) = client.invoke(&req).await {
        if let Some(chat) = chats.chats.into_iter().next() {
            let resolved = grammers_client::types::Chat::from_raw(chat);
            let _ = BIN_CHAT_CACHE.set(resolved.clone());
            return Some(resolved);
        }
    }
    None
}

/// Check if `user_id` is a member of `channel_id` (returns `true` if member or on lookup error).
pub async fn is_channel_member(client: &Client, channel_id: i64, user_id: i64) -> bool {
    use grammers_tl_types as tl;
    let raw_cid = channel_id
        .to_string()
        .strip_prefix("-100")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or_else(|| channel_id.abs());

    let req = tl::functions::channels::GetParticipant {
        channel: tl::enums::InputChannel::Channel(tl::types::InputChannel {
            channel_id: raw_cid,
            access_hash: 0,
        }),
        participant: tl::enums::InputPeer::User(tl::types::InputPeerUser {
            user_id,
            access_hash: 0,
        }),
    };
    match client.invoke(&req).await {
        Ok(_) => true,
        Err(e) => !e.to_string().contains("USER_NOT_PARTICIPANT"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_byte_range_parse() {
        assert_eq!(
            ByteRange::parse(None, 1000).unwrap(),
            ByteRange { start: 0, end: 999 }
        );
        assert_eq!(
            ByteRange::parse(Some("bytes=100-199"), 1000).unwrap(),
            ByteRange { start: 100, end: 199 }
        );
        assert_eq!(
            ByteRange::parse(Some("bytes=500-"), 1000).unwrap(),
            ByteRange { start: 500, end: 999 }
        );
    }
}
