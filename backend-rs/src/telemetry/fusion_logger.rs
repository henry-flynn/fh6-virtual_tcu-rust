use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;
use serde_json::{json, Map, Value};

use crate::paths;
use crate::telemetry::model::Telemetry;
use crate::telemetry::snapshot_chart::{write_chart_html, write_csv_rows};

pub type SnapshotCallback = Arc<dyn Fn(&str, &str, Option<&str>) + Send + Sync>;

#[inline]
fn round_n(v: f64, decimals: i32) -> f64 {
    let f = 10_f64.powi(decimals);
    (v * f).round() / f
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn value_to_cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        _ => v.to_string(),
    }
}

type FusedRow = Vec<(String, Value)>;

struct FusionInner {
    buffer_size: usize,
    post_event_size: usize,
    buffer: VecDeque<FusedRow>,
    snapshot_buffer: Vec<FusedRow>,
    post_event_remaining: usize,
    active_reason: String,
    chart_on_save: bool,
    on_snapshot_created: Option<SnapshotCallback>,
    custom_log_dir: Option<PathBuf>,
}

pub struct FusionSnapshotLogger {
    inner: Mutex<FusionInner>,
}

impl FusionSnapshotLogger {
    pub fn new(buffer_size: usize, post_event_size: usize) -> Self {
        Self::with_log_dir(buffer_size, post_event_size, None)
    }

