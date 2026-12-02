use std::collections::{HashMap, VecDeque};

use crate::telemetry::car_key::CarKey;
use crate::telemetry::model::Telemetry;

pub struct RevLimiterDetector {
    redline: HashMap<CarKey, f64>,
    rpm_window: HashMap<CarKey, VecDeque<f64>>,
    torque_window: HashMap<CarKey, VecDeque<f64>>,
    peak_torque: HashMap<CarKey, f64>,
    peak_hold: HashMap<CarKey, (f64, usize)>,
}

impl RevLimiterDetector {
    pub const MIN_THROTTLE: f64 = 0.92;
    pub const POST_SHIFT_IGNORE_S: f64 = 0.6;
    pub const WINDOW: usize = 24;
    pub const STABLE_FRAMES: usize = 18;
    pub const MIN_PEAK_PCT: f64 = 0.62;
    pub const PEAK_EPS: f64 = 40.0;
    pub const MIN_OSCILLATION: f64 = 150.0;
    pub const LIMITER_TORQUE_COLLAPSE_RATIO: f64 = 0.45;

    pub fn new() -> Self {
        Self {
            redline: HashMap::new(),
            rpm_window: HashMap::new(),
            torque_window: HashMap::new(),
            peak_torque: HashMap::new(),
            peak_hold: HashMap::new(),
        }
    }

    fn reset_windows(&mut self, car: CarKey) {
        self.rpm_window.remove(&car);
        self.torque_window.remove(&car);
        self.peak_hold.remove(&car);
    }

    pub fn reset(&mut self, car: CarKey, clear_redline: bool) {
        self.reset_windows(car);
        self.peak_torque.remove(&car);
        if clear_redline {
            self.redline.remove(&car);
        }
    }

    pub fn observe(&mut self, td: &Telemetry, last_downshift_time: f64, now: f64) {
        let car = td.car_key();
        if car.0 <= 0
            || td.is_shifting
            || td.engine_max_rpm <= 0.0
            || td.throttle() < Self::MIN_THROTTLE
            || (now - last_downshift_time) < Self::POST_SHIFT_IGNORE_S
            || td.rear_slip() > 0.8
            || td.front_slip() > 0.8
        {
            self.reset_windows(car);
            return;
        }

        let tq = td.torque_nm as f64;
        let peak_entry = self.peak_torque.entry(car).or_insert(0.0);
        if tq > *peak_entry {
            *peak_entry = tq;
        }

        let win = self.rpm_window.entry(car).or_insert_with(|| VecDeque::with_capacity(Self::WINDOW));
        if win.len() >= Self::WINDOW {
            win.pop_front();
        }
        win.push_back(td.current_rpm as f64);

        let twin = self
            .torque_window
            .entry(car)
            .or_insert_with(|| VecDeque::with_capacity(Self::WINDOW));
        if twin.len() >= Self::WINDOW {
            twin.pop_front();
        }
        twin.push_back(tq);

        if win.len() < Self::WINDOW {
            return;
        }

        let wmax = win.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let wmin = win.iter().copied().fold(f64::INFINITY, f64::min);

        if wmax < td.engine_max_rpm as f64 * Self::MIN_PEAK_PCT
            || (wmax - wmin) < Self::MIN_OSCILLATION
        {
            self.peak_hold.remove(&car);
            return;
        }

        let (held_peak, held_frames) = match self.peak_hold.get(&car).copied() {
            Some((prev_peak, prev_frames)) if (wmax - prev_peak).abs() <= Self::PEAK_EPS => {
                (prev_peak.max(wmax), prev_frames + 1)
            }
            _ => (wmax, 0),
        };
        self.peak_hold.insert(car, (held_peak, held_frames));

        if held_frames >= Self::STABLE_FRAMES {
            let peak_tq = self.peak_torque.get(&car).copied().unwrap_or(0.0);
            if peak_tq <= 0.0 || twin.len() < Self::WINDOW {
                return;
            }
            let min_tq = twin.iter().copied().fold(f64::INFINITY, f64::min);
            if min_tq > peak_tq * Self::LIMITER_TORQUE_COLLAPSE_RATIO {
                return;
            }
            let cur_redline = self.redline.get(&car).copied().unwrap_or(0.0);
            if held_peak > cur_redline {
                self.redline.insert(car, held_peak);
            }
        }
    }

    pub fn effective_redline(&self, td: &Telemetry) -> Option<f64> {
        self.redline.get(&td.car_key()).copied()
    }

    pub fn dump(&self, car: CarKey) -> Option<f64> {
        self.redline.get(&car).copied()
    }

    pub fn load(&mut self, car: CarKey, redline: f64) {
        if redline > 0.0 && redline.is_finite() {
            self.redline.insert(car, redline);
        }
    }
}

impl Default for RevLimiterDetector {
    fn default() -> Self {
        Self::new()
    }
}
