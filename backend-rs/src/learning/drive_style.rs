use crate::telemetry::model::Telemetry;

#[derive(Debug, Clone)]
pub struct DriveStyleTracker {
    index: f64,
    last_update: f64,
    regime: &'static str,
}

impl DriveStyleTracker {
    pub const TAU_UP_S: f64 = 0.3;
    pub const TAU_DOWN_S: f64 = 6.0;
    pub const REGIME_CRUISE_MAX: f64 = 0.30;
    pub const REGIME_SPORT_MIN: f64 = 0.55;
    pub const HYSTERESIS: f64 = 0.03;

    pub fn new() -> Self {
        Self {
            index: 0.0,
            last_update: 0.0,
            regime: "CRUISE",
        }
    }

    pub fn update(&mut self, td: &Telemetry, g_lat: f64, now: f64) -> f64 {
        let mut score = 0.0;
        let thr = td.throttle();
        if thr > 0.65 {
            score += 0.5 * ((thr - 0.65) / 0.35).min(1.0);
        }
        let brk = td.brake();
        if brk > 0.35 {
            score += 0.5 * ((brk - 0.35) / 0.55).min(1.0);
        }
        let abs_g = g_lat.abs();
        if abs_g > 0.4 {
            score += 0.6 * ((abs_g - 0.4) / 0.8).min(1.0);
        }
        let rpm_pct = td.rpm_pct();
        if rpm_pct > 0.65 {
            score += 0.3 * ((rpm_pct - 0.65) / 0.35).min(1.0);
        }
        let target = score.min(1.0);

        if self.last_update == 0.0 {
            self.last_update = now;
            self.index = target * 0.5;
            self.update_regime();
            return self.index;
        }

        let dt = now - self.last_update;
        self.last_update = now;
        if dt <= 0.0 || dt > 1.0 {
            return self.index;
        }

        let tau = if target > self.index {
            Self::TAU_UP_S
        } else {
            Self::TAU_DOWN_S
        };
        let alpha = 1.0 - (-dt / tau).exp();
        self.index += alpha * (target - self.index);
        self.update_regime();
        self.index
    }

    fn update_regime(&mut self) {
        let h = Self::HYSTERESIS;
        match self.regime {
            "CRUISE" => {
                if self.index >= Self::REGIME_CRUISE_MAX + h {
                    self.regime = "ADAPTIVE";
                }
            }
            "ADAPTIVE" => {
                if self.index < Self::REGIME_CRUISE_MAX - h {
                    self.regime = "CRUISE";
                } else if self.index >= Self::REGIME_SPORT_MIN + h {
                    self.regime = "SPORT";
                }
            }
            _ => {
                if self.index < Self::REGIME_SPORT_MIN - h {
                    self.regime = "ADAPTIVE";
                }
            }
        }
    }

    pub fn index(&self) -> f64 {
        self.index
    }

    pub fn regime(&self) -> &'static str {
        self.regime
    }
}

impl Default for DriveStyleTracker {
    fn default() -> Self {
        Self::new()
    }
}
