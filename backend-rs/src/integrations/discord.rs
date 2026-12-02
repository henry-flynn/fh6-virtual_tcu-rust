use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct DiscordRpc {
    pub client_id: &'static str,
    enabled: Mutex<bool>,
    last_update: Mutex<f64>,
}

impl DiscordRpc {
    pub const DISCORD_CLIENT_ID: &'static str = "";

    pub fn new() -> Self {
        Self {
            client_id: Self::DISCORD_CLIENT_ID,
            enabled: Mutex::new(false),
            last_update: Mutex::new(0.0),
        }
    }

    fn now_epoch_s() -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    pub fn update(&self, _mode: &str, _shift_count: u64, _speed_kmh: f64) {
        if self.client_id.is_empty() || !*self.enabled.lock().expect("enabled lock poisoned") {
            return;
        }
        let now = Self::now_epoch_s();
        let mut last = self.last_update.lock().expect("last_update lock poisoned");
        if (now - *last) < 15.0 {
            return;
        }
        *last = now;
    }

    pub fn close(&self) {
        *self.enabled.lock().expect("enabled lock poisoned") = false;
    }
}

impl Default for DiscordRpc {
    fn default() -> Self {
        Self::new()
    }
}
