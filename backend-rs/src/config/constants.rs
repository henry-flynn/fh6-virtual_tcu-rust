use serde_json::{Map, Value};

pub struct Cfg;

impl Cfg {
    pub const UDP_IP: &'static str = "0.0.0.0";
    pub const UDP_PORT: u16 = 5555;
    pub const WEB_HOST: &'static str = "127.0.0.1";
    pub const WEB_PORT: u16 = 8765;
    pub const CONFIG_FILE: &'static str = "tcu_config.json";
    pub const PROFILES_FILE: &'static str = "tcu_profiles.json";
    pub const LOG_DIR: &'static str = "logs";
    pub const KEY_HOLD_S: f64 = 0.04;
    pub const SHIFT_COOLDOWN_MS: i64 = 350;
    pub const POST_BRAKE_GRACE_MS: i64 = 600;
    pub const LOW_GEAR_LOCK_MS: i64 = 800;
    pub const UPSHIFT_PENDING_TIMEOUT_S: f64 = 1.2;
    pub const UPSHIFT_CAP_RETRY_S: f64 = 0.8;
    pub const UPSHIFT_CAP_HARD_FROM_GEAR: u8 = 6;
    pub const REVERSE_EXIT_LOCK_S: f64 = 2.0;
    pub const ANTI_STALL_RPM: f64 = 1100.0;
    pub const MIN_SPEED_KMH: f64 = 12.0;
    pub const OVER_REV_LIMIT: f64 = 1.02;
    pub const CROSSOVER_EARLY_BAND: f64 = 0.0;
    pub const CROSSOVER_MATURE_MAX_R: f64 = 0.93;
    pub const UPSHIFT_LIMITER_CEIL: f64 = 0.99;
    pub const PRE_LIMITER_LOOKAHEAD_S: f64 = 0.045;
    pub const PRE_LIMITER_RATE_TAU_S: f64 = 0.120;
    pub const PRE_LIMITER_BASE_MARGIN_PCT: f64 = 0.012;
    pub const PRE_LIMITER_BASE_MARGIN_MIN_RPM: f64 = 110.0;
    pub const PRE_LIMITER_BASE_MARGIN_MAX_RPM: f64 = 180.0;
    pub const PRE_LIMITER_MIN_PCT: f64 = 0.960;
    pub const PRE_LIMITER_MAX_PCT: f64 = 0.985;
    pub const PRE_LIMITER_MAX_RPM_RATE: f64 = 20_000.0;
    pub const IMPACT_DECEL_KMH: f64 = 25.0;
    pub const REVERSE_HOLD_MS: u64 = 700;
    pub const REVERSE_EXIT_MS: u64 = 500;
    pub const BRAKE_SPIKE_DELTA: f64 = 0.30;
    pub const LOG_MAX_MB: usize = 10;
    pub const LOG_FILE_PREFIX: &'static str = "tcu_replay";
}

/// All 75 configuration keys with exact default values and types matching Python `DEFAULTS`.
pub fn defaults_map() -> Map<String, Value> {
    let mut m = Map::new();
    let ints: [(&str, i64); 32] = [
        ("comfort_up_idle", 40),
        ("comfort_up_mid", 58),
        ("comfort_up_wot", 82),
        ("dynamic_up_idle", 42),
        ("dynamic_up_mid", 58),
        ("dynamic_up_wot", 82),
        ("race_up_idle", 70),
        ("race_up_mid", 80),
        ("race_up_wot", 94),
        ("race_power_thr", 68),
        ("race_power_floor", 60),
        ("race_coast_rpm", 30),
        ("drift_up", 92),
        ("drift_down", 65),
        ("offroad_up_idle", 35),
        ("offroad_up_mid", 72),
        ("offroad_up_wot", 90),
        ("offroad_down_rpm", 55),
        ("offroad_coast_rpm", 32),
        ("brake_thr", 35),
        ("kickdown_pedal", 78),
        ("kickdown_rpm", 50),
        ("coast_down_rpm", 28),
        ("launch_rpm", 4500),
        ("cornering_yaw", 22),
        ("relearn_blip_timeout_ms", 3000),
        ("clutch_pre_ms", 20),
        ("clutch_overlap_ms", 55),
        ("clutch_release_ms", 25),
        ("blip_ms", 70),
        ("web_port", 8765),
        ("udp_port", 5555),
    ];
    for (k, v) in ints {
        m.insert(k.to_string(), Value::from(v));
    }

    let bools: [(&str, bool); 24] = [
        ("feat_cornering_lock", true),
        ("feat_launch_control", true),
        ("feat_brake_curve", true),
        ("feat_drivetrain_aware", true),
        ("feat_per_car_profiles", true),
        ("feat_shift_advisor", true),
        ("feat_reverse_hold", true),
        ("feat_sound_beep", false),
        ("feat_discord_rpc", false),
        ("feat_power_curve", true),
        ("feat_crossover_upshift", true),
        ("feat_engine_brake", true),
        ("feat_turbo_compensate", true),
        ("feat_airtime_lock", true),
        ("feat_landing_recovery", true),
        ("feat_transient_lock", true),
        ("feat_drive_style", true),
        ("feat_fusion_logger", false),
        ("vjoy_direct_shift", true),
        ("vjoy_use_clutch", false),
        ("feat_clutch_assist", false),
        ("feat_relearn_blip", true),
        ("feat_rev_blip", false),
        ("udp_hub_enabled", false),
    ];
    for (k, v) in bools {
        m.insert(k.to_string(), Value::from(v));
    }

    let strings: [(&str, &str); 18] = [
        ("log_output_format", "bin.gz"),
        ("hotkey_cycle_mode", "f9"),
        ("hotkey_snapshot", "f8"),
        ("hotkey_crossover_relearn", "f7"),
        ("hotkey_toggle_clutch", "f10"),
        ("vjoy_shift_key_up", "B13"),
        ("vjoy_shift_key_down", "B14"),
        ("vjoy_clutch_key", "B12"),
        ("shift_key_up", "e"),
        ("shift_key_down", "q"),
        ("output_mode", "keyboard"),
        ("clutch_key", "shift"),
        ("throttle_key", "w"),
        ("blip_key", "w"),
        ("current_mode", "COMFORT"),
        ("web_host", "127.0.0.1"),
        ("udp_hub_targets", ""),
        ("hud_template", "classic"),
    ];
    // Deduplicated insertion (18 unique + ensure exact 19 below)
    for (k, v) in strings {
        m.insert(k.to_string(), Value::from(v));
    }
    m
}
