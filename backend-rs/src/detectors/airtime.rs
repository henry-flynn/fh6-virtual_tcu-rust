use crate::telemetry::model::Telemetry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AirState {
    pub airborne: bool,
    pub airborne_started: bool,
    pub just_landed: bool,
}

#[derive(Debug, Clone)]
pub struct AirtimeDetector {
    air_streak: u32,
    ground_streak: u32,
    is_airborne: bool,
    landing_until: f64,
}

impl AirtimeDetector {
    pub const FREEFALL_G: f32 = -6.0;
    pub const GROUND_G: f32 = -4.0;
    pub const MIN_SPEED_FOR_AIRBORNE: f64 = 15.0;
    pub const FRAMES_TO_ENGAGE: u32 = 3;
    pub const FRAMES_TO_DISENGAGE: u32 = 2;
    pub const LANDING_WINDOW_S: f64 = 0.75;

    pub fn new() -> Self {
        Self {
            air_streak: 0,
            ground_streak: 0,
            is_airborne: false,
            landing_until: 0.0,
        }
    }

    pub fn update(&mut self, td: &Telemetry, now: f64) -> AirState {
        let falling = td.accel_y < Self::FREEFALL_G && td.speed_kmh() > Self::MIN_SPEED_FOR_AIRBORNE;
        let grounded = td.accel_y > Self::GROUND_G;

        let mut airborne_started = false;
        let mut just_landed = false;

        if !self.is_airborne {
            self.air_streak = if falling { self.air_streak + 1 } else { 0 };
            if self.air_streak >= Self::FRAMES_TO_ENGAGE {
                self.is_airborne = true;
                self.ground_streak = 0;
                airborne_started = true;
            }
        } else {
            self.ground_streak = if grounded { self.ground_streak + 1 } else { 0 };
            if self.ground_streak >= Self::FRAMES_TO_DISENGAGE {
                self.is_airborne = false;
                self.air_streak = 0;
                self.landing_until = now + Self::LANDING_WINDOW_S;
                just_landed = true;
            }
        }

        AirState {
            airborne: self.is_airborne,
            airborne_started,
            just_landed,
        }
    }

    pub fn is_airborne(&self) -> bool {
        self.is_airborne
    }

    pub fn landing_until(&self) -> f64 {
        self.landing_until
    }
}

impl Default for AirtimeDetector {
    fn default() -> Self {
        Self::new()
    }
}
