use std::collections::HashMap;

use serde_json::{json, Map, Value};

use crate::config::constants::Cfg;
use crate::telemetry::car_key::CarKey;
use crate::telemetry::model::Telemetry;

#[derive(Debug, Clone)]
pub struct ParabolaFit {
    pub n: f64,
    pub sx: f64,
    pub sx2: f64,
    pub sx3: f64,
    pub sx4: f64,
    pub sy: f64,
    pub sxy: f64,
    pub sx2y: f64,
    abc: Option<(f64, f64, f64)>,
}

impl ParabolaFit {
    pub const DECAY: f64 = 0.9997;

    pub fn new() -> Self {
        Self {
            n: 0.0,
            sx: 0.0,
            sx2: 0.0,
            sx3: 0.0,
            sx4: 0.0,
            sy: 0.0,
            sxy: 0.0,
            sx2y: 0.0,
            abc: None,
        }
    }

    pub fn add(&mut self, x: f64, y: f64, weight: f64) {
        let d = Self::DECAY;
        self.n = self.n * d + weight;
        self.sx = self.sx * d + weight * x;
        self.sx2 = self.sx2 * d + weight * x * x;
        self.sx3 = self.sx3 * d + weight * x.powi(3);
        self.sx4 = self.sx4 * d + weight * x.powi(4);
        self.sy = self.sy * d + weight * y;
        self.sxy = self.sxy * d + weight * x * y;
        self.sx2y = self.sx2y * d + weight * x * x * y;
        self.abc = None;
    }

    fn det3(mat: [[f64; 3]; 3]) -> f64 {
        mat[0][0] * (mat[1][1] * mat[2][2] - mat[1][2] * mat[2][1])
            - mat[0][1] * (mat[1][0] * mat[2][2] - mat[1][2] * mat[2][0])
            + mat[0][2] * (mat[1][0] * mat[2][1] - mat[1][1] * mat[2][0])
    }

    fn swap_col(mut mat: [[f64; 3]; 3], col: usize, vec: [f64; 3]) -> [[f64; 3]; 3] {
        for r in 0..3 {
            mat[r][col] = vec[r];
        }
        mat
    }

    pub fn solve(&mut self) -> Option<(f64, f64, f64)> {
        if let Some(cached) = self.abc {
            return Some(cached);
        }
        if self.n < 4.0 {
            return None;
        }
        let m = [
            [self.sx4, self.sx3, self.sx2],
            [self.sx3, self.sx2, self.sx],
            [self.sx2, self.sx, self.n],
        ];
        let rhs = [self.sx2y, self.sxy, self.sy];
        let det = Self::det3(m);
        if det.abs() < 1e-9 {
            return None;
        }
        let a = Self::det3(Self::swap_col(m, 0, rhs)) / det;
        let b = Self::det3(Self::swap_col(m, 1, rhs)) / det;
        let c = Self::det3(Self::swap_col(m, 2, rhs)) / det;
        self.abc = Some((a, b, c));
        Some((a, b, c))
    }

    pub fn to_map(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("n".into(), json!(self.n));
        m.insert("sx".into(), json!(self.sx));
        m.insert("sx2".into(), json!(self.sx2));
        m.insert("sx3".into(), json!(self.sx3));
        m.insert("sx4".into(), json!(self.sx4));
        m.insert("sy".into(), json!(self.sy));
        m.insert("sxy".into(), json!(self.sxy));
        m.insert("sx2y".into(), json!(self.sx2y));
        m
    }

    pub fn from_map(d: &Map<String, Value>) -> Self {
        let mut fit = Self::new();
        if let Some(v) = d.get("n").and_then(|v| v.as_f64()) {
            fit.n = v;
        }
        if let Some(v) = d.get("sx").and_then(|v| v.as_f64()) {
            fit.sx = v;
        }
        if let Some(v) = d.get("sx2").and_then(|v| v.as_f64()) {
            fit.sx2 = v;
        }
        if let Some(v) = d.get("sx3").and_then(|v| v.as_f64()) {
            fit.sx3 = v;
        }
        if let Some(v) = d.get("sx4").and_then(|v| v.as_f64()) {
            fit.sx4 = v;
        }
        if let Some(v) = d.get("sy").and_then(|v| v.as_f64()) {
            fit.sy = v;
        }
        if let Some(v) = d.get("sxy").and_then(|v| v.as_f64()) {
            fit.sxy = v;
        }
        if let Some(v) = d.get("sx2y").and_then(|v| v.as_f64()) {
            fit.sx2y = v;
        }
        fit
    }

