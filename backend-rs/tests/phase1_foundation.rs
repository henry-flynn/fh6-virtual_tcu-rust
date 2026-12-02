use std::collections::HashMap;
use std::fs;
use std::sync::Arc;

use serde_json::{json, Map, Value};
use tempfile::TempDir;

use virtual_tcu::clock::MockClock;
use virtual_tcu::config::constants::defaults_map;
use virtual_tcu::config::web_bind::{
    format_startup_urls, network_status, resolve_bind, valid_bind_host,
};
use virtual_tcu::config::ConfigStore;
use virtual_tcu::core::{Mode, MODE_ORDER};
use virtual_tcu::detectors::{AirtimeDetector, ReverseHoldDetector, ReverseHoldEvent, YawTransientDetector};
use virtual_tcu::learning::{
    DriveStyleTracker, GearRatioCalibrator, PowerCurveDetector, RevLimiterDetector,
};
use virtual_tcu::paths;
use virtual_tcu::state::{GraphBuffer, SessionStats, ShiftHistory, Watchdog};
use virtual_tcu::storage::ProfileStore;
use virtual_tcu::telemetry::{
    compute_tune_signature, parse_fh6_packet, storage_key, Telemetry, FH6_PACKET_SIZE,
};

fn make_td() -> Telemetry {
    Telemetry {
        is_race_on: 1,
        engine_max_rpm: 8000.0,
        car_ordinal: 100,
        car_class: 5,
        pi: 800,
        accel_y: 0.0,
        ..Default::default()
    }
}

