use crate::telemetry::model::Telemetry;

pub type CarKeyBase = (i32, i32, i32);
pub type CarKey = (i32, i32, i32, i64);

pub const RATIO_DRIFT_THRESHOLD: f64 = 0.22;
pub const RATIO_DRIFT_BASELINE_MIN_SAMPLES: usize = 5;
pub const RATIO_DRIFT_GEAR_FLAG_SAMPLES: usize = 3;
pub const RATIO_DRIFT_GEARS_NEEDED: usize = 2;

pub fn car_key_base(td: &Telemetry) -> CarKeyBase {
    (td.car_ordinal, td.car_class, td.pi)
}

/// Exact bit-packed tune signature matching Python `compute_tune_signature`.
/// Note: `idle` is intentionally NOT masked before `<< 6`, matching the Python expression.
pub fn compute_tune_signature(
    engine_max_rpm: f32,
    idle_rpm: f32,
    drivetrain: i32,
    num_cylinders: i32,
) -> i64 {
    let max_rpm: i64 = if engine_max_rpm > 0.0 {
        engine_max_rpm as i64
    } else {
        0
    };
    let idle: i64 = if idle_rpm > 0.0 { idle_rpm as i64 } else { 0 };
    (max_rpm << 16) | (idle << 6) | (((drivetrain as i64) & 0x3) << 3) | ((num_cylinders as i64) & 0x7)
}

pub fn storage_key(ck: CarKey) -> String {
    format!("{}_{}_{}_{}", ck.0, ck.1, ck.2, ck.3)
}

pub fn storage_key_base(base: CarKeyBase) -> String {
    format!("{}_{}_{}", base.0, base.1, base.2)
}
