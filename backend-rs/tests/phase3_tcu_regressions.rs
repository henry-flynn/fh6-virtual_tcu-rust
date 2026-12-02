use std::collections::HashMap;
use std::io::Write;
use std::sync::{Arc, Mutex};

use serde_json::{json, Map};
use tempfile::TempDir;

use virtual_tcu::clock::{Clock, MockClock};
use virtual_tcu::config::constants::Cfg;
use virtual_tcu::config::ConfigStore;
use virtual_tcu::input::OutputInterface;
use virtual_tcu::logic::{
    analyze_shift_latency, TCULogic, LEARN_MATURE_SAMPLES, LEARN_MIN_TOP_FALLBACK,
    LEARN_PLATEAU_S,
};
use virtual_tcu::storage::ProfileStore;
use virtual_tcu::telemetry::{compute_tune_signature, Telemetry, TelemetryLogger, FH6_PACKET_SIZE, LOG_MAGIC};

const CAR_KEY_BASE: (i32, i32, i32) = (100, 5, 800);

fn default_car_key() -> (i32, i32, i32, i64) {
    let sig = compute_tune_signature(8000.0, 0.0, 0, 0);
    (CAR_KEY_BASE.0, CAR_KEY_BASE.1, CAR_KEY_BASE.2, sig)
}

#[derive(Default)]
struct FakeOutput {
    shifts: Mutex<Vec<(String, f64)>>,
    no_clutch_shifts: Mutex<Vec<(u8, u8)>>,
    clock: Mutex<Option<Arc<MockClock>>>,
}

impl FakeOutput {
    fn new(clock: Arc<MockClock>) -> Self {
        Self {
            shifts: Mutex::new(Vec::new()),
            no_clutch_shifts: Mutex::new(Vec::new()),
            clock: Mutex::new(Some(clock)),
        }
    }

    fn shifts(&self) -> Vec<(String, f64)> {
        self.shifts.lock().unwrap().clone()
    }

    fn kinds(&self) -> Vec<String> {
        self.shifts
            .lock()
            .unwrap()
            .iter()
            .map(|(k, _)| k.clone())
            .collect()
    }

    fn ups(&self) -> Vec<(String, f64)> {
        self.shifts
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k == "UP")
            .cloned()
            .collect()
    }

    fn downs(&self) -> Vec<(String, f64)> {
        self.shifts
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.starts_with("DOWN"))
            .cloned()
            .collect()
    }

    fn no_clutch(&self) -> Vec<(u8, u8)> {
        self.no_clutch_shifts.lock().unwrap().clone()
    }
}

impl OutputInterface for FakeOutput {
    fn key_up(&self) -> String {
        "e".to_string()
    }

    fn key_down(&self) -> String {
        "q".to_string()
    }

    fn is_self_press(&self, _key: &str) -> bool {
        false
    }

    fn shift_to(&self, from_gear: u8, target_gear: u8) {
        let now = self
            .clock
            .lock()
            .unwrap()
            .as_ref()
            .map(|c| c.now_unix())
            .unwrap_or(0.0);
        let label = if target_gear > from_gear {
            "UP"
        } else if target_gear + 2 <= from_gear {
            "DOWN2"
        } else {
            "DOWN"
        };
        self.shifts.lock().unwrap().push((label.to_string(), now));
    }

    fn shift_no_clutch(&self, from_gear: u8, target_gear: u8) {
        self.no_clutch_shifts
            .lock()
            .unwrap()
            .push((from_gear, target_gear));
    }

    fn shutdown(&self) {}
}

fn make_td() -> Telemetry {
    let mut t = Telemetry {
        is_race_on: 1,
        engine_max_rpm: 8000.0,
        car_ordinal: CAR_KEY_BASE.0,
        car_class: CAR_KEY_BASE.1,
        pi: CAR_KEY_BASE.2,
        accel_y: 0.0,
        ..Default::default()
    };
    t.profile_tune_id = t.tune_signature();
    t
}

struct TestHarness {
    _tmp: TempDir,
    cfg: Arc<ConfigStore>,
    clock: Arc<MockClock>,
    out: Arc<FakeOutput>,
    tcu: TCULogic,
}

impl TestHarness {
    fn new(mode: &str, seed_ratios: bool) -> Self {
        let tmp = TempDir::new().unwrap();
        let cfg = Arc::new(ConfigStore::from_path(tmp.path().join("cfg.json")));
        let prof = ProfileStore::from_path(tmp.path().join("prof.json"));
        let logger = Arc::new(TelemetryLogger::with_log_dir(tmp.path().to_path_buf()));
        let clock = Arc::new(MockClock::new(1000.0));
        let out = Arc::new(FakeOutput::new(Arc::clone(&clock)));
        let tcu = TCULogic::with_clock(
            out.clone(),
            prof,
            Arc::clone(&cfg),
            logger,
            clock.clone(),
            None,
        );
        tcu.set_mode(mode);
        let ck = default_car_key();
        tcu.set_current_car_key(ck);
        if seed_ratios {
            let ratios = [(1, 120.0), (2, 80.0), (3, 58.0), (4, 44.0), (5, 35.0), (6, 29.0)];
            let counts = [(1, 50), (2, 50), (3, 50), (4, 50), (5, 50), (6, 50)];
            tcu.seed_ratios(ck, &ratios, &counts);
        }
        Self {
            _tmp: tmp,
            cfg,
            clock,
            out,
            tcu,
        }
    }

