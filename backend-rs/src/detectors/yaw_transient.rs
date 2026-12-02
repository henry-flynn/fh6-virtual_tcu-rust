use crate::telemetry::model::Telemetry;

#[derive(Debug, Clone)]
pub struct YawTransientDetector {
    yaw_high_since: Option<f64>,
    block_until: f64,
    currently_blocking: bool,
}

impl YawTransientDetector {
    pub const YAW_THRESHOLD: f32 = 0.30;
    pub const TRANSIENT_MAX_MS: f64 = 400.0;
    pub const POST_EVENT_HOLD_MS: f64 = 200.0;

    pub fn new() -> Self {
        Self {
            yaw_high_since: None,
            block_until: 0.0,
            currently_blocking: false,
        }
    }

    pub fn update(&mut self, td: &Telemetry, now: f64) -> bool {
        let yaw_high = td.ang_vel_z.abs() > Self::YAW_THRESHOLD;

        if yaw_high {
            let since = *self.yaw_high_since.get_or_insert(now);
            let duration_ms = (now - since) * 1000.0;
            if duration_ms < Self::TRANSIENT_MAX_MS {
                self.block_until = now + (Self::POST_EVENT_HOLD_MS / 1000.0);
                self.currently_blocking = true;
                return true;
            }
            self.currently_blocking = false;
            return false;
        }

        self.yaw_high_since = None;
        self.currently_blocking = now < self.block_until;
        self.currently_blocking
    }

    pub fn is_blocking(&self) -> bool {
        self.currently_blocking
    }
}

impl Default for YawTransientDetector {
    fn default() -> Self {
        Self::new()
    }
}
