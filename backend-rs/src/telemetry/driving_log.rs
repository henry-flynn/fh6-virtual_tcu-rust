use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::Local;
use serde_json::{json, Value};

use crate::paths;
use crate::telemetry::model::Telemetry;
use crate::telemetry::snapshot_chart::write_csv_rows;

const DRIVING_LOG_COLUMNS: [&str; 35] = [
    "timestamp",
    "session_time_s",
    "game_timestamp_ms",
    "action",
    "gear_before",
    "gear_after",
    "reason",
    "rule",
    "tcu_state",
    "tcu_state_sub",
    "current_rpm",
    "engine_max_rpm",
    "rpm_pct",
    "power_kw",
    "torque_nm",
    "speed_kmh",
    "vel_z",
    "throttle",
    "brake",
    "clutch_raw",
    "drivetrain",
    "slip_fl",
    "slip_fr",
    "slip_rl",
    "slip_rr",
    "accel_x",
    "accel_z",
    "g_lat",
    "g_lon",
    "ang_vel_z",
    "boost_raw",
    "is_race_on",
    "car_ordinal",
    "car_class",
    "pi",
];

#[inline]
fn round_n(v: f64, decimals: i32) -> f64 {
    let f = 10_f64.powi(decimals);
    (v * f).round() / f
}

fn now_epoch_s() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

struct DrivingLogState {
    active: bool,
    file_path: Option<PathBuf>,
    start_time: f64,
    event_count: u64,
    tx: Option<Sender<Option<Vec<String>>>>,
    worker: Option<JoinHandle<()>>,
}

pub struct DrivingLogger {
    custom_log_dir: Option<PathBuf>,
    state: Arc<Mutex<DrivingLogState>>,
}

impl DrivingLogger {
    pub fn new() -> Self {
        Self::with_optional_log_dir(None)
    }

    pub fn with_log_dir(dir: PathBuf) -> Self {
        Self::with_optional_log_dir(Some(dir))
    }

    fn with_optional_log_dir(custom_log_dir: Option<PathBuf>) -> Self {
        Self {
            custom_log_dir,
            state: Arc::new(Mutex::new(DrivingLogState {
                active: false,
                file_path: None,
                start_time: 0.0,
                event_count: 0,
                tx: None,
                worker: None,
            })),
        }
    }

    fn resolve_log_dir(&self) -> PathBuf {
        match &self.custom_log_dir {
            Some(d) => {
                let _ = fs::create_dir_all(d);
                d.clone()
            }
            None => paths::log_dir(),
        }
    }

