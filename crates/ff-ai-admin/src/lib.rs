use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAdminConfig {
    pub enabled: bool,
    pub jellyfin_url: Option<String>,
    pub omniroute_url: Option<String>,
}

impl Default for AiAdminConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            jellyfin_url: None,
            omniroute_url: None,
        }
    }
}