    fn feed(&self, td: &Telemetry, frames: usize, dt: f64) {
        for _ in 0..frames {
            self.clock.advance(dt);
            self.tcu.process(td.clone(), None);
        }
    }
}

fn seed_parabola(tcu: &TCULogic, max_rpm: f32, peak_r: f32, steepness: f32, max_sample_r: f32) {
    for _ in 0..10 {
        for i in 0..12 {
            let r = 0.25 + (i as f32 / 11.0) * (max_sample_r - 0.25);
            let trq = (400.0 - steepness * (r - peak_r).powi(2)).max(20.0);
            let mut td = make_td();
            td.gear = 4;
            td.engine_max_rpm = max_rpm;
            td.current_rpm = r * max_rpm;
            td.torque_nm = trq;
            td.accel_raw = 255;
            td.profile_tune_id = td.tune_signature();
            tcu.seed_power_curve_sample(&td);
        }
    }
}

#[test]
fn test_hunting_no_oscillation_and_legitimate_band_down() {
    let h = TestHarness::new("RACE", false);
    let max_rpm = 9200.0_f32;
    let ck = (
        CAR_KEY_BASE.0,
        CAR_KEY_BASE.1,
        CAR_KEY_BASE.2,
        compute_tune_signature(max_rpm, 0.0, 0, 0),
    );
    h.tcu.set_current_car_key(ck);
    let ratios = [(1, 130.0), (2, 90.0), (3, 66.0), (4, 50.0), (5, 40.0), (6, 33.0)];
    let counts = [(1, 80), (2, 80), (3, 80), (4, 80), (5, 80), (6, 80)];
    h.tcu.seed_ratios(ck, &ratios, &counts);
    seed_parabola(&h.tcu, max_rpm, 0.55, 1200.0, 0.93);

    let mut td = make_td();
    td.gear = 4;
    td.engine_max_rpm = max_rpm;
    td.current_rpm = (0.598 * max_rpm).floor();
    td.speed_ms = 110.0 / 3.6;
    td.accel_raw = 255;
    td.profile_tune_id = td.tune_signature();

    h.feed(&td, 250, 0.016);

    let shifts = h.out.shifts();
    let mut reversals = 0usize;
    for w in shifts.windows(2) {
        let dir_a = if w[0].0 == "UP" { 1 } else { -1 };
        let dir_b = if w[1].0 == "UP" { 1 } else { -1 };
        if dir_a != dir_b {
            reversals += 1;
        }
    }
    assert!(reversals <= 2, "gear hunting detected: {reversals} in {shifts:?}");

    // Legitimate BAND DOWN in OFFROAD
    let h2 = TestHarness::new("OFFROAD", false);
    h2.tcu.set_current_car_key(ck);
    h2.tcu.seed_ratios(ck, &ratios, &counts);
    seed_parabola(&h2.tcu, max_rpm, 0.55, 1200.0, 0.93);
    let mut td_legit = make_td();
    td_legit.gear = 4;
    td_legit.engine_max_rpm = max_rpm;
    td_legit.current_rpm = (0.46 * max_rpm).floor();
    td_legit.speed_ms = 80.0 / 3.6;
    td_legit.accel_raw = (0.65 * 255.0) as u8;
    td_legit.profile_tune_id = td_legit.tune_signature();
    h2.feed(&td_legit, 30, 0.016);
    assert!(!h2.out.downs().is_empty());
}