    pub fn start(&self, car_ordinal: i32) -> bool {
        self.stop();
        let dir = self.resolve_log_dir();
        let ts = Local::now().format("%Y%m%d_%H%M%S").to_string();
        let file_name = if car_ordinal > 0 {
            format!("driving_log_car{car_ordinal}_{ts}.csv")
        } else {
            format!("driving_log_{ts}.csv")
        };
        let path = dir.join(file_name);

        let file = match File::create(&path) {
            Ok(f) => f,
            Err(e) => {
                println!("[DrivingLog] start failed: {e}");
                return false;
            }
        };
        let mut writer = BufWriter::new(file);
        // UTF-8 BOM + header row
        if let Err(e) = writer
            .write_all(&[0xEF, 0xBB, 0xBF])
            .and_then(|_| write_csv_rows(&mut writer, &DRIVING_LOG_COLUMNS, &[]))
            .and_then(|_| writer.flush())
        {
            println!("[DrivingLog] header write failed: {e}");
            return false;
        }

        let (tx, rx) = mpsc::channel::<Option<Vec<String>>>();
        let state_ref = Arc::clone(&self.state);
        let worker = thread::Builder::new()
            .name("DrivingLog_Writer".to_string())
            .spawn(move || {
                loop {
                    match rx.recv_timeout(Duration::from_millis(500)) {
                        Ok(Some(row)) => {
                            let mut empty_headers: [&str; 0] = [];
                            let _ = &mut empty_headers;
                            let line = row
                                .iter()
                                .map(|c| crate::telemetry::snapshot_chart::csv_escape(c))
                                .collect::<Vec<_>>()
                                .join(",");
                            if write!(writer, "{line}\r\n").and_then(|_| writer.flush()).is_ok() {
                                if let Ok(mut s) = state_ref.lock() {
                                    s.event_count += 1;
                                }
                            }
                        }
                        Ok(None) => {
                            // Drain remaining queued rows before closing
                            while let Ok(Some(row)) = rx.try_recv() {
                                let line = row
                                    .iter()
                                    .map(|c| crate::telemetry::snapshot_chart::csv_escape(c))
                                    .collect::<Vec<_>>()
                                    .join(",");
                                if write!(writer, "{line}\r\n").is_ok() {
                                    if let Ok(mut s) = state_ref.lock() {
                                        s.event_count += 1;
                                    }
                                }
                            }
                            let _ = writer.flush();
                            break;
                        }
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => {
                            let _ = writer.flush();
                            break;
                        }
                    }
                }
            })
            .ok();

        let mut s = self.state.lock().expect("DrivingLogger lock poisoned");
        s.active = true;
        s.file_path = Some(path);
        s.start_time = now_epoch_s();
        s.event_count = 0;
        s.tx = Some(tx);
        s.worker = worker;
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn log_event(
        &self,
        action: &str,
        td: &Telemetry,
        gear_before: Option<u8>,
        gear_after: Option<u8>,
        reason: &str,
        rule: &str,
        tcu_state: &str,
        tcu_state_sub: &str,
        g_lat: f64,
        g_lon: f64,
    ) {
        let (tx, start_time) = {
            let s = self.state.lock().expect("DrivingLogger lock poisoned");
            if !s.active {
                return;
            }
            let Some(tx) = s.tx.as_ref() else {
                return;
            };
            (tx.clone(), s.start_time)
        };

        let now = now_epoch_s();
        let session_time = if start_time > 0.0 {
            round_n(now - start_time, 3)
        } else {
            0.0
        };
        let gb = gear_before.unwrap_or(td.gear);
        let ga = gear_after.unwrap_or_else(|| {
            if action.contains("UP") {
                td.gear.saturating_add(1)
            } else if action.contains("DOWN") {
                td.gear.saturating_sub(1)
            } else {
                td.gear
            }
        });

        let row = vec![
            round_n(now, 3).to_string(),
            session_time.to_string(),
            td.session_timestamp.to_string(),
            action.to_string(),
            gb.to_string(),
            ga.to_string(),
            reason.to_string(),
            rule.to_string(),
            tcu_state.to_string(),
            tcu_state_sub.to_string(),
            round_n(td.current_rpm as f64, 1).to_string(),
            round_n(td.engine_max_rpm as f64, 1).to_string(),
            round_n(td.rpm_pct() * 100.0, 2).to_string(),
            round_n(td.power_w as f64 / 1000.0, 2).to_string(),
            round_n(td.torque_nm as f64, 1).to_string(),
            round_n(td.speed_kmh(), 2).to_string(),
            round_n(td.vel_z as f64, 3).to_string(),
            round_n(td.throttle() * 100.0, 1).to_string(),
            round_n(td.brake() * 100.0, 1).to_string(),
            td.clutch_raw.to_string(),
            td.drivetrain_name().to_string(),
            round_n(td.slip_fl as f64, 4).to_string(),
            round_n(td.slip_fr as f64, 4).to_string(),
            round_n(td.slip_rl as f64, 4).to_string(),
            round_n(td.slip_rr as f64, 4).to_string(),
            round_n(td.accel_x as f64, 4).to_string(),
            round_n(td.accel_z as f64, 4).to_string(),
            round_n(g_lat, 4).to_string(),
            round_n(g_lon, 4).to_string(),
            round_n(td.ang_vel_z as f64, 4).to_string(),
            round_n(td.boost_raw as f64, 4).to_string(),
            td.is_race_on.to_string(),
            td.car_ordinal.to_string(),
            td.car_class.to_string(),
            td.pi.to_string(),
        ];

        let _ = tx.send(Some(row));
    }

    pub fn stop(&self) -> Option<String> {
        let (tx, worker, file_path) = {
            let mut s = self.state.lock().expect("DrivingLogger lock poisoned");
            if !s.active && s.tx.is_none() {
                return None;
            }
            s.active = false;
            (s.tx.take(), s.worker.take(), s.file_path.take())
        };

        if let Some(tx) = tx {
            let _ = tx.send(None);
        }
        if let Some(handle) = worker {
            let _ = handle.join();
        }
        file_path.map(|p| p.to_string_lossy().into_owned())
    }

    pub fn status(&self) -> Value {
        let s = self.state.lock().expect("DrivingLogger lock poisoned");
        let file = s
            .file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| Value::String(n.to_string_lossy().into_owned()))
            .unwrap_or(Value::Null);
        json!({
            "active": s.active,
            "events": s.event_count,
            "file": file,
        })
    }
}

impl Default for DrivingLogger {
    fn default() -> Self {
        Self::new()
    }
}
