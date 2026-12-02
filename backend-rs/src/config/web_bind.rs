use std::io;
use std::net::UdpSocket;

use serde_json::{json, Value};

use crate::config::constants::Cfg;
use crate::config::store::ConfigStore;

/// Validate an IPv4 bind host string (`0.0.0.0`, `127.0.0.1`, or dotted quad `0..=255`).
pub fn valid_bind_host(host: &str) -> bool {
    let host = host.trim();
    if host == "0.0.0.0" || host == "127.0.0.1" {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|part| part.parse::<u8>().is_ok())
}

pub fn resolve_bind(config: &ConfigStore) -> (String, u16) {
    let raw_host = config.get_str("web_host", Cfg::WEB_HOST);
    let trimmed = raw_host.trim();
    let host = if valid_bind_host(trimmed) {
        trimmed.to_string()
    } else {
        Cfg::WEB_HOST.to_string()
    };
    let port = config
        .get_i64("web_port", Cfg::WEB_PORT as i64)
        .clamp(1024, 65535) as u16;
    (host, port)
}

pub fn client_host(bind_host: &str) -> &str {
    if bind_host == "0.0.0.0" || bind_host == "::" {
        "127.0.0.1"
    } else {
        bind_host
    }
}

pub fn local_lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let addr = sock.local_addr().ok()?;
    Some(addr.ip().to_string())
}

pub fn web_urls(config: &ConfigStore) -> Value {
    let (bind_host, port) = resolve_bind(config);
    let local = format!("http://127.0.0.1:{port}");
    let mut obj = serde_json::Map::new();
    obj.insert("bind_host".into(), Value::from(bind_host.clone()));
    obj.insert("port".into(), Value::from(port));
    obj.insert("local".into(), Value::from(local));
    if bind_host == "0.0.0.0" {
        if let Some(lan_ip) = local_lan_ip() {
            obj.insert("lan".into(), Value::from(format!("http://{lan_ip}:{port}")));
        }
    } else if bind_host != "127.0.0.1" {
        obj.insert("lan".into(), Value::from(format!("http://{bind_host}:{port}")));
    }
    Value::Object(obj)
}

pub fn format_startup_urls(config: &ConfigStore) -> Vec<String> {
    let info = web_urls(config);
    let port = info.get("port").and_then(|v| v.as_u64()).unwrap_or(8765);
    let bind_host = info
        .get("bind_host")
        .and_then(|v| v.as_str())
        .unwrap_or("127.0.0.1");
    let local = info
        .get("local")
        .and_then(|v| v.as_str())
        .unwrap_or("http://127.0.0.1:8765");
    let mut lines = vec![local.to_string()];
    if let Some(lan) = info.get("lan").and_then(|v| v.as_str()) {
        if lan != local {
            lines.push(format!("{lan} (LAN)"));
            return lines;
        }
    }
    if bind_host == "0.0.0.0" {
        lines.push(format!("0.0.0.0:{port} (all interfaces)"));
    }
    lines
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