#[test]
fn test_upshift_pending_and_top_gear_capping() {
    // 1. Pending blocks repeat
    let h = TestHarness::new("COMFORT", true);
    let mut td = make_td();
    td.gear = 2;
    td.current_rpm = 6800.0;
    td.speed_ms = 80.0 / 3.6;
    td.accel_raw = 255;
    h.feed(&td, 120, 0.016);
    assert_eq!(h.out.ups().len(), 1);

    // 2. Confirmed upshift clears pending timeout without blocking next gear
    let h2 = TestHarness::new("RACE", true);
    h2.cfg.set("feat_crossover_upshift", json!(false));
    h2.cfg.set("feat_turbo_compensate", json!(false));
    let mut td2 = make_td();
    td2.gear = 1;
    td2.current_rpm = 7900.0;
    td2.speed_ms = 70.0 / 3.6;
    td2.accel_raw = 255;
    h2.tcu.set_prev_gear(1);
    let sent_at = h2.clock.now_unix();
    assert!(h2.tcu.shift_up(&td2, 300, "UPSHIFT"));
    assert!((h2.tcu.pending_upshift().1 - (sent_at + 1.2)).abs() < 1e-9);
    assert!((h2.tcu.no_upshift_until() - (sent_at + 0.8)).abs() < 1e-9);

    h2.clock.advance(0.05);
    td2.gear = 2;
    h2.tcu.process(td2.clone(), None);
    assert_eq!(h2.tcu.pending_upshift().0, None);

    h2.clock.set_both(sent_at + 0.81);
    h2.tcu.process(td2, None);
    assert_eq!(h2.out.ups().len(), 2);
    assert_eq!(h2.tcu.pending_upshift().0, Some(2));

    // 3. Failed 6th gear caps top gear at 6
    let h3 = TestHarness::new("COMFORT", true);
    let mut td3 = make_td();
    td3.gear = 6;
    td3.current_rpm = 7600.0;
    td3.speed_ms = 200.0 / 3.6;
    td3.accel_raw = 255;
    h3.feed(&td3, 300, 0.016);
    assert_eq!(h3.out.ups().len(), 1);
    assert_eq!(h3.tcu.upshift_cap(default_car_key()), 6);

    // 4. Failed low gear retries at redline
    let h4 = TestHarness::new("COMFORT", true);
    let mut td4 = make_td();
    td4.gear = 1;
    td4.current_rpm = 7600.0;
    td4.speed_ms = 45.0 / 3.6;
    td4.vel_z = 12.0;
    td4.accel_raw = 255;
    h4.feed(&td4, 250, 0.016);
    let up_n = h4.out.ups().len();
    assert!((2..=6).contains(&up_n), "expected 2..=6 upshifts, got {up_n}");

    // 5. Repeated low-gear rejections never become sticky
    let h5 = TestHarness::new("RACE", true);
    let mut td5 = make_td();
    td5.gear = 1;
    td5.current_rpm = 7600.0;
    td5.speed_ms = 60.0 / 3.6;
    td5.accel_raw = 255;
    let ck = default_car_key();
    for _ in 0..3 {
        h5.tcu.set_pending_upshift(Some(1), h5.clock.now_unix());
        h5.tcu.resolve_pending_upshift(&td5, h5.clock.now_unix());
        assert_eq!(h5.tcu.upshift_cap(ck), 1);

        h5.clock.advance(0.81);
        h5.tcu.maybe_retry_upshift_cap(&td5, h5.clock.now_unix());
        assert_eq!(h5.tcu.upshift_cap(ck), 10);
    }
    assert!(h5.tcu.cap_confirm(ck) >= 2);

    // 6. Manual downshift cancels pending without learning false top
    let h6 = TestHarness::new("COMFORT", true);
    let mut td6 = make_td();
    td6.gear = 6;
    td6.current_rpm = 7600.0;
    td6.speed_ms = 180.0 / 3.6;
    td6.accel_raw = 255;
    h6.tcu.set_prev_gear(6);
    assert!(h6.tcu.shift_up(&td6, 350, "UPSHIFT"));
    h6.clock.advance(0.10);
    td6.gear = 5;
    td6.current_rpm = 5000.0;
    td6.accel_raw = 0;
    h6.tcu.process(td6, None);
    assert_eq!(h6.tcu.pending_upshift().0, None);
}