    pub fn x_spread(&self) -> f64 {
        if self.n < 2.0 {
            return 0.0;
        }
        let mean = self.sx / self.n;
        let var = self.sx2 / self.n - mean * mean;
        if var > 0.0 {
            var.sqrt()
        } else {
            0.0
        }
    }
}

impl Default for ParabolaFit {
    fn default() -> Self {
        Self::new()
    }
}

pub struct PowerCurveDetector {
    fits: HashMap<CarKey, ParabolaFit>,
    max_r: HashMap<CarKey, f64>,
    min_r: HashMap<CarKey, f64>,
}

impl PowerCurveDetector {
    pub const MIN_SAMPLES: f64 = 8.0;
    pub const FULL_CONF_SAMPLES: f64 = 80.0;
    pub const MIN_SPREAD: f64 = 0.06;
    pub const GOOD_SPREAD: f64 = 0.16;
    pub const MIN_COVERAGE: f64 = 0.12;
    pub const GOOD_COVERAGE: f64 = 0.40;
    pub const HIGH_RPM_COVERAGE: f64 = 0.78;
    pub const STATIONARY_LEARN_SPEED_KMH: f64 = 8.0;

    pub fn new() -> Self {
        Self {
            fits: HashMap::new(),
            max_r: HashMap::new(),
            min_r: HashMap::new(),
        }
    }

    fn gear_ok(td: &Telemetry) -> bool {
        if td.gear >= 2 {
            return true;
        }
        td.gear == 1 && td.speed_kmh() < Self::STATIONARY_LEARN_SPEED_KMH
    }

    pub fn observe(&mut self, td: &Telemetry) {
        let ck = td.car_key();
        if ck.0 <= 0 || !Self::gear_ok(td) {
            return;
        }
        let thr = td.throttle();
        if thr < 0.45 || td.torque_nm <= 0.0 || td.is_shifting {
            return;
        }
        let r = td.rpm_pct();
        if !(0.20..=1.0).contains(&r) {
            return;
        }
        let prev_max = self.max_r.get(&ck).copied().unwrap_or(0.0);
        if r > prev_max {
            self.max_r.insert(ck, r);
        }
        if thr >= 0.70 {
            let entry = self.min_r.entry(ck).or_insert(r);
            if r < *entry {
                *entry = r;
            }
        }
        let mut weight = 1.0;
        if thr < 0.70 {
            weight *= 0.5;
        }
        if td.rear_slip() > 0.5 {
            weight *= 0.4;
        }
        if r >= Self::HIGH_RPM_COVERAGE && thr >= 0.85 {
            weight *= 1.6;
        }
        self.fits
            .entry(ck)
            .or_default()
            .add(r, td.torque_nm as f64, weight);
    }

