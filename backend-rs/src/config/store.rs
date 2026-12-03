use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde_json::{Map, Value};

use crate::config::constants::defaults_map;
use crate::config::web_bind::valid_bind_host;
use crate::paths;

pub struct ConfigStore {
    pub path: PathBuf,
    data: RwLock<Map<String, Value>>,
}

fn value_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::Number(n) => n.to_string(),
        Value::Null => "None".to_string(),
        _ => v.to_string(),
    }
}

fn coerce_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) => {
            matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "t" | "y" | "yes")
        }
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i != 0
            } else if let Some(u) = n.as_u64() {
                u != 0
            } else if let Some(f) = n.as_f64() {
                f != 0.0
            } else {
                false
            }
        }
        Value::Null => false,
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn coerce_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| f as i64),
        Value::Bool(b) => Some(if *b { 1 } else { 0 }),
        _ => None,
    }
}

fn coerce_float(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

impl ConfigStore {
    pub fn new(path: Option<PathBuf>) -> Self {
        let resolved = path.unwrap_or_else(paths::config_file);
        let store = Self {
            path: resolved,
            data: RwLock::new(defaults_map()),
        };
        store.load();
        store
    }

    pub fn from_path(path: impl AsRef<Path>) -> Self {
        Self::new(Some(path.as_ref().to_path_buf()))
    }

    fn write_locked(&self, map: &Map<String, Value>) {
        match serde_json::to_string_pretty(map) {
            Ok(text) => {
                if let Err(e) = paths::atomic_write_str(&self.path, &text) {
                    println!("[Config] save failed: {e}");
                }
            }
            Err(e) => println!("[Config] save failed: {e}"),
        }
    }

    pub fn save(&self) {
        let guard = self.data.read().expect("ConfigStore lock poisoned");
        self.write_locked(&guard);
    }

    pub fn load(&self) {
        if !self.path.exists() {
            self.save();
            return;
        }
        let defaults = defaults_map();
        let parsed: Result<Value, String> = fs::read_to_string(&self.path)
            .map_err(|e| e.to_string())
            .and_then(|txt| {
                let clean = txt.strip_prefix('\u{feff}').unwrap_or(&txt);
                serde_json::from_str::<Value>(clean).map_err(|e| e.to_string())
            });

        let stored_obj = match parsed {
            Ok(Value::Object(obj)) => obj,
            Ok(_) => {
                println!("[Config] load failed, using defaults: root is not a JSON object");
                self.archive_corrupt();
                self.save();
                return;
            }
            Err(e) => {
                println!("[Config] load failed, using defaults: {e}");
                self.archive_corrupt();
                self.save();
                return;
            }
        };

        let mut data = defaults.clone();
        let mut new_keys_added = false;

        for (k, default_v) in &defaults {
            let Some(raw_v) = stored_obj.get(k) else {
                new_keys_added = true;
                continue;
            };
            let coerced: Option<Value> = if default_v.is_string() {
                Some(Value::String(value_to_string(raw_v)))
            } else if default_v.is_boolean() {
                Some(Value::Bool(coerce_bool(raw_v)))
            } else if default_v.is_i64() || default_v.is_u64() {
                coerce_int(raw_v).map(Value::from)
            } else if default_v.is_f64() {
                coerce_float(raw_v).and_then(serde_json::Number::from_f64).map(Value::Number)
            } else {
                None
            };
            match coerced {
                Some(v) => {
                    data.insert(k.clone(), v);
                }
                None => {
                    println!("[Config] invalid value for {k:?}, using default");
                }
            }
        }

        let host = data
            .get("web_host")
            .map(value_to_string)
            .unwrap_or_default()
            .trim()
            .to_string();
        if !valid_bind_host(&host) {
            println!("[Config] invalid web_host {host:?}, using default");
            data.insert("web_host".into(), defaults["web_host"].clone());
            new_keys_added = true;
        }

        let port = data
            .get("web_port")
            .and_then(coerce_int)
            .unwrap_or_else(|| defaults["web_port"].as_i64().unwrap_or(8765));
        if !(1024..=65535).contains(&port) {
            println!("[Config] invalid web_port {port}, using default");
            data.insert("web_port".into(), defaults["web_port"].clone());
            new_keys_added = true;
        }

        let udp_port = data
            .get("udp_port")
            .and_then(coerce_int)
            .unwrap_or_else(|| defaults["udp_port"].as_i64().unwrap_or(5555));
        if !(1..=65535).contains(&udp_port) {
            println!("[Config] invalid udp_port {udp_port}, using default");
            data.insert("udp_port".into(), defaults["udp_port"].clone());
            new_keys_added = true;
        }

        let raw_mode = data
            .get("current_mode")
            .map(value_to_string)
            .unwrap_or_default();
        let upper_mode = raw_mode.to_ascii_uppercase();
        if upper_mode == "DYNAMIC" {
            println!("[Config] DYNAMIC mode removed, migrating current_mode to COMFORT");
            data.insert("current_mode".into(), Value::String("COMFORT".into()));
            new_keys_added = true;
        } else if matches!(
            upper_mode.as_str(),
            "COMFORT" | "RACE" | "DRIFT" | "OFFROAD" | "MANUAL"
        ) {
            if raw_mode != upper_mode {
                data.insert("current_mode".into(), Value::String(upper_mode));
                new_keys_added = true;
            }
        } else {
            println!("[Config] invalid current_mode {upper_mode:?}, using default");
            data.insert("current_mode".into(), defaults["current_mode"].clone());
            new_keys_added = true;
        }

        {
            let mut guard = self.data.write().expect("ConfigStore lock poisoned");
            *guard = data;
            if new_keys_added {
                self.write_locked(&guard);
                println!("[Config] new settings added - file updated");
            }
        }
    }

    fn archive_corrupt(&self) {
        let corrupt = self.path.with_extension("json.corrupt");
        let _ = fs::rename(&self.path, corrupt);
    }

    pub fn reset(&self) {
        let mut guard = self.data.write().expect("ConfigStore lock poisoned");
        *guard = defaults_map();
        self.write_locked(&guard);
    }

    pub fn data_snapshot(&self) -> Map<String, Value> {
        self.data.read().expect("ConfigStore lock poisoned").clone()
    }

    pub fn replace_all_and_save(&self, next: Map<String, Value>) {
        let mut guard = self.data.write().expect("ConfigStore lock poisoned");
        *guard = next;
        self.write_locked(&guard);
    }

    pub fn get_value(&self, key: &str) -> Option<Value> {
        self.data
            .read()
            .expect("ConfigStore lock poisoned")
            .get(key)
            .cloned()
    }

    pub fn get_bool(&self, key: &str, default: bool) -> bool {
        self.data
            .read()
            .expect("ConfigStore lock poisoned")
            .get(key)
            .map(coerce_bool)
            .unwrap_or(default)
    }

    pub fn get_i64(&self, key: &str, default: i64) -> i64 {
        self.data
            .read()
            .expect("ConfigStore lock poisoned")
            .get(key)
            .and_then(coerce_int)
            .unwrap_or(default)
    }

    pub fn get_f64(&self, key: &str, default: f64) -> f64 {
        self.data
            .read()
            .expect("ConfigStore lock poisoned")
            .get(key)
            .and_then(coerce_float)
            .unwrap_or(default)
    }

    pub fn get_str(&self, key: &str, default: &str) -> String {
        self.data
            .read()
            .expect("ConfigStore lock poisoned")
            .get(key)
            .map(value_to_string)
            .unwrap_or_else(|| default.to_string())
    }

    pub fn set(&self, key: &str, value: Value) {
        let defaults = defaults_map();
        let Some(default_v) = defaults.get(key) else {
            return;
        };
        if matches!(key, "web_host" | "web_port" | "udp_port") {
            return;
        }

        let coerced: Option<Value> = if default_v.is_string() {
            let mut s = value_to_string(&value).trim().to_string();
            if key == "current_mode" {
                s = s.to_ascii_uppercase();
            } else {
                s = s.to_ascii_lowercase();
            }
            if s.is_empty() && (key.starts_with("shift_key_") || key.starts_with("hotkey_")) {
                s = default_v.as_str().unwrap_or("").to_string();
            }
            Some(Value::String(s))
        } else if default_v.is_boolean() {
            Some(Value::Bool(coerce_bool(&value)))
        } else if default_v.is_i64() || default_v.is_u64() {
            coerce_int(&value).map(|mut iv| {
                iv = match key {
                    "blip_ms" => iv.clamp(0, 150),
                    "relearn_blip_timeout_ms" => iv.clamp(500, 10_000),
                    "launch_rpm" => iv.clamp(1000, 10_000),
                    _ => iv.clamp(0, 100),
                };
                Value::from(iv)
            })
        } else if default_v.is_f64() {
            coerce_float(&value)
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
        } else {
            None
        };

        let Some(new_val) = coerced else {
            println!("[Config] set({key:?}, {value:?}) failed");
            return;
        };

        let mut guard = self.data.write().expect("ConfigStore lock poisoned");
        guard.insert(key.to_string(), new_val);
        self.write_locked(&guard);
    }

    pub fn set_udp_port(&self, udp_port: &Value) -> Result<(), &'static str> {
        let up = coerce_int(udp_port).ok_or("invalid_port")?.clamp(1, 65535);
        let mut guard = self.data.write().expect("ConfigStore lock poisoned");
        guard.insert("udp_port".into(), Value::from(up));
        self.write_locked(&guard);
        Ok(())
    }

    pub fn set_network(&self, host: &str, web_port: &Value, udp_port: &Value) -> Result<(), &'static str> {
        let host = host.trim();
        if !valid_bind_host(host) {
            return Err("invalid_host");
        }
        let wp = coerce_int(web_port).ok_or("invalid_port")?.clamp(1024, 65535);
        let up = coerce_int(udp_port).ok_or("invalid_port")?.clamp(1, 65535);
        let mut guard = self.data.write().expect("ConfigStore lock poisoned");
        guard.insert("web_host".into(), Value::String(host.to_string()));
        guard.insert("web_port".into(), Value::from(wp));
        guard.insert("udp_port".into(), Value::from(up));
        self.write_locked(&guard);
        Ok(())
    }

    pub fn set_web_bind(&self, host: &str, port: &Value) -> Result<(), &'static str> {
        let udp = Value::from(self.get_i64("udp_port", 5555));
        self.set_network(host, port, &udp)
    }
}