#[test]
fn test_pre_limiter_upshift_protection() {
    let max_rpm = 9230.0_f32;
    let ck = (
        CAR_KEY_BASE.0,
        CAR_KEY_BASE.1,
        CAR_KEY_BASE.2,
        compute_tune_signature(max_rpm, 0.0, 0, 0),
    );

    // 1. Fast low gear gets earlier pre-limiter ceiling
    let h1 = TestHarness::new("RACE", false);
    h1.tcu.set_current_car_key(ck);
    h1.tcu.seed_rev_limiter(ck, max_rpm as f64);
    h1.tcu.set_rpm_rate(2, max_rpm as f64 * 0.90, 2900.0);
    let mut td = make_td();
    td.gear = 2;
    td.engine_max_rpm = max_rpm;
    td.profile_tune_id = td.tune_signature();
    let ceil_fast = h1.tcu.pre_limiter_ceiling_pct(&td);
    assert!(ceil_fast > 0.970 && ceil_fast < 0.978, "ceil_fast={ceil_fast}");

    // 2. Slow high gear stays close to redline
    h1.tcu.set_rpm_rate(8, max_rpm as f64 * 0.90, 600.0);
    td.gear = 8;
    let ceil_slow = h1.tcu.pre_limiter_ceiling_pct(&td);
    assert!(
        ceil_slow > 0.982 && ceil_slow <= Cfg::PRE_LIMITER_MAX_PCT,
        "ceil_slow={ceil_slow}"
    );

    // 3. Pre-limiter overrides false crossover (wide gear gap keeps crossover=false)
    let h3 = TestHarness::new("RACE", false);
    h3.cfg.set("feat_turbo_compensate", json!(false));
    h3.tcu.set_current_car_key(ck);
    h3.tcu.seed_rev_limiter(ck, max_rpm as f64);
    h3.tcu.set_rpm_rate(2, max_rpm as f64 * 0.90, 2900.0);
    h3.tcu.seed_ratios(ck, &[(2, 80.0), (3, 45.0)], &[(2, 50), (3, 50)]);
    seed_parabola(&h3.tcu, max_rpm, 0.80, 1200.0, 0.96);
    let mut td3 = make_td();
    td3.gear = 2;
    td3.engine_max_rpm = max_rpm;
    td3.current_rpm = 9000.0;
    td3.speed_ms = 90.0 / 3.6;
    td3.accel_raw = 255;
    td3.profile_tune_id = td3.tune_signature();
    assert!(h3.tcu.track_upshift_in_band(&td3, h3.clock.now_unix(), 0.03));
    assert_eq!(h3.out.ups().len(), 1);
    assert_eq!(h3.tcu.tcu_state_sub(), "pre-limiter");

    // 4. Real crossover still shifts before pre-limiter
    let h4 = TestHarness::new("RACE", false);
    h4.cfg.set("feat_turbo_compensate", json!(false));
    h4.tcu.set_current_car_key(ck);
    h4.tcu.seed_rev_limiter(ck, max_rpm as f64);
    h4.tcu.set_rpm_rate(2, max_rpm as f64 * 0.90, 2900.0);
    h4.tcu.seed_ratios(ck, &[(2, 60.0), (3, 48.0)], &[(2, 50), (3, 50)]);
    seed_parabola(&h4.tcu, max_rpm, 0.55, 2500.0, 0.96);
    let mut td4 = td3.clone();
    td4.current_rpm = 8800.0;
    assert!(h4.tcu.track_upshift_in_band(&td4, h4.clock.now_unix(), 0.03));
    assert_eq!(h4.tcu.tcu_state_sub(), "crossover");

    // 5. Learned redline caps immature high-rev model target
    let h5 = TestHarness::new("RACE", false);
    h5.cfg.set("feat_turbo_compensate", json!(false));
    h5.tcu.set_current_car_key(ck);
    h5.tcu.seed_rev_limiter(ck, max_rpm as f64);
    h5.tcu.set_rpm_rate(2, max_rpm as f64 * 0.90, 2900.0);
    seed_parabola(&h5.tcu, max_rpm, 0.85, 400.0, 0.85); // immature (< 0.93) but pp=0.99
    assert!(h5.tcu.track_upshift_in_band(&td3, h5.clock.now_unix(), 0.03));
    assert_eq!(h5.tcu.tcu_state_sub(), "pre-limiter");

    // 6. No learned redline keeps legacy ceiling (0.99)
    let h6 = TestHarness::new("RACE", true);
    h6.tcu.set_rpm_rate(2, 9000.0, 5000.0);
    let mut td6 = make_td();
    td6.gear = 2;
    td6.engine_max_rpm = 10_000.0;
    td6.profile_tune_id = td6.tune_signature();
    assert_eq!(h6.tcu.pre_limiter_ceiling_pct(&td6), Cfg::UPSHIFT_LIMITER_CEIL);

    // 7. RPM rise rate resets on gear change
    let h7 = TestHarness::new("RACE", true);
    let mut td7 = make_td();
    td7.gear = 2;
    td7.current_rpm = 7000.0;
    td7.accel_raw = 255;
    h7.tcu.update_rpm_rise_rate(&td7, 0.016);
    td7.current_rpm = 7100.0;
    h7.tcu.update_rpm_rise_rate(&td7, 0.016);
    assert!(h7.tcu.rpm_rate_state().1 > 0.0);
    td7.gear = 3;
    td7.current_rpm = 5600.0;
    h7.tcu.update_rpm_rise_rate(&td7, 0.016);
    assert_eq!(h7.tcu.rpm_rate_state(), (3, 0.0));

    // 8. Unknown next gear cannot short-shift below race floor (0.94)
    let h8 = TestHarness::new("RACE", false);
    h8.cfg.set("feat_turbo_compensate", json!(false));
    seed_parabola(&h8.tcu, 8000.0, 0.55, 2500.0, 0.96);
    let mut td8 = make_td();
    td8.gear = 3;
    td8.current_rpm = 6800.0;
    td8.speed_ms = 100.0 / 3.6;
    td8.accel_raw = 255;
    assert!(!h8.tcu.track_upshift_in_band(&td8, h8.clock.now_unix(), 0.03));
    td8.current_rpm = 7520.0;
    assert!(h8.tcu.track_upshift_in_band(&td8, h8.clock.now_unix(), 0.03));
}

#[test]
fn test_transmission_detection_and_f7_relearn() {
    let ck = default_car_key();

    // 1. Fast clutchless upshift -> sequential
    let h1 = TestHarness::new("RACE", true);
    h1.cfg.set("feat_clutch_assist", json!(true));
    h1.cfg.set("vjoy_use_clutch", json!(true));
    h1.tcu.shift_to(2, 3);
    assert_eq!(h1.out.no_clutch(), vec![(2, 3)]);
    let mut td3 = make_td();
    td3.gear = 3;
    h1.tcu.detect_transmission_frame(&td3);
    assert_eq!(h1.tcu.racing_transmission(ck), Some(true));
    assert_eq!(h1.tcu.snapshot(Some(&td3))["transmission_type"], json!("sequential"));

    // 2. Slow clutchless upshift -> clutch
    let h2 = TestHarness::new("RACE", true);
    h2.cfg.set("feat_clutch_assist", json!(true));
    h2.tcu.shift_to(2, 3);
    let mut td2 = make_td();
    td2.gear = 2;
    for _ in 0..5 {
        h2.tcu.detect_transmission_frame(&td2);
    }
    h2.tcu.detect_transmission_frame(&td3);
    assert_eq!(h2.tcu.racing_transmission(ck), Some(false));
    assert_eq!(h2.tcu.snapshot(Some(&td3))["transmission_type"], json!("clutch"));

    // 3. Unacknowledged probe retries with clutch
    let h3 = TestHarness::new("RACE", true);
    h3.cfg.set("feat_clutch_assist", json!(true));
    h3.tcu.shift_to(2, 3);
    h3.tcu.set_detect_deadline(h3.clock.now_monotonic() - 1.0);
    h3.tcu.detect_transmission_frame(&td2);
    assert_eq!(h3.tcu.racing_transmission(ck), Some(false));
    assert_eq!(h3.tcu.detect_active(), None);
    assert_eq!(h3.out.kinds(), vec!["UP"]);

    // 4. F7 relearn preserves racing_transmission while clearing rev_limiter/ratios/power_curve
    let h4 = TestHarness::new("RACE", true);
    h4.tcu.set_racing_transmission(ck, true);
    h4.tcu.seed_rev_limiter(ck, 7200.0);
    let mut entry = Map::new();
    entry.insert("racing_transmission".into(), json!(true));
    entry.insert("rev_limiter".into(), json!(7200.0));
    entry.insert("gear_ratios".into(), json!({"1": 120.0}));
    h4.tcu.set_profile_entry(ck, entry);

    assert!(h4.tcu.reset_crossover_learning_no_blip());
    assert_eq!(h4.tcu.racing_transmission(ck), Some(true));
    assert_eq!(h4.tcu.rev_limiter_dump(ck), None);
    let saved = h4.tcu.get_profile_entry(ck).unwrap();
    assert_eq!(saved.get("racing_transmission"), Some(&json!(true)));
    assert!(!saved.contains_key("rev_limiter"));
    assert!(!saved.contains_key("gear_ratios"));

    // 5. Minimum 3.0s relearn blip timeout
    h4.cfg.set("relearn_blip_timeout_ms", json!(1500));
    assert_eq!(h4.tcu.relearn_blip_timeout_s(), 3.0);
}