    pub fn with_log_dir(
        buffer_size: usize,
        post_event_size: usize,
        custom_log_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            inner: Mutex::new(FusionInner {
                buffer_size,
                post_event_size,
                buffer: VecDeque::with_capacity(buffer_size),
                snapshot_buffer: Vec::new(),
                post_event_remaining: 0,
                active_reason: String::new(),
                chart_on_save: false,
                on_snapshot_created: None,
                custom_log_dir,
            }),
        }
    }

    pub fn set_chart_on_save(&self, enabled: bool) {
        let mut g = self.inner.lock().expect("FusionLogger lock poisoned");
        g.chart_on_save = enabled;
    }

    pub fn set_on_snapshot_created(&self, cb: Option<SnapshotCallback>) {
        let mut g = self.inner.lock().expect("FusionLogger lock poisoned");
        g.on_snapshot_created = cb;
    }

    fn build_fused_row(td: &Telemetry, tcu_state: &Map<String, Value>) -> FusedRow {
        let mut ordered_keys: Vec<String> = Vec::with_capacity(10 + tcu_state.len());
        let mut map: HashMap<String, Value> = HashMap::with_capacity(10 + tcu_state.len());

        let base: [(&str, Value); 10] = [
            ("timestamp_ms", json!(now_epoch_ms())),
            ("game_time_ms", json!(td.session_timestamp)),
            ("rpm_pct", json!(round_n(td.rpm_pct(), 4))),
            ("speed_kmh", json!(round_n(td.speed_kmh(), 2))),
            ("throttle", json!(round_n(td.throttle(), 4))),
            ("brake", json!(round_n(td.brake(), 4))),
            (
                "max_slip_ratio",
                json!(round_n(td.front_slip().max(td.rear_slip()), 4)),
            ),
            ("gear", json!(td.gear)),
            ("is_race_on", json!(td.is_race_on)),
            ("car_ordinal", json!(td.car_ordinal)),
        ];
        for (k, v) in base {
            ordered_keys.push(k.to_string());
            map.insert(k.to_string(), v);
        }
        for (k, v) in tcu_state {
            if !map.contains_key(k) {
                ordered_keys.push(k.clone());
            }
            map.insert(k.clone(), v.clone());
        }

        ordered_keys
            .into_iter()
            .map(|k| {
                let v = map.remove(&k).unwrap_or(Value::Null);
                (k, v)
            })
            .collect()
    }

    pub fn push(&self, td: &Telemetry, tcu_state: &Map<String, Value>) {
        let row = Self::build_fused_row(td, tcu_state);
        let to_write = {
            let mut g = self.inner.lock().expect("FusionLogger lock poisoned");
            if g.buffer_size > 0 {
                if g.buffer.len() >= g.buffer_size {
                    g.buffer.pop_front();
                }
                g.buffer.push_back(row.clone());
            }
            if g.post_event_remaining > 0 {
                g.snapshot_buffer.push(row);
                g.post_event_remaining -= 1;
                if g.post_event_remaining == 0 {
                    let data = std::mem::take(&mut g.snapshot_buffer);
                    let reason = std::mem::take(&mut g.active_reason);
                    Some((
                        data,
                        reason,
                        g.chart_on_save,
                        g.custom_log_dir.clone(),
                        g.on_snapshot_created.clone(),
                    ))
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some((data, reason, chart, custom_dir, cb)) = to_write {
            let _ = thread::Builder::new()
                .name("FusionSnap_Writer".to_string())
                .spawn(move || {
                    Self::write_snapshot_file(&data, &reason, chart, custom_dir, cb);
                });
        }
    }

    pub fn trigger_snapshot(&self, reason: &str, post_event_frames: Option<usize>) {
        let mut g = self.inner.lock().expect("FusionLogger lock poisoned");
        if g.post_event_remaining > 0 {
            return;
        }
        g.snapshot_buffer = g.buffer.iter().cloned().collect();
        g.active_reason = reason.to_string();
        g.post_event_remaining = post_event_frames.unwrap_or(g.post_event_size);
    }

    pub fn dump_snapshot(&self, reason: &str) -> Option<String> {
        let (data, chart, custom_dir, cb) = {
            let g = self.inner.lock().expect("FusionLogger lock poisoned");
            if g.buffer.is_empty() {
                return None;
            }
            (
                g.buffer.iter().cloned().collect::<Vec<_>>(),
                g.chart_on_save,
                g.custom_log_dir.clone(),
                g.on_snapshot_created.clone(),
            )
        };
        Self::write_snapshot_file(&data, reason, chart, custom_dir, cb)
    }

    fn write_snapshot_file(
        data: &[FusedRow],
        reason: &str,
        chart_on_save: bool,
        custom_dir: Option<PathBuf>,
        cb: Option<SnapshotCallback>,
    ) -> Option<String> {
        if data.is_empty() {
            return None;
        }
        let log_dir = match custom_dir {
            Some(d) => {
                let _ = fs::create_dir_all(&d);
                d
            }
            None => paths::log_dir(),
        };
        let car_ord = data[0]
            .iter()
            .find(|(k, _)| k == "car_ordinal")
            .and_then(|(_, v)| v.as_i64())
            .unwrap_or(0);
        let ts = Local::now().format("%Y%m%d_%H%M%S").to_string();
        let stem = format!("snapshot_car{car_ord}_{ts}_{reason}");

        let filename = if chart_on_save {
            let name = format!("{stem}.chart.html");
            let path = log_dir.join(&name);
            let rows: Vec<HashMap<String, String>> = data
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|(k, v)| (k.clone(), value_to_cell(v)))
                        .collect()
                })
                .collect();
            write_chart_html(&rows, &path, Some(&name))?;
            name
        } else {
            let name = format!("{stem}.csv");
            let path = log_dir.join(&name);
            let headers_owned: Vec<String> = data[0].iter().map(|(k, _)| k.clone()).collect();
            let headers_ref: Vec<&str> = headers_owned.iter().map(String::as_str).collect();
            let rows: Vec<Vec<String>> = data
                .iter()
                .map(|row| row.iter().map(|(_, v)| value_to_cell(v)).collect())
                .collect();
            let file = match File::create(&path) {
                Ok(f) => f,
                Err(e) => {
                    println!("[FusionLogger] Failed to write snapshot: {e}");
                    return None;
                }
            };
            let mut writer = BufWriter::new(file);
            if let Err(e) =
                write_csv_rows(&mut writer, &headers_ref, &rows).and_then(|_| writer.flush())
            {
                println!("[FusionLogger] Failed to write snapshot: {e}");
                return None;
            }
            println!("[FusionLogger] Saved {name} ({} frames)", data.len());
            name
        };

        if let Some(callback) = cb {
            callback(reason, &filename, None);
        }
        Some(filename)
    }
}

impl Default for FusionSnapshotLogger {
    fn default() -> Self {
        Self::new(180, 60)
    }
}
