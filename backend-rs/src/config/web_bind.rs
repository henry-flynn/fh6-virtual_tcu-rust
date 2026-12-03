use std::io;

use serde_json::{json, Value};

use crate::config::constants::Cfg;
use crate::config::store::ConfigStore;

/// Validate bind host string (local-only: strictly `127.0.0.1`).
pub fn valid_bind_host(host: &str) -> bool {
    host.trim() == Cfg::WEB_HOST
}

pub fn resolve_bind(config: &ConfigStore) -> (String, u16) {
    let port = config
        .get_i64("web_port", Cfg::WEB_PORT as i64)
        .clamp(1024, 65535) as u16;
    (Cfg::WEB_HOST.to_string(), port)
}

pub fn client_host(_bind_host: &str) -> &str {
    Cfg::WEB_HOST
}

pub fn web_urls(config: &ConfigStore) -> Value {
    let (bind_host, port) = resolve_bind(config);
    let local = format!("http://{bind_host}:{port}");
    let mut obj = serde_json::Map::new();
    obj.insert("bind_host".into(), Value::from(bind_host));
    obj.insert("port".into(), Value::from(port));
    obj.insert("local".into(), Value::from(local));
    Value::Object(obj)
}

pub fn format_startup_urls(config: &ConfigStore) -> Vec<String> {
    let (bind_host, port) = resolve_bind(config);
    vec![format!("http://{bind_host}:{port}")]
}

pub fn network_status(config: &ConfigStore) -> Value {
    let mut obj = match web_urls(config) {
        Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    let udp_port = config.get_i64("udp_port", Cfg::UDP_PORT as i64);
    obj.insert("udp_port".into(), json!(udp_port));
    Value::Object(obj)
}

pub fn bind_error_hint(err: &io::Error) -> String {
    match err.raw_os_error() {
        Some(98) | Some(10048) | Some(10013) => {
            "port already in use - quit other Virtual TCU instances or choose another port in settings".to_string()
        }
        _ => err.to_string(),
    }
}