#[test]
fn test_learn_status_coverage() {
    let ck = default_car_key();

    // 1. 2-gear launch with 1 sample each is NOT learned
    let h1 = TestHarness::new("RACE", false);
    h1.tcu.seed_ratios(ck, &[(1, 240.0), (2, 120.0)], &[(1, 1), (2, 1)]);
    h1.tcu.set_max_gear_seen(ck, 2);
    seed_parabola(&h1.tcu, 8000.0, 0.55, 1500.0, 0.95);
    let mut td = make_td();
    td.gear = 2;
    let (mature, _target, _prog, learned) = h1.tcu.learn_status(&td);
    assert_eq!(mature, 0);
    assert!(!learned);

    // 2. Full 6-gear box with cap + high confidence IS learned
    let h2 = TestHarness::new("RACE", false);
    let ratios: Vec<(u8, f64)> = (1..=6).map(|g| (g, 240.0 / g as f64)).collect();
    let counts: Vec<(u8, usize)> = (1..=6).map(|g| (g, LEARN_MATURE_SAMPLES)).collect();
    h2.tcu.seed_ratios(ck, &ratios, &counts);
    h2.tcu.set_max_gear_seen(ck, 6);
    h2.tcu.set_upshift_cap(ck, 6);
    seed_parabola(&h2.tcu, 8000.0, 0.55, 1500.0, 0.95);
    td.gear = 6;
    let (mature2, target2, prog2, learned2) = h2.tcu.learn_status(&td);
    assert_eq!(target2, 6);
    assert_eq!(mature2, 6);
    assert!((prog2 - 1.0).abs() < 1e-9);
    assert!(learned2);

    // 3. Low power-curve confidence blocks learned
    let h3 = TestHarness::new("RACE", false);
    h3.tcu.seed_ratios(ck, &ratios, &counts);
    h3.tcu.set_max_gear_seen(ck, 6);
    h3.tcu.set_upshift_cap(ck, 6);
    assert!(!h3.tcu.learn_status(&td).3);

    // 4. Plateau fallback without cap (>= 4 gears, >= 30s)
    let h4 = TestHarness::new("RACE", false);
    let r5: Vec<(u8, f64)> = (1..=5).map(|g| (g, 240.0 / g as f64)).collect();
    let c5: Vec<(u8, usize)> = (1..=5).map(|g| (g, LEARN_MATURE_SAMPLES)).collect();
    h4.tcu.seed_ratios(ck, &r5, &c5);
    h4.tcu.set_max_gear_seen(ck, 5);
    seed_parabola(&h4.tcu, 8000.0, 0.55, 1500.0, 0.95);
    td.gear = 5;
    assert!(!h4.tcu.learn_status(&td).3);
    h4.tcu.set_gear_plateau_s(ck, LEARN_PLATEAU_S);
    assert!(h4.tcu.learn_status(&td).3);

    // 5. Plateau below min_top_fallback not learned
    assert!(LEARN_MIN_TOP_FALLBACK > 3);
    let h5 = TestHarness::new("RACE", false);
    let r3: Vec<(u8, f64)> = (1..=3).map(|g| (g, 240.0 / g as f64)).collect();
    let c3: Vec<(u8, usize)> = (1..=3).map(|g| (g, LEARN_MATURE_SAMPLES)).collect();
    h5.tcu.seed_ratios(ck, &r3, &c3);
    h5.tcu.set_max_gear_seen(ck, 3);
    h5.tcu.set_gear_plateau_s(ck, LEARN_PLATEAU_S * 2.0);
    seed_parabola(&h5.tcu, 8000.0, 0.55, 1500.0, 0.95);
    td.gear = 3;
    assert!(!h5.tcu.learn_status(&td).3);

    // 6. Tracking advances max_gear_seen & resets plateau
    let h6 = TestHarness::new("RACE", false);
    let mut td3 = make_td();
    td3.gear = 3;
    td3.speed_ms = 120.0 / 3.6;
    td3.accel_raw = 128;
    h6.feed(&td3, 5, 0.1);
    assert_eq!(h6.tcu.max_gear_seen(ck), 3);
    assert!(h6.tcu.gear_plateau_s(ck) > 0.0);
    let mut td4 = make_td();
    td4.gear = 4;
    td4.speed_ms = 140.0 / 3.6;
    td4.accel_raw = 128;
    h6.feed(&td4, 1, 0.1);
    assert_eq!(h6.tcu.max_gear_seen(ck), 4);
    assert_eq!(h6.tcu.gear_plateau_s(ck), 0.0);
}