    fn peaks(&mut self, car_key: CarKey) -> (Option<f64>, Option<f64>, f64) {
        let Some(fit) = self.fits.get_mut(&car_key) else {
            return (None, None, 0.0);
        };
        if fit.n < Self::MIN_SAMPLES {
            return (None, None, 0.0);
        }
        let Some((a, b, c)) = fit.solve() else {
            return (None, None, 0.0);
        };
        let n_val = fit.n;
        if a >= -1e-6 {
            return (None, None, 0.0);
        }

        let pt = (-b / (2.0 * a)).clamp(0.40, 0.98);
        let deriv_at_redline = 3.0 * a + 2.0 * b + c;
        let mut pp = if deriv_at_redline > 0.0 {
            0.99
        } else {
            let disc = 4.0 * b * b - 12.0 * a * c;
            if disc < 0.0 {
                (pt + 0.10).min(0.95)
            } else {
                let sq = disc.sqrt();
                let roots = [(-2.0 * b + sq) / (6.0 * a), (-2.0 * b - sq) / (6.0 * a)];
                roots
                    .into_iter()
                    .filter(|&r| r >= pt - 0.02 && r <= 1.0)
                    .fold(None, |acc: Option<f64>, r| {
                        Some(match acc {
                            Some(cur) => cur.max(r),
                            None => r,
                        })
                    })
                    .unwrap_or_else(|| (pt + 0.10).min(0.95))
            }
        };
        pp = pp.clamp(pt, 0.99);

        let n_conf = ((n_val - Self::MIN_SAMPLES) / (Self::FULL_CONF_SAMPLES - Self::MIN_SAMPLES))
            .clamp(0.0, 1.0);
        let max_r = self.max_r.get(&car_key).copied().unwrap_or(0.0);
        let min_r = self.min_r.get(&car_key).copied().unwrap_or(max_r);
        let coverage = (max_r - min_r).max(0.0);
        let s_conf = ((coverage - Self::MIN_COVERAGE)
            / (Self::GOOD_COVERAGE - Self::MIN_COVERAGE))
            .clamp(0.0, 1.0);
        let span = Self::HIGH_RPM_COVERAGE - 0.40;
        let high_conf = if span > 0.0 {
            ((max_r - 0.40) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let conf = n_conf * s_conf * high_conf;
        if max_r < Self::HIGH_RPM_COVERAGE && pp < 0.82 {
            return (None, None, 0.0);
        }
        (Some(pt), Some(pp), conf)
    }

    pub fn peak_torque_rpm(&mut self, car_key: CarKey) -> Option<f64> {
        self.peaks(car_key).0
    }

    pub fn peak_power_rpm(&mut self, car_key: CarKey) -> Option<f64> {
        self.peaks(car_key).1
    }

    pub fn confidence(&mut self, car_key: CarKey) -> f64 {
        self.peaks(car_key).2
    }

    pub fn optimal_upshift_rpm(&mut self, td: &Telemetry, fallback: f64, offset: f64) -> f64 {
        let (_, pp, conf) = self.peaks(td.car_key());
        let Some(pp) = pp else {
            return fallback;
        };
        let model = (pp + offset).clamp(0.65, 0.99);
        let blended = conf * model + (1.0 - conf) * fallback;
        blended.max(fallback)
    }

    fn torque_abc(&mut self, car_key: CarKey) -> Option<(f64, f64, f64)> {
        let fit = self.fits.get_mut(&car_key)?;
        if fit.n < Self::MIN_SAMPLES {
            return None;
        }
        let (a, b, c) = fit.solve()?;
        if a >= -1e-6 {
            return None;
        }
        Some((a, b, c))
    }

    pub fn crossover_upshift_ok(
        &mut self,
        td: &Telemetry,
        ratios: &HashMap<u8, f64>,
        conf_floor: f64,
        hysteresis: f64,
    ) -> Option<bool> {
        let g = td.gear;
        let r_cur = *ratios.get(&g)?;
        let r_up = *ratios.get(&(g + 1))?;
        if r_cur <= 0.0 || r_up <= 0.0 || r_up >= r_cur {
            return None;
        }
        let ck = td.car_key();
        if self.confidence(ck) < conf_floor {
            return None;
        }
        if !self.is_crossover_mature(ck) {
            return None;
        }
        let (a, b, c) = self.torque_abc(ck)?;
        let eval_torque = |r: f64| -> f64 {
            let r = r.clamp(0.0, 1.0);
            a * r * r + b * r + c
        };
        let r_now = td.rpm_pct();
        let r_next = r_now * (r_up / r_cur);
        let f_now = eval_torque(r_now) * r_cur;
        let f_next = eval_torque(r_next) * r_up;
        if f_now <= 0.0 {
            return None;
        }
        Some(f_next >= f_now * (1.0 + hysteresis))
    }

    pub fn has_data(&mut self, car_key: CarKey) -> bool {
        self.peaks(car_key).1.is_some()
    }

    pub fn is_crossover_mature(&self, car_key: CarKey) -> bool {
        self.max_r.get(&car_key).copied().unwrap_or(0.0) >= Cfg::CROSSOVER_MATURE_MAX_R
    }

    pub fn clear_car(&mut self, car_key: CarKey) {
        self.fits.remove(&car_key);
        self.max_r.remove(&car_key);
        self.min_r.remove(&car_key);
    }

    pub fn dump(&self, car_key: CarKey) -> Option<Value> {
        let fit = self.fits.get(&car_key)?;
        let mut data = fit.to_map();
        if let Some(&max_r) = self.max_r.get(&car_key) {
            data.insert("max_r".into(), json!(max_r));
        }
        if let Some(&min_r) = self.min_r.get(&car_key) {
            data.insert("min_r".into(), json!(min_r));
        }
        Some(Value::Object(data))
    }

    pub fn load(&mut self, car_key: CarKey, data: &Map<String, Value>) {
        self.fits.insert(car_key, ParabolaFit::from_map(data));
        if let Some(max_r) = data.get("max_r").and_then(|v| v.as_f64()) {
            self.max_r.insert(car_key, max_r);
        }
        if let Some(min_r) = data.get("min_r").and_then(|v| v.as_f64()) {
            self.min_r.insert(car_key, min_r);
        }
    }
}

impl Default for PowerCurveDetector {
    fn default() -> Self {
        Self::new()
    }
}
