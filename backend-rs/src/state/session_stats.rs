use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::clock::{Clock, SystemClock};
use crate::telemetry::car_key::CarKey;
use crate::telemetry::model::Telemetry;

struct SessionStatsInner {
    start_time: f64,
    upshifts: u64,
    downshifts: u64,
    kickdowns: u64,
    brake_downs: u64,
    predictives: u64,
    launches: u64,
    peak_rpm: f64,
    peak_g_lat: f64,
    peak_g_lon: f64,
    peak_speed: f64,
    peak_power_kw: f64,
    throttle_avg_sum: f64,
    throttle_avg_n: u64,
    cars_driven: HashSet<CarKey>,
}

pub struct SessionStats {
    inner: Mutex<SessionStatsInner>,
    clock: Arc<dyn Clock>,
}

impl SessionStats {
    pub fn new() -> Self {
        Self::with_clock(Arc::new(SystemClock::new()))
    }

    pub fn with_clock(clock: Arc<dyn Clock>) -> Self {
        let start_time = clock.now_unix();
        Self {
            inner: Mutex::new(SessionStatsInner {
                start_time,
                upshifts: 0,
                downshifts: 0,
                kickdowns: 0,
                brake_downs: 0,
                predictives: 0,
                launches: 0,
                peak_rpm: 0.0,
                peak_g_lat: 0.0,
                peak_g_lon: 0.0,
                peak_speed: 0.0,
                peak_power_kw: 0.0,
                throttle_avg_sum: 0.0,
                throttle_avg_n: 0,
                cars_driven: HashSet::new(),
            }),
            clock,
        }
    }

    pub fn record_shift(&self, action: &str, reason: &str) {
        let mut s = self.inner.lock().expect("SessionStats lock poisoned");
        if action == "UP" {
            s.upshifts += 1;
        } else if action == "DOWN" {
            s.downshifts += 1;
        }
        if reason.contains("KICKDOWN") {
            s.kickdowns += 1;
        } else if reason.contains("BRAKE") {
            s.brake_downs += 1;
        } else if reason.contains("PREDICTIVE") {
            s.predictives += 1;
        } else if reason.contains("LAUNCH") {
            s.launches += 1;
        }
    }

    pub fn update_peaks(&self, td: &Telemetry, g_lat: f64, g_lon: f64, power_kw: f64) {
        let mut s = self.inner.lock().expect("SessionStats lock poisoned");
        if (td.current_rpm as f64) > s.peak_rpm {
            s.peak_rpm = td.current_rpm as f64;
        }
        if g_lat.abs() > s.peak_g_lat {
            s.peak_g_lat = g_lat.abs();
        }
        if g_lon.abs() > s.peak_g_lon {
            s.peak_g_lon = g_lon.abs();
        }
        let speed = td.speed_kmh();
        if speed > s.peak_speed {
            s.peak_speed = speed;
        }
        if power_kw > s.peak_power_kw {
            s.peak_power_kw = power_kw;
        }
        s.throttle_avg_sum += td.throttle();
        s.throttle_avg_n += 1;
        if td.car_ordinal > 0 {
            s.cars_driven.insert(td.car_key());
        }
    }

    pub fn snapshot(&self) -> Value {
        let s = self.inner.lock().expect("SessionStats lock poisoned");
        let duration = self.clock.now_unix() - s.start_time;
        let avg_thr = if s.throttle_avg_n > 0 {
            s.throttle_avg_sum / s.throttle_avg_n as f64
        } else {
            0.0
        };
        json!({
            "duration_s": duration,
            "upshifts": s.upshifts,
            "downshifts": s.downshifts,
            "kickdowns": s.kickdowns,
            "brake_downs": s.brake_downs,
            "predictives": s.predictives,
            "launches": s.launches,
            "peak_rpm": s.peak_rpm,
            "peak_g_lat": s.peak_g_lat,
            "peak_g_lon": s.peak_g_lon,
            "peak_speed": s.peak_speed,
            "peak_power_kw": s.peak_power_kw,
            "avg_throttle": avg_thr * 100.0,
            "cars_driven": s.cars_driven.len(),
        })
    }
}

impl Default for SessionStats {
    fn default() -> Self {
        Self::new()
    }
}