#[test]
fn test_race_downshift_and_airtime_hold() {
    // Power demand downshift fires in RACE
    let h1 = TestHarness::new("RACE", true);
    let mut td = make_td();
    td.speed_ms = 130.0 / 3.6;
    td.current_rpm = 35.0 * 130.0;
    td.accel_raw = (0.90 * 255.0) as u8;
    td.gear = 5;
    h1.feed(&td, 20, 0.016);
    assert!(h1.out.kinds().iter().any(|k| k == "DOWN" || k == "DOWN2"));

    // Skips when already in band
    let h2 = TestHarness::new("RACE", true);
    let speed = (0.85 * 8000.0) / 35.0;
    let mut td2 = make_td();
    td2.speed_ms = speed / 3.6;
    td2.current_rpm = 0.85 * 8000.0;
    td2.accel_raw = (0.90 * 255.0) as u8;
    td2.gear = 5;
    h2.feed(&td2, 20, 0.016);
    assert!(h2.out.downs().is_empty());

    // Over-rev guard blocks downshift
    let h3 = TestHarness::new("RACE", true);
    let mut td3 = make_td();
    td3.speed_ms = 110.0 / 3.6;
    td3.current_rpm = 58.0 * 110.0;
    td3.gear = 3;
    assert!(!h3.tcu.shift_down(&td3, 300, "TEST"));
    assert!(h3.out.shifts().is_empty());
    assert_eq!(h3.tcu.tcu_state(), "OVER-REV BLOCKED");

    // Moderate sustained brake: RACE downshifts, COMFORT holds
    let feed_decel = |h: &TestHarness| {
        for i in 0..16 {
            let spd = 135.0 - (i as f32) * 1.2;
            let mut btd = make_td();
            btd.speed_ms = spd / 3.6;
            btd.current_rpm = 44.0 * spd;
            btd.brake_raw = (0.40 * 255.0) as u8;
            btd.gear = 4;
            h.clock.advance(0.016);
            h.tcu.process(btd, None);
        }
    };
    let h_race = TestHarness::new("RACE", true);
    feed_decel(&h_race);
    assert!(!h_race.out.downs().is_empty());

    let h_comf = TestHarness::new("COMFORT", true);
    feed_decel(&h_comf);
    assert!(h_comf.out.downs().is_empty());

    // Global airborne hold blocks MISMATCH while grounded MISMATCH downshifts
    let h_air = TestHarness::new("RACE", true);
    let mut high = make_td();
    high.speed_ms = 140.0 / 3.6;
    high.accel_y = -12.5;
    high.current_rpm = 35.0 * 140.0;
    high.gear = 5;
    h_air.feed(&high, 5, 0.016);
    assert!(h_air.tcu.is_airborne());

    let mut mismatch = make_td();
    mismatch.speed_ms = 30.0 / 3.6;
    mismatch.accel_y = -12.5;
    mismatch.current_rpm = 35.0 * 30.0;
    mismatch.gear = 5;
    h_air.feed(&mismatch, 5, 0.016);
    assert!(h_air.out.shifts().is_empty());
    assert_eq!(h_air.tcu.tcu_state(), "AIRBORNE");

    let h_gnd = TestHarness::new("RACE", true);
    mismatch.accel_y = 0.0;
    h_gnd.feed(&mismatch, 1, 0.016);
    assert!(!h_gnd.out.downs().is_empty());
}

#[test]
fn test_impact_recovery_and_standstill_spam_guard() {
    // Impact breaks post-shift lock
    let h1 = TestHarness::new("RACE", true);
    let mut fast = make_td();
    fast.speed_ms = 120.0 / 3.6;
    fast.current_rpm = 29.0 * 120.0;
    fast.gear = 6;
    h1.feed(&fast, 1, 0.016);
    h1.tcu
        .set_locks(h1.clock.now_unix() + 1.0, h1.clock.now_unix() + 1.0);
    let mut crash = make_td();
    crash.speed_ms = 18.0 / 3.6;
    crash.current_rpm = 29.0 * 18.0;
    crash.gear = 6;
    h1.feed(&crash, 1, 0.016);
    assert!(!h1.out.downs().is_empty());
    assert_eq!(h1.tcu.tcu_state(), "MISMATCH");

    // Normal 10 km/h decel respects POST-SHIFT
    let h2 = TestHarness::new("RACE", true);
    h2.feed(&fast, 1, 0.016);
    h2.tcu.set_locks(h2.clock.now_unix() + 1.0, 0.0);
    let mut slower = make_td();
    slower.speed_ms = 110.0 / 3.6;
    slower.current_rpm = 29.0 * 110.0;
    slower.gear = 6;
    h2.feed(&slower, 1, 0.016);
    assert!(h2.out.shifts().is_empty());
    assert_eq!(h2.tcu.tcu_state(), "POST-SHIFT");

    // just_impacted threshold
    h2.tcu
        .push_speed_history(&[100.0, 100.0 - (Cfg::IMPACT_DECEL_KMH - 1.0)]);
    assert!(!h2.tcu.just_impacted());
    h2.tcu
        .push_speed_history(&[100.0, 100.0 - (Cfg::IMPACT_DECEL_KMH + 5.0)]);
    assert!(h2.tcu.just_impacted());

    // RACE & OFFROAD coast downshift recovers tall gear
    for mode in ["RACE", "OFFROAD"] {
        let hc = TestHarness::new(mode, true);
        let mut coast = make_td();
        coast.speed_ms = 75.0 / 3.6;
        coast.current_rpm = 29.0 * 75.0;
        coast.gear = 6;
        let mut fired_state = String::new();
        for _ in 0..5 {
            let before = hc.out.shifts().len();
            hc.clock.advance(0.016);
            hc.tcu.process(coast.clone(), None);
            if hc.out.shifts().len() > before {
                fired_state = hc.tcu.tcu_state();
            }
        }
        assert!(!hc.out.downs().is_empty());
        assert_eq!(fired_state, "COAST DOWN");
    }

    // Standstill braking spam guard
    let hs = TestHarness::new("RACE", true);
    let mut stopped = make_td();
    stopped.gear = 3;
    stopped.current_rpm = 900.0;
    stopped.speed_ms = 0.5;
    stopped.brake_raw = 255;
    hs.feed(&stopped, 200, 0.016);
    let n = hs.out.downs().len();
    assert!((1..=15).contains(&n), "unexpected standstill downshift count: {n}");
}