#[test]
fn test_paths_legacy_migration() {
    let tmp = TempDir::new().unwrap();
    let legacy = tmp.path().join("legacy");
    let data = tmp.path().join("data");
    fs::create_dir_all(&legacy).unwrap();
    fs::create_dir_all(&data).unwrap();

    fs::write(legacy.join("tcu_config.json"), r#"{"web_port":8765}"#).unwrap();
    fs::write(legacy.join("tcu_profiles.json"), r#"{"version":1}"#).unwrap();
    // Existing target must NOT be overwritten
    fs::write(data.join("tcu_profiles.json"), r#"{"version":1,"existing":true}"#).unwrap();

    paths::migrate_legacy_files(&legacy, &data);

    assert!(legacy.join("tcu_config.json").is_file());
    assert!(data.join("tcu_config.json").is_file());
    assert_eq!(
        fs::read_to_string(data.join("tcu_profiles.json")).unwrap(),
        r#"{"version":1,"existing":true}"#
    );
}

#[test]
fn test_mode_cycle_order() {
    assert_eq!(
        MODE_ORDER.iter().map(|m| m.as_str()).collect::<Vec<_>>(),
        vec!["COMFORT", "RACE", "DRIFT", "OFFROAD", "MANUAL"]
    );
    assert_eq!(Mode::from_str_exact("RACE"), Some(Mode::Race));
    assert_eq!(Mode::from_str_exact("DYNAMIC"), None);
}

#[test]
fn test_config_defaults_migration_clamping_and_corrupt() {
    let tmp = TempDir::new().unwrap();
    let cfg_path = tmp.path().join("tcu_config.json");

    // 1. Auto-creation with all 74 defaults
    let store = ConfigStore::from_path(&cfg_path);
    assert_eq!(defaults_map().len(), 74);
    assert_eq!(store.data_snapshot().len(), 74);
    assert!(cfg_path.is_file());

    // 2. Clamping and casing rules in set()
    store.set("blip_ms", json!(999));
    assert_eq!(store.get_i64("blip_ms", 0), 150);
    store.set("relearn_blip_timeout_ms", json!(100));
    assert_eq!(store.get_i64("relearn_blip_timeout_ms", 0), 500);
    store.set("launch_rpm", json!(12000));
    assert_eq!(store.get_i64("launch_rpm", 0), 10000);
    store.set("clutch_pre_ms", json!(200));
    assert_eq!(store.get_i64("clutch_pre_ms", 0), 100);
    store.set("shift_key_up", json!("  E "));
    assert_eq!(store.get_str("shift_key_up", ""), "e");
    store.set("shift_key_up", json!("   "));
    assert_eq!(store.get_str("shift_key_up", ""), "e");
    store.set("current_mode", json!("race"));
    assert_eq!(store.get_str("current_mode", ""), "RACE");

    // Network keys ignored by set()
    store.set("web_port", json!(9999));
    assert_eq!(store.get_i64("web_port", 0), 8765);

    // 3. set_network validation + clamping
    assert_eq!(
        store.set_network("bad-host", &json!(8765), &json!(5555)),
        Err("invalid_host")
    );
    assert_eq!(
        store.set_network("0.0.0.0", &json!("abc"), &json!(5555)),
        Err("invalid_port")
    );
    assert_eq!(
        store.set_network("0.0.0.0", &json!(80), &json!(70000)),
        Ok(())
    );
    assert_eq!(store.get_i64("web_port", 0), 1024);
    assert_eq!(store.get_i64("udp_port", 0), 65535);

    // 4. DYNAMIC -> COMFORT migration on load()
    let mig_path = tmp.path().join("mig.json");
    fs::write(
        &mig_path,
        r#"{"current_mode":"DYNAMIC","web_host":"127.0.0.1","web_port":8765,"udp_port":5555}"#,
    )
    .unwrap();
    let mig_store = ConfigStore::from_path(&mig_path);
    assert_eq!(mig_store.get_str("current_mode", ""), "COMFORT");

    // 5. Corrupt file archived to .json.corrupt
    let bad_path = tmp.path().join("bad.json");
    fs::write(&bad_path, "{not valid json").unwrap();
    let bad_store = ConfigStore::from_path(&bad_path);
    assert!(tmp.path().join("bad.json.corrupt").is_file());
    assert_eq!(bad_store.get_str("current_mode", ""), "COMFORT");
}

#[test]
fn test_web_bind_helpers() {
    assert!(valid_bind_host("0.0.0.0"));
    assert!(valid_bind_host("127.0.0.1"));
    assert!(valid_bind_host("192.168.1.50"));
    assert!(!valid_bind_host("::1"));
    assert!(!valid_bind_host("999.0.0.1"));

    let tmp = TempDir::new().unwrap();
    let cfg = ConfigStore::from_path(tmp.path().join("cfg.json"));
    assert_eq!(resolve_bind(&cfg), ("127.0.0.1".to_string(), 8765));
    let urls = format_startup_urls(&cfg);
    assert_eq!(urls, vec!["http://127.0.0.1:8765"]);
    let ns = network_status(&cfg);
    assert_eq!(ns["udp_port"], json!(5555));
}

#[test]
fn test_car_key_unmasked_tune_signature_and_profiles() {
    // Verify exact unmasked bit-OR parity with Python: idle=1200 overlaps into bits 16+
    let sig = compute_tune_signature(8000.0, 1200.0, 2, 6);
    let expected = (8000_i64 << 16) | (1200_i64 << 6) | (2_i64 << 3) | 6_i64;
    assert_eq!(sig, expected);

    let tmp = TempDir::new().unwrap();
    let prof_path = tmp.path().join("tcu_profiles.json");

    // Legacy flat file migration
    fs::write(
        &prof_path,
        json!({
            "100_5_800_12345": {
                "tune_signature": sig,
                "updated_at": "2026-01-01T00:00:00+00:00",
                "racing_transmission": true
            },
            "100_5_800_99999": {
                "tune_signature": sig,
                "updated_at": "2026-06-01T00:00:00+00:00",
                "racing_transmission": false
            }
        })
        .to_string(),
    )
    .unwrap();

    let mut store = ProfileStore::from_path(&prof_path);
    assert_eq!(store.data.len(), 2);
    // Re-read file to verify it migrated to version 1 schema
    let saved: Value = serde_json::from_str(&fs::read_to_string(&prof_path).unwrap()).unwrap();
    assert_eq!(saved["version"], json!(1));
    assert!(saved["profiles"].is_object());

    // find_tune_key returns newest updated_at
    assert_eq!(store.find_tune_key((100, 5, 800), sig), Some((100, 5, 800, 99999)));
    // Fallback to legacy 3-part key
    let mut legacy_entry = Map::new();
    legacy_entry.insert("legacy".into(), json!(true));
    store.data.insert("77_3_700".into(), legacy_entry);
    assert_eq!(
        store.get((77, 3, 700, 555)).and_then(|m| m.get("legacy")).and_then(|v| v.as_bool()),
        Some(true)
    );

    assert_eq!(storage_key((100, 5, 800, 99999)), "100_5_800_99999");

    // Incompatible schema archives to .incompatible.bak
    let inc_path = tmp.path().join("inc.json");
    fs::write(&inc_path, "[1, 2, 3]").unwrap();
    let inc_store = ProfileStore::from_path(&inc_path);
    assert!(tmp.path().join("inc.json.incompatible.bak").is_file());
    assert!(inc_store.data.is_empty());
}

#[test]
fn test_fh6_packet_parser() {
    assert!(parse_fh6_packet(&vec![0u8; FH6_PACKET_SIZE - 1]).is_none());

    let mut pkt = vec![0u8; FH6_PACKET_SIZE + 8];
    pkt[0..4].copy_from_slice(&1_i32.to_le_bytes());
    pkt[4..8].copy_from_slice(&42000_u32.to_le_bytes());
    pkt[8..12].copy_from_slice(&8500.0_f32.to_le_bytes());
    pkt[12..16].copy_from_slice(&900.0_f32.to_le_bytes());
    pkt[16..20].copy_from_slice(&6200.0_f32.to_le_bytes());
    pkt[32..36].copy_from_slice(&30.0_f32.to_le_bytes());
    pkt[40..44].copy_from_slice(&40.0_f32.to_le_bytes());
    pkt[212..216].copy_from_slice(&2024_i32.to_le_bytes());
    pkt[216..220].copy_from_slice(&6_i32.to_le_bytes());
    pkt[220..224].copy_from_slice(&900_i32.to_le_bytes());
    pkt[224..228].copy_from_slice(&2_i32.to_le_bytes());
    pkt[228..232].copy_from_slice(&8_i32.to_le_bytes());
    pkt[256..260].copy_from_slice(&250.0_f32.to_le_bytes()); // >= 200 -> fallback to vel norm (50 m/s)
    pkt[260..264].copy_from_slice(&450_000.0_f32.to_le_bytes());
    pkt[264..268].copy_from_slice(&600.0_f32.to_le_bytes());
    pkt[315] = 255;
    pkt[316] = 128;
    pkt[317] = 64;
    pkt[319] = 11; // > 10 => is_shifting = true

    let td = parse_fh6_packet(&pkt).unwrap();
    assert_eq!(td.is_race_on, 1);
    assert_eq!(td.session_timestamp, 42000);
    assert_eq!(td.engine_max_rpm, 8500.0);
    assert_eq!(td.gear, 11);
    assert!(td.is_shifting);
    assert!((td.speed_effective_ms() - 50.0).abs() < 1e-6);
    assert!((td.speed_kmh() - 180.0).abs() < 1e-4);
    assert_eq!(td.drivetrain_name(), "AWD");
}

#[test]
fn test_state_containers() {
    let clock = Arc::new(MockClock::new(1000.0));
    let gb = GraphBuffer::with_clock(300, clock.clone());
    let mut td = make_td();
    td.current_rpm = 4000.0;
    td.speed_ms = 25.0;
    td.accel_raw = 255;
    td.gear = 3;
    for _ in 0..305 {
        clock.advance(0.016);
        gb.push(&td);
    }
    let gsnap = gb.snapshot();
    assert_eq!(gsnap.len(), 300);

    let stats = SessionStats::with_clock(clock.clone());
    stats.record_shift("DOWN", "BRAKE KICKDOWN"); // KICKDOWN takes precedence over BRAKE
    stats.record_shift("DOWN", "BRAKE DOWN");
    stats.record_shift("UP", "UPSHIFT");
    stats.update_peaks(&td, 1.2, -0.5, 300.0);
    clock.advance(5.0);
    let ssnap = stats.snapshot();
    assert_eq!(ssnap["upshifts"], json!(1));
    assert_eq!(ssnap["downshifts"], json!(2));
    assert_eq!(ssnap["kickdowns"], json!(1));
    assert_eq!(ssnap["brake_downs"], json!(1));
    assert_eq!(ssnap["cars_driven"], json!(1));
    assert!((ssnap["avg_throttle"].as_f64().unwrap() - 100.0).abs() < 1e-6);

    let sh = ShiftHistory::with_clock(20, clock.clone());
    sh.record("UP", &td, "UPSHIFT", "RACE", None, None);
    sh.record("DOWN", &td, "BRAKE", "RACE", Some("AIRBORNE"), Some(1005.0));
    let hsnap = sh.snapshot();
    assert_eq!(hsnap.len(), 2);
    assert!(hsnap[0].get("shift_sent_at").is_none());
    assert!(hsnap[0].get("blocked_by").unwrap().is_null());
    assert_eq!(hsnap[1]["shift_sent_at"], json!(1005.0));

    let wd = Watchdog::with_clock(clock.clone());
    assert!(!wd.check()); // never beat yet
    wd.heartbeat();
    assert!(!wd.check());
    clock.advance(5.1);
    assert!(wd.check());
}

#[test]
fn test_detectors() {
    // AirtimeDetector
    let mut air = AirtimeDetector::new();
    let mut td = make_td();
    td.speed_ms = 20.0; // 72 km/h
    td.accel_y = -12.0;

    let s1 = air.update(&td, 1.0);
    let s2 = air.update(&td, 1.016);
    assert!(!s1.airborne && !s2.airborne);
    let s3 = air.update(&td, 1.032);
    assert!(s3.airborne && s3.airborne_started);

    // Hysteresis band (-5.0) resets ground streak
    td.accel_y = 0.0;
    let g1 = air.update(&td, 1.5);
    assert!(g1.airborne);
    td.accel_y = -5.0;
    let mid = air.update(&td, 1.516);
    assert!(mid.airborne);
    td.accel_y = 0.0;
    let g2 = air.update(&td, 1.532);
    assert!(g2.airborne); // streak had reset, needs 2 consecutive grounded frames
    let g3 = air.update(&td, 1.548);
    assert!(!g3.airborne && g3.just_landed);
    assert!((air.landing_until() - (1.548 + 0.75)).abs() < 1e-9);

    // ReverseHoldDetector
    let mut rev = ReverseHoldDetector::new();
    let mut shifts = Vec::new();
    let mut stopped = make_td();
    stopped.gear = 1;
    stopped.speed_ms = 0.0;
    assert_eq!(
        rev.update(&stopped, true, false, 10.0, |f, t| shifts.push((f, t))),
        None
    );
    assert_eq!(
        rev.update(&stopped, true, false, 10.75, |f, t| shifts.push((f, t))),
        Some(ReverseHoldEvent::EngagedReverse)
    );
    assert_eq!(shifts, vec![(1, 0)]);
    // Cannot re-trigger without releasing Q
    assert_eq!(
        rev.update(&stopped, true, false, 12.0, |f, t| shifts.push((f, t))),
        None
    );
    rev.update(&stopped, false, false, 12.1, |f, t| shifts.push((f, t)));
    stopped.gear = 0;
    rev.update(&stopped, false, true, 13.0, |f, t| shifts.push((f, t)));
    assert_eq!(
        rev.update(&stopped, false, true, 13.55, |f, t| shifts.push((f, t))),
        Some(ReverseHoldEvent::ExitedReverse)
    );
    assert_eq!(shifts, vec![(1, 0), (0, 1)]);

    // YawTransientDetector
    let mut yaw = YawTransientDetector::new();
    let mut ytd = make_td();
    ytd.ang_vel_z = 0.5;
    assert!(yaw.update(&ytd, 1.0));
    assert!(yaw.update(&ytd, 1.35));
    // Sustained >= 400ms releases block (drift)
    assert!(!yaw.update(&ytd, 1.45));
    // Brief transient followed by release holds 200ms settle window
    let mut yaw2 = YawTransientDetector::new();
    assert!(yaw2.update(&ytd, 2.0));
    ytd.ang_vel_z = 0.0;
    assert!(yaw2.update(&ytd, 2.1));
    assert!(!yaw2.update(&ytd, 2.35));
}

#[test]
fn test_learning_engines() {
    // 1. GearRatioCalibrator: tall top gear (~14 rpm/kmh) & engine-brake exclusion
    let mut cal = GearRatioCalibrator::new();
    let mut td = make_td();
    td.gear = 5;
    td.speed_ms = 400.0 / 3.6;
    td.current_rpm = 5600.0; // ratio = 14.0
    td.torque_nm = 500.0;
    td.power_w = 200_000.0;
    td.accel_raw = 255;
    for _ in 0..6 {
        cal.observe(&td);
    }
    assert!((cal.get_ratios(td.car_key()).unwrap()[&5] - 14.0).abs() < 1e-6);

    // Overrun sample (throttle > 0.45 && power_w < 0) ignored
    let mut overrun = td.clone();
    overrun.gear = 4;
    overrun.power_w = -5000.0;
    cal.observe(&overrun);
    assert!(!cal.get_ratios(td.car_key()).unwrap().contains_key(&4));

    // 2. PowerCurveDetector: parabola peak + crossover + dump/load + high-rev NA
    let mut pc = PowerCurveDetector::new();
    let ck = td.car_key();
    for i in 0..85 {
        let r = 0.25 + (i as f32 / 84.0) * 0.72; // 0.25..0.97
        let torque = -2000.0 * (r - 0.55).powi(2) + 500.0;
        let mut ptd = make_td();
        ptd.gear = 3;
        ptd.accel_raw = 255;
        ptd.current_rpm = r * 8000.0;
        ptd.torque_nm = torque.max(10.0);
        pc.observe(&ptd);
    }
    assert!(pc.is_crossover_mature(ck));
    assert!(pc.confidence(ck) > 0.5);
    let pt = pc.peak_torque_rpm(ck).unwrap();
    let pp = pc.peak_power_rpm(ck).unwrap();
    assert!((pt - 0.55).abs() < 0.05);
    assert!(pp > pt);

    let mut ratios = HashMap::new();
    ratios.insert(3_u8, 60.0);
    ratios.insert(4_u8, 42.0);
    let mut high_td = make_td();
    high_td.gear = 3;
    high_td.current_rpm = 0.96 * 8000.0;
    assert_eq!(pc.crossover_upshift_ok(&high_td, &ratios, 0.30, 0.02), Some(true));
    // Early in rev range should hold
    high_td.current_rpm = 0.55 * 8000.0;
    assert_eq!(pc.crossover_upshift_ok(&high_td, &ratios, 0.30, 0.02), Some(false));

    // dump/load roundtrip
    let dumped = pc.dump(ck).unwrap();
    let mut pc2 = PowerCurveDetector::new();
    pc2.load(ck, dumped.as_object().unwrap());
    assert!((pc2.peak_power_rpm(ck).unwrap() - pp).abs() < 1e-6);

    // High-rev NA engine where power is still climbing at redline => pp == 0.99
    let mut pc_na = PowerCurveDetector::new();
    for i in 0..60 {
        let r = 0.35 + (i as f32 / 59.0) * 0.63;
        let torque = -400.0 * (r - 0.85).powi(2) + 400.0;
        let mut ntd = make_td();
        ntd.car_ordinal = 300;
        ntd.gear = 3;
        ntd.accel_raw = 255;
        ntd.current_rpm = r * 8000.0;
        ntd.torque_nm = torque;
        pc_na.observe(&ntd);
    }
    let mut na_probe = make_td();
    na_probe.car_ordinal = 300;
    assert!((pc_na.peak_power_rpm(na_probe.car_key()).unwrap() - 0.99).abs() < 1e-6);

    // 3. RevLimiterDetector: sawtooth + torque collapse vs steady torque
    let mut rl = RevLimiterDetector::new();
    for frame in 0..45 {
        let mut rtd = make_td();
        rtd.accel_raw = 255;
        rtd.current_rpm = if frame % 2 == 0 { 7400.0 } else { 7180.0 };
        rtd.torque_nm = if frame % 2 == 0 { 400.0 } else { 20.0 };
        rl.observe(&rtd, 0.0, 10.0 + frame as f64 * 0.016);
    }
    assert_eq!(rl.effective_redline(&make_td()), Some(7400.0));

    // Steady torque rejection on fresh car
    let mut rl_steady = RevLimiterDetector::new();
    for frame in 0..45 {
        let mut rtd = make_td();
        rtd.car_ordinal = 200;
        rtd.accel_raw = 255;
        rtd.current_rpm = if frame % 2 == 0 { 7400.0 } else { 7180.0 };
        rtd.torque_nm = 380.0; // stays > 0.45 * 380
        rl_steady.observe(&rtd, 0.0, 10.0 + frame as f64 * 0.016);
    }
    let mut probe200 = make_td();
    probe200.car_ordinal = 200;
    assert_eq!(rl_steady.effective_redline(&probe200), None);

    // 4. DriveStyleTracker: asymmetric rise/decay & hysteresis
    let mut ds = DriveStyleTracker::new();
    let mut agg = make_td();
    agg.accel_raw = 255;
    agg.current_rpm = 7200.0;
    ds.update(&agg, 1.2, 1.0);
    for step in 1..=30 {
        ds.update(&agg, 1.2, 1.0 + step as f64 * 0.05);
    }
    assert_eq!(ds.regime(), "SPORT");
    let calm = make_td();
    ds.update(&calm, 0.0, 3.0);
    // Slow decay doesn't immediately dump to CRUISE
    assert_ne!(ds.regime(), "CRUISE");
}
