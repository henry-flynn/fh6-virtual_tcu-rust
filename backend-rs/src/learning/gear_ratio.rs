use std::collections::HashMap;

use serde_json::{json, Map, Value};

use crate::telemetry::car_key::CarKey;
use crate::telemetry::model::Telemetry;

pub struct GearRatioCalibrator {
    ratios: HashMap<CarKey, HashMap<u8, f64>>,
    counts: HashMap<CarKey, HashMap<u8, usize>>,
}

impl GearRatioCalibrator {
    pub const MIN_SPEED_KMH: f64 = 25.0;
    pub const OUTLIER_TOLERANCE: f64 = 0.18;
    pub const LEARN_RATE: f64 = 0.08;
    pub const OUTLIER_GRACE: usize = 5;
    pub const ORDER_TOLERANCE: f64 = 0.03;
    pub const RATIO_MIN_RPM_PER_KMH: f64 = 8.0;
    pub const RATIO_MAX_RPM_PER_KMH: f64 = 500.0;

    pub fn new() -> Self {
        Self {
            ratios: HashMap::new(),
            counts: HashMap::new(),
        }
    }

    pub fn is_driven_sample(td: &Telemetry) -> bool {
        if td.torque_nm <= 0.0 {
            return false;
        }
        if td.throttle() > 0.45 && td.power_w < 0.0 {
            return false;
        }
        true
    }

    fn order_ok(car_ratios: &HashMap<u8, f64>, gear: u8, ratio: f64, n: usize) -> bool {
        if n < Self::OUTLIER_GRACE {
            return true;
        }
        let tol = Self::ORDER_TOLERANCE;
        if gear > 1 {
            if let Some(&lower) = car_ratios.get(&(gear - 1)) {
                if ratio >= lower * (1.0 - tol) {
                    return false;
                }
            }
        }
        if let Some(&higher) = car_ratios.get(&(gear + 1)) {
            if ratio <= higher * (1.0 + tol) {
                return false;
            }
        }
        true
    }

    pub fn observe(&mut self, td: &Telemetry) {
        let ck = td.car_key();
        if ck.0 <= 0 || td.gear < 1 || td.gear > 10 {
            return;
        }
        if td.is_shifting {
            return;
        }
        let speed_kmh = td.speed_kmh();
        if speed_kmh < Self::MIN_SPEED_KMH || td.current_rpm <= 0.0 {
            return;
        }
        if !Self::is_driven_sample(td) {
            return;
        }
        if td.rear_slip() > 0.8 || td.front_slip() > 0.8 {
            return;
        }
        let ratio = td.current_rpm as f64 / speed_kmh;
        if !(Self::RATIO_MIN_RPM_PER_KMH..=Self::RATIO_MAX_RPM_PER_KMH).contains(&ratio) {
            return;
        }

        let car_ratios = self.ratios.entry(ck).or_default();
        let car_counts = self.counts.entry(ck).or_default();
        let gear = td.gear;

        if !car_ratios.contains_key(&gear) {
            car_ratios.insert(gear, ratio);
            car_counts.insert(gear, 1);
            return;
        }

        let current = car_ratios[&gear];
        let n = car_counts[&gear];
        if n >= Self::OUTLIER_GRACE && (ratio - current).abs() / current > Self::OUTLIER_TOLERANCE {
            return;
        }
        if !Self::order_ok(car_ratios, gear, ratio, n) {
            return;
        }
        let rate = Self::LEARN_RATE.max(1.0 / (n as f64 + 1.0));
        car_ratios.insert(gear, current + rate * (ratio - current));
        car_counts.insert(gear, n + 1);
    }

    pub fn project_rpm_after_shift(&self, td: &Telemetry, target_gear: u8) -> Option<f64> {
        let car_ratios = self.ratios.get(&td.car_key())?;
        let target_ratio = *car_ratios.get(&target_gear)?;
        if target_ratio == 0.0 {
            return None;
        }
        Some(target_ratio * td.speed_kmh())
    }

    pub fn get_ratios(&self, car_key: CarKey) -> Option<&HashMap<u8, f64>> {
        self.ratios.get(&car_key)
    }

    pub fn has_data(&self, car_key: CarKey) -> bool {
        self.ratios.get(&car_key).is_some_and(|r| r.len() >= 2)
    }

    pub fn gear_sample_counts(&self, car_key: CarKey) -> Option<&HashMap<u8, usize>> {
        self.counts.get(&car_key)
    }

    pub fn mature_gear_count(&self, car_key: CarKey, min_samples: usize) -> usize {
        self.counts
            .get(&car_key)
            .map(|c| c.values().filter(|&&n| n >= min_samples).count())
            .unwrap_or(0)
    }

    pub fn max_gear_seen(&self, car_key: CarKey) -> u8 {
        self.counts
            .get(&car_key)
            .and_then(|c| c.keys().copied().max())
            .unwrap_or(0)
    }

    pub fn clear_car(&mut self, car_key: CarKey) {
        self.ratios.remove(&car_key);
        self.counts.remove(&car_key);
    }

    pub fn dump(&self, car_key: CarKey) -> Option<(Map<String, Value>, Map<String, Value>)> {
        if !self.has_data(car_key) {
            return None;
        }
        let mut r_map = Map::new();
        if let Some(r) = self.ratios.get(&car_key) {
            for (&g, &val) in r {
                r_map.insert(g.to_string(), json!(val));
            }
        }
        let mut c_map = Map::new();
        if let Some(c) = self.counts.get(&car_key) {
            for (&g, &val) in c {
                c_map.insert(g.to_string(), json!(val));
            }
        }
        Some((r_map, c_map))
    }

    pub fn load(&mut self, car_key: CarKey, ratios: &Map<String, Value>, counts: &Map<String, Value>) {
        let mut r_parsed = HashMap::new();
        for (k, v) in ratios {
            if let (Ok(g), Some(rv)) = (k.parse::<u8>(), v.as_f64()) {
                r_parsed.insert(g, rv);
            }
        }
        self.ratios.insert(car_key, r_parsed);

        let mut c_parsed = HashMap::new();
        for (k, v) in counts {
            if let (Ok(g), Some(cv)) = (k.parse::<u8>(), v.as_u64()) {
                c_parsed.insert(g, cv as usize);
            }
        }
        self.counts.insert(car_key, c_parsed);
    }
}

impl Default for GearRatioCalibrator {
    fn default() -> Self {
        Self::new()
    }
}