#[test]
fn test_ratio_drift_slot_splitting_and_snapshot_schema() {
    let h = TestHarness::new("RACE", false);
    let ck = default_car_key();
    let mut baseline = HashMap::new();
    baseline.insert(1_u8, 100.0);
    baseline.insert(2_u8, 40.0);
    baseline.insert(3_u8, 25.0);
    h.tcu.set_baseline_ratios(ck, baseline);
    h.tcu.set_tune_id_for_base(CAR_KEY_BASE, ck.3);

    // ~30% shorter gearbox in 2nd and 3rd
    let mut g2 = make_td();
    g2.gear = 2;
    g2.speed_ms = 10.0;
    g2.current_rpm = 1872.0;
    g2.accel_raw = 255;
    g2.torque_nm = 400.0;
    g2.profile_tune_id = ck.3;

    let mut g3 = make_td();
    g3.gear = 3;
    g3.speed_ms = 10.0;
    g3.current_rpm = 1188.0;
    g3.accel_raw = 255;
    g3.torque_nm = 400.0;
    g3.profile_tune_id = ck.3;

    // Single drifted gear must NOT split
    for _ in 0..4 {
        h.tcu.check_tune_ratio_drift(&mut g2);
    }
    assert_eq!(h.tcu.tune_id_for_base(CAR_KEY_BASE), Some(ck.3));

    // Second drifted gear triggers split
    for _ in 0..4 {
        h.tcu.check_tune_ratio_drift(&mut g3);
    }
    let new_id = h.tcu.tune_id_for_base(CAR_KEY_BASE).unwrap();
    assert_ne!(new_id, ck.3);
    let new_ck = h.tcu.current_car_key().unwrap();
    assert_eq!(new_ck.3, new_id);
    assert!(!h.tcu.has_baseline_ratios(new_ck));

    // Snapshot schema: offline vs live vs car_ordinal == 0
    let offline_snap = h.tcu.snapshot(None);
    assert_eq!(offline_snap["tcu_state"], json!("OFFLINE"));
    assert_eq!(offline_snap["transmission_type"], json!("unknown"));
    assert_eq!(offline_snap["drivetrain"], json!("—"));

    let mut no_car_td = make_td();
    no_car_td.car_ordinal = 0;
    no_car_td.gear = 2;
    let no_car_snap = h.tcu.snapshot(Some(&no_car_td));
    assert!(no_car_snap["transmission_type"].is_null());

    // Learning metadata round-trips through save_profiles -> ProfileStore reload
    let tmp = TempDir::new().unwrap();
    let prof_path = tmp.path().join("prof.json");
    let cfg = Arc::new(ConfigStore::from_path(tmp.path().join("cfg.json")));
    let prof = ProfileStore::from_path(&prof_path);
    let tcu_save = TCULogic::new(
        Arc::new(FakeOutput::default()),
        prof,
        cfg,
        Arc::new(TelemetryLogger::with_log_dir(tmp.path().to_path_buf())),
        None,
    );
    tcu_save.set_current_car_key(ck);
    tcu_save.set_signature_for_key(ck, g2.tune_signature());
    tcu_save.set_max_gear_seen(ck, 6);
    tcu_save.set_gear_plateau_s(ck, 12.5);
    tcu_save.set_upshift_cap(ck, 6);
    tcu_save.save_profiles();

    let reloaded = ProfileStore::from_path(&prof_path);
    let saved_entry = reloaded.get(ck).unwrap();
    assert_eq!(saved_entry["learning_state"]["max_gear_seen"], json!(6));
    assert_eq!(saved_entry["learning_state"]["upshift_cap"], json!(6));
}

