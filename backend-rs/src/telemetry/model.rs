use crate::telemetry::car_key::{compute_tune_signature, CarKey, CarKeyBase};

#[derive(Debug, Clone)]
pub struct Telemetry {
    pub is_race_on: i32,
    pub engine_max_rpm: f32,
    pub current_rpm: f32,
    pub accel_x: f32,
    pub accel_y: f32,
    pub accel_z: f32,
    pub vel_x: f32,
    pub vel_y: f32,
    pub vel_z: f32,
    pub ang_vel_x: f32,
    pub ang_vel_y: f32,
    pub ang_vel_z: f32,
    pub speed_ms: f32,
    pub power_w: f32,
    pub torque_nm: f32,
    pub boost_raw: f32,
    pub accel_raw: u8,
    pub brake_raw: u8,
    pub clutch_raw: u8,
    pub gear: u8,
    pub car_ordinal: i32,
    pub car_class: i32,
    pub pi: i32,
    pub session_timestamp: u32,
    pub idle_rpm: f32,
    pub drivetrain: i32,
    pub num_cylinders: i32,
    pub slip_fl: f32,
    pub slip_fr: f32,
    pub slip_rl: f32,
    pub slip_rr: f32,
    pub is_shifting: bool,
    pub profile_tune_id: i64,
}

impl Default for Telemetry {
    fn default() -> Self {
        Self {
            is_race_on: 0,
            engine_max_rpm: 8000.0,
            current_rpm: 0.0,
            accel_x: 0.0,
            accel_y: 0.0,
            accel_z: 0.0,
            vel_x: 0.0,
            vel_y: 0.0,
            vel_z: 0.0,
            ang_vel_x: 0.0,
            ang_vel_y: 0.0,
            ang_vel_z: 0.0,
            speed_ms: 0.0,
            power_w: 0.0,
            torque_nm: 0.0,
            boost_raw: 0.0,
            accel_raw: 0,
            brake_raw: 0,
            clutch_raw: 0,
            gear: 0,
            car_ordinal: 0,
            car_class: 0,
            pi: 0,
            session_timestamp: 0,
            idle_rpm: 0.0,
            drivetrain: 0,
            num_cylinders: 0,
            slip_fl: 0.0,
            slip_fr: 0.0,
            slip_rl: 0.0,
            slip_rr: 0.0,
            is_shifting: false,
            profile_tune_id: 0,
        }
    }
}

impl Telemetry {
    pub fn rear_slip(&self) -> f64 {
        (self.slip_rl.abs()).max(self.slip_rr.abs()) as f64
    }

    pub fn front_slip(&self) -> f64 {
        (self.slip_fl.abs()).max(self.slip_fr.abs()) as f64
    }

    pub fn speed_effective_ms(&self) -> f64 {
        if self.speed_ms >= 0.0 && self.speed_ms < 200.0 {
            self.speed_ms as f64
        } else {
            let vx = self.vel_x as f64;
            let vy = self.vel_y as f64;
            let vz = self.vel_z as f64;
            (vx * vx + vy * vy + vz * vz).sqrt()
        }
    }

    pub fn speed_kmh(&self) -> f64 {
        self.speed_effective_ms() * 3.6
    }

    pub fn rpm_pct(&self) -> f64 {
        if self.engine_max_rpm > 0.0 {
            self.current_rpm as f64 / self.engine_max_rpm as f64
        } else {
            0.0
        }
    }

    pub fn throttle(&self) -> f64 {
        self.accel_raw as f64 / 255.0
    }

    pub fn brake(&self) -> f64 {
        self.brake_raw as f64 / 255.0
    }

    pub fn drivetrain_name(&self) -> &'static str {
        match self.drivetrain {
            0 => "FWD",
            1 => "RWD",
            2 => "AWD",
            _ => "—",
        }
    }

    pub fn car_key_base(&self) -> CarKeyBase {
        (self.car_ordinal, self.car_class, self.pi)
    }

    pub fn tune_signature(&self) -> i64 {
        compute_tune_signature(
            self.engine_max_rpm,
            self.idle_rpm,
            self.drivetrain,
            self.num_cylinders,
        )
    }

    pub fn car_key(&self) -> CarKey {
        let tune_id = if self.profile_tune_id != 0 {
            self.profile_tune_id
        } else {
            self.tune_signature()
        };
        (self.car_ordinal, self.car_class, self.pi, tune_id)
    }
}
