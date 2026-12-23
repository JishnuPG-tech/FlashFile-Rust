use crate::{FfError, Result};
use serde::Deserialize;
use std::env;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub api_id: i32,
    pub api_hash: String,
    pub bot_token: String,
    pub multi_tokens: Vec<String>,
    pub bin_channel: i64,
    pub database_url: String,
    pub database_name: String,
    pub owner_id: i64,
    pub port: u16,
    pub bind_address: String,
    pub fqdn: String,
    pub has_ssl: bool,
    pub force_channel_id: Option<i64>,
    pub token_timeout: u64,
    pub shortener_api: Option<String>,
    pub shortener_site: Option<String>,
    pub max_concurrent_streams_per_client: usize,
    pub chunk_size: usize,
}

impl Config {
    /// Load configuration from `config.env`, `.env`, or process environment variables.
    pub fn from_env() -> Result<Self> {
        let _ = dotenvy::from_filename("config.env");
        let _ = dotenvy::dotenv();

        let api_id = env_parse::<i32>("API_ID")?;
        let api_hash = env_req("API_HASH")?;
        let bot_token = env_req("BOT_TOKEN")?;
        let bin_channel = env_parse::<i64>("BIN_CHANNEL")?;
        let database_url = env::var("DATABASE_URL")
            .or_else(|_| env::var("MONGODB_URI"))
            .map_err(|_| FfError::Config("DATABASE_URL or MONGODB_URI is required".into()))?;
        let database_name = env::var("DATABASE_NAME").unwrap_or_else(|_| "FlashFile".into());
        let owner_id = env_parse::<i64>("OWNER_ID").unwrap_or(0);
        let port = env_parse::<u16>("PORT").unwrap_or(8080);
        let bind_address = env::var("BIND_ADDRESS").unwrap_or_else(|_| "0.0.0.0".into());
        let fqdn = env::var("FQDN").unwrap_or_else(|_| format!("localhost:{port}"));
        let has_ssl = env::var("HAS_SSL")
            .map(|v| matches!(v.to_lowercase().as_str(), "true" | "1" | "yes"))
            .unwrap_or(true);

        let multi_tokens = env::var("MULTI_TOKENS")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();

        let force_channel_id = env::var("FORCE_CHANNEL_ID")
            .ok()
            .and_then(|v| v.trim().parse::<i64>().ok())
            .filter(|&id| id != 0);

        let token_timeout = env_parse::<u64>("TOKEN_TIMEOUT").unwrap_or(0);
        let shortener_api = env::var("SHORTENER_API").ok().filter(|s| !s.is_empty());
        let shortener_site = env::var("SHORTENER_SITE").ok().filter(|s| !s.is_empty());

        Ok(Self {
            api_id,
            api_hash,
            bot_token,
            multi_tokens,
            bin_channel,
            database_url,
            database_name,
            owner_id,
            port,
            bind_address,
            fqdn,
            has_ssl,
            force_channel_id,
            token_timeout,
            shortener_api,
            shortener_site,
            max_concurrent_streams_per_client: 8,
            chunk_size: 512 * 1024, // 512 KB bounded chunks for < 5 MB RAM/stream
        })
    }

    pub fn base_url(&self) -> String {
        let scheme = if self.has_ssl { "https" } else { "http" };
        let host = self
            .fqdn
            .trim()
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_end_matches('/');
        format!("{scheme}://{host}")
    }
}

fn env_req(key: &str) -> Result<String> {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| FfError::Config(format!("Missing required env var: {key}")))
}

fn env_parse<T: std::str::FromStr>(key: &str) -> Result<T> {
    let raw = env_req(key)?;
    raw.parse::<T>()
        .map_err(|_| FfError::Config(format!("Invalid value for {key}: {raw}")))
}