#[test]
fn test_clutch_ab_shift_latency_analysis() {
    let tmp = TempDir::new().unwrap();
    let replay_path = tmp.path().join("ab_test.bin.gz");
    {
        let f = std::fs::File::create(&replay_path).unwrap();
        let mut gz = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        gz.write_all(LOG_MAGIC).unwrap();
        for i in 0..20_u32 {
            let mut pkt = vec![0u8; FH6_PACKET_SIZE];
            pkt[0..4].copy_from_slice(&1_i32.to_le_bytes());
            pkt[8..12].copy_from_slice(&8000.0_f32.to_le_bytes());
            pkt[16..20].copy_from_slice(&(if i < 5 { 7800.0_f32 } else { 5200.0_f32 }).to_le_bytes());
            pkt[212..216].copy_from_slice(&100_i32.to_le_bytes());
            pkt[216..220].copy_from_slice(&5_i32.to_le_bytes());
            pkt[220..224].copy_from_slice(&800_i32.to_le_bytes());
            pkt[256..260].copy_from_slice(&25.0_f32.to_le_bytes());
            pkt[315] = 255;
            pkt[319] = if i < 5 { 1 } else { 2 };

            gz.write_all(&(i * 20).to_le_bytes()).unwrap();
            gz.write_all(&(pkt.len() as u16).to_le_bytes()).unwrap();
            gz.write_all(&pkt).unwrap();
        }
        gz.finish().unwrap();
    }

    let mut out = Vec::new();
    analyze_shift_latency(&[replay_path], &mut out).unwrap();
    let report = String::from_utf8(out).unwrap();
    assert!(report.contains("=== Shift Latency A/B Analysis ==="));
    assert!(report.contains("ab_test.bin.gz:"));
}

#[test]
fn test_snapshot_resolves_split_slot_from_raw_telemetry() {
    let tmp = TempDir::new().unwrap();
    let cfg_path = tmp.path().join("cfg.json");
    let prof_path = tmp.path().join("prof.json");

    let raw = Telemetry {
        is_race_on: 1,
        engine_max_rpm: 8500.0,
        idle_rpm: 900.0,
        current_rpm: 5500.0,
        car_ordinal: 1273,
        car_class: 1,
        pi: 500,
        drivetrain: 0,
        num_cylinders: 4,
        speed_ms: 25.0,
        accel_raw: 200,
        gear: 3,
        profile_tune_id: 0,
        ..Default::default()
    };
    let split_tune_id: i64 = 1_796_180_101;
    assert_ne!(split_tune_id, raw.tune_signature());
    let split_ck = (1273, 1, 500, split_tune_id);

    {
        let cfg = Arc::new(ConfigStore::from_path(&cfg_path));
        let prof = ProfileStore::from_path(&prof_path);
        let logger = Arc::new(TelemetryLogger::with_log_dir(tmp.path().to_path_buf()));
        let clock = Arc::new(MockClock::new(1000.0));
        let out = Arc::new(FakeOutput::new(Arc::clone(&clock)));
        let seed_tcu = TCULogic::with_clock(out, prof, cfg, logger, clock, None);
        seed_tcu.set_current_car_key(split_ck);
        seed_tcu.set_signature_for_key(split_ck, raw.tune_signature());
        seed_tcu.set_racing_transmission(split_ck, false);
        seed_tcu.seed_ratios(
            split_ck,
            &[(1, 140.0), (2, 95.0), (3, 68.0), (4, 52.0), (5, 42.0)],
            &[
                (1, LEARN_MATURE_SAMPLES),
                (2, LEARN_MATURE_SAMPLES),
                (3, LEARN_MATURE_SAMPLES),
                (4, LEARN_MATURE_SAMPLES),
                (5, LEARN_MATURE_SAMPLES),
            ],
        );
        seed_tcu.set_max_gear_seen(split_ck, 5);
        seed_tcu.set_upshift_cap(split_ck, 5);
        seed_tcu.set_gear_plateau_s(split_ck, LEARN_PLATEAU_S);

        for _ in 0..10 {
            for i in 0..12 {
                let r = 0.25 + (i as f32 / 11.0) * (0.95 - 0.25);
                let trq = (400.0 - 1500.0 * (r - 0.55).powi(2)).max(20.0);
                let mut ptd = raw.clone();
                ptd.gear = 4;
                ptd.current_rpm = r * ptd.engine_max_rpm;
                ptd.torque_nm = trq;
                ptd.accel_raw = 255;
                ptd.profile_tune_id = split_tune_id;
                seed_tcu.seed_power_curve_sample(&ptd);
            }
        }
        seed_tcu.save_profiles();
    }

    let cfg = Arc::new(ConfigStore::from_path(&cfg_path));
    let prof = ProfileStore::from_path(&prof_path);
    let logger = Arc::new(TelemetryLogger::with_log_dir(tmp.path().to_path_buf()));
    let clock = Arc::new(MockClock::new(2000.0));
    let out = Arc::new(FakeOutput::new(Arc::clone(&clock)));
    let tcu = TCULogic::with_clock(out, prof, cfg, logger, clock, None);

    tcu.process(raw.clone(), None);
    let snap = tcu.snapshot(Some(&raw));
    assert_eq!(snap["transmission_type"], json!("clutch"));
    assert_eq!(snap["calibrated"], json!(true));
    assert!(snap["learn_mature_gears"].as_u64().unwrap() >= 2);
    assert!(snap["learn_progress"].as_f64().unwrap() > 0.0);
    assert_eq!(snap["crossover_learned"], json!(true));
    assert_eq!(snap["power_curve_learned"], json!(true));
    assert!(snap["peak_power_rpm_pct"].is_number());
    assert!(snap["peak_torque_rpm_pct"].is_number());

    let (mature, _target, progress, learned) = tcu.learn_status(&raw);
    assert!(mature >= 2);
    assert!(progress > 0.0);
    assert!(learned);
}
