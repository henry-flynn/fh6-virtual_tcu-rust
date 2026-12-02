use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::paths;
use crate::telemetry::car_key::{storage_key, storage_key_base, CarKey, CarKeyBase};

pub const PROFILE_SCHEMA_VERSION: i64 = 1;

/// Versioned, atomic per-car profile storage with legacy flat-file migration.
pub struct ProfileStore {
    pub path: PathBuf,
    pub data: HashMap<String, Map<String, Value>>,
    pub active_key: Option<String>,
}

impl ProfileStore {
    pub fn new(path: Option<PathBuf>) -> Self {
        let resolved = path.unwrap_or_else(paths::profiles_file);
        let mut store = Self {
            path: resolved,
            data: HashMap::new(),
            active_key: None,
        };
        store.load();
        store
    }

    pub fn from_path(path: impl AsRef<Path>) -> Self {
        Self::new(Some(path.as_ref().to_path_buf()))
    }

    pub fn load(&mut self) {
        if !self.path.exists() {
            self.save();
            return;
        }
        let raw = match fs::read_to_string(&self.path) {
            Ok(s) => s,
            Err(exc) => {
                println!("[Profiles] load failed, starting fresh: {exc}");
                self.archive("corrupt");
                self.save();
                return;
            }
        };
        let clean = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
        let stored: Value = match serde_json::from_str(clean) {
            Ok(v) => v,
            Err(exc) => {
                println!("[Profiles] load failed, starting fresh: {exc}");
                self.archive("corrupt");
                self.save();
                return;
            }
        };

        if let Value::Object(ref root) = stored {
            if root.get("version").and_then(|v| v.as_i64()) == Some(PROFILE_SCHEMA_VERSION) {
                if let Some(Value::Object(profiles)) = root.get("profiles") {
                    self.data = profiles
                        .iter()
                        .filter_map(|(k, v)| match v {
                            Value::Object(obj) => Some((k.clone(), obj.clone())),
                            _ => None,
                        })
                        .collect();
                    self.active_key = root
                        .get("active_profile")
                        .and_then(|v| v.as_str())
                        .filter(|k| self.data.contains_key(*k))
                        .map(str::to_string);
                    return;
                }
            }

            if root.values().all(|v| v.is_object()) {
                self.data = root
                    .iter()
                    .filter_map(|(k, v)| match v {
                        Value::Object(obj) => Some((k.clone(), obj.clone())),
                        _ => None,
                    })
                    .collect();
                self.active_key = None;
                self.save();
                return;
            }
        }

        println!("[Profiles] incompatible schema, archiving and starting fresh");
        self.archive("incompatible");
        self.data.clear();
        self.active_key = None;
        self.save();
    }

    fn archive(&self, reason: &str) {
        if !self.path.exists() {
            return;
        }
        let base_name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "tcu_profiles.json".to_string());
        let mut backup = self.path.with_file_name(format!("{base_name}.{reason}.bak"));
        let mut suffix = 1usize;
        while backup.exists() {
            backup = self
                .path
                .with_file_name(format!("{base_name}.{reason}.{suffix}.bak"));
            suffix += 1;
        }
        if let Err(exc) = fs::rename(&self.path, &backup) {
            println!("[Profiles] archive failed: {exc}");
        }
    }

    pub fn save(&self) -> bool {
        let mut profiles_obj = Map::new();
        for (k, v) in &self.data {
            profiles_obj.insert(k.clone(), Value::Object(v.clone()));
        }
        let payload = json!({
            "version": PROFILE_SCHEMA_VERSION,
            "active_profile": self.active_key,
            "profiles": Value::Object(profiles_obj),
        });
        match serde_json::to_string_pretty(&payload) {
            Ok(text) => match paths::atomic_write_str(&self.path, &text) {
                Ok(()) => true,
                Err(exc) => {
                    println!("[Profiles] save failed: {exc}");
                    false
                }
            },
            Err(exc) => {
                println!("[Profiles] save failed: {exc}");
                false
            }
        }
    }

    pub fn get(&self, car_key: CarKey) -> Option<&Map<String, Value>> {
        let key = storage_key(car_key);
        if let Some(found) = self.data.get(&key) {
            return Some(found);
        }
        let legacy = storage_key_base((car_key.0, car_key.1, car_key.2));
        self.data.get(&legacy)
    }

    fn parse_key_4(key: &str) -> Option<CarKey> {
        let parts: Vec<&str> = key.split('_').collect();
        if parts.len() != 4 {
            return None;
        }
        let a = parts[0].parse::<i32>().ok()?;
        let b = parts[1].parse::<i32>().ok()?;
        let c = parts[2].parse::<i32>().ok()?;
        let d = parts[3].parse::<i64>().ok()?;
        Some((a, b, c, d))
    }

    pub fn find_tune_key(&self, base: CarKeyBase, tune_signature: i64) -> Option<CarKey> {
        let mut exact: Vec<(String, CarKey)> = Vec::new();
        let mut legacy: Vec<(String, CarKey)> = Vec::new();
        for (key, profile) in &self.data {
            let Some(parsed) = Self::parse_key_4(key) else {
                continue;
            };
            if (parsed.0, parsed.1, parsed.2) != base {
                continue;
            }
            let stored_sig = profile.get("tune_signature");
            let has_stored_sig = matches!(stored_sig, Some(v) if !v.is_null());
            if let Some(sig_val) = stored_sig.filter(|v| !v.is_null()) {
                let parsed_sig = sig_val
                    .as_i64()
                    .or_else(|| sig_val.as_str().and_then(|s| s.parse::<i64>().ok()));
                match parsed_sig {
                    Some(s) if s == tune_signature => {}
                    _ => continue,
                }
            }
            let updated_at = profile
                .get("updated_at")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if has_stored_sig {
                exact.push((updated_at, parsed));
            } else {
                legacy.push((updated_at, parsed));
            }
        }
        let mut candidates = if !exact.is_empty() { exact } else { legacy };
        if candidates.is_empty() {
            return None;
        }
        candidates.sort_by(|a, b| b.0.cmp(&a.0));
        Some(candidates[0].1)
    }

    pub fn mark_active(&mut self, car_key: CarKey) {
        let key = storage_key(car_key);
        if !self.data.contains_key(&key) || self.active_key.as_deref() == Some(key.as_str()) {
            return;
        }
        let prev = self.active_key.clone();
        self.active_key = Some(key);
        if !self.save() {
            self.active_key = prev;
        }
    }

    pub fn set(&mut self, car_key: CarKey, profile: Map<String, Value>) -> bool {
        let key = storage_key(car_key);
        let prev = self.data.insert(key.clone(), profile);
        let prev_active = self.active_key.clone();
        self.active_key = Some(key.clone());
        if self.save() {
            return true;
        }
        match prev {
            Some(old) => {
                self.data.insert(key, old);
            }
            None => {
                self.data.remove(&key);
            }
        }
        self.active_key = prev_active;
        false
    }

    pub fn delete(&mut self, car_key: CarKey) -> bool {
        let key = storage_key(car_key);
        let Some(prev) = self.data.remove(&key) else {
            return false;
        };
        let prev_active = self.active_key.clone();
        if self.active_key.as_deref() == Some(key.as_str()) {
            self.active_key = None;
        }
        if self.save() {
            return true;
        }
        self.data.insert(key, prev);
        self.active_key = prev_active;
        false
    }
}
