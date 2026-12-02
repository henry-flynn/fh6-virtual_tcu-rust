use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Map, Value};
use tempfile::TempDir;

use virtual_tcu::clock::MockClock;
use virtual_tcu::config::ConfigStore;
use virtual_tcu::input::{
    key_name_to_vk, KeyInjector, KeyboardOutput, OutputInterface, VJoyBackend, VJoyOutput,
};
use virtual_tcu::integrations::DiscordRpc;
use virtual_tcu::telemetry::log_capture::LogCapture;
use virtual_tcu::telemetry::log_converter::convert_replay;
use virtual_tcu::telemetry::replay::format_paths;
use virtual_tcu::telemetry::snapshot_chart::{render_chart_html, write_chart_html};
use virtual_tcu::telemetry::{
    parse_udp_hub_targets, read_replay_records, DrivingLogger, FusionSnapshotLogger, Telemetry,
    TelemetryLogger, TelemetryReceiver, FH6_PACKET_SIZE, LOG_MAGIC,
};

fn build_fh6_packet(is_race_on: i32, gear: u8, rpm: f32, speed_ms: f32, car_ordinal: i32) -> Vec<u8> {
    let mut pkt = vec![0u8; FH6_PACKET_SIZE];
    pkt[0..4].copy_from_slice(&is_race_on.to_le_bytes());
    pkt[4..8].copy_from_slice(&12345_u32.to_le_bytes());
    pkt[8..12].copy_from_slice(&8000.0_f32.to_le_bytes());
    pkt[12..16].copy_from_slice(&800.0_f32.to_le_bytes());
    pkt[16..20].copy_from_slice(&rpm.to_le_bytes());
    pkt[212..216].copy_from_slice(&car_ordinal.to_le_bytes());
    pkt[216..220].copy_from_slice(&5_i32.to_le_bytes());
    pkt[220..224].copy_from_slice(&800_i32.to_le_bytes());
    pkt[256..260].copy_from_slice(&speed_ms.to_le_bytes());
    pkt[260..264].copy_from_slice(&200_000.0_f32.to_le_bytes());
    pkt[264..268].copy_from_slice(&400.0_f32.to_le_bytes());
    pkt[315] = 200;
    pkt[316] = 0;
    pkt[317] = 0;
    pkt[319] = gear;
    pkt
}

#[test]
fn test_log_capture_levels_ring_and_listeners() {
    let cap = LogCapture::new(200);
    let received = Arc::new(Mutex::new(Vec::<Value>::new()));
    let r_clone = Arc::clone(&received);
    let id = cap.add_listener(Arc::new(move |msg| {
        r_clone.lock().unwrap().push(msg);
    }));

    cap.emit("   "); // empty skipped
    cap.emit("[ERROR] fatal boom");
    cap.emit("[!] warning note");
    cap.emit("[DEBUG] detail");
    cap.emit("normal info");
    cap.remove_listener(id);
    cap.emit("after remove");

    let snap = cap.snapshot();
    assert_eq!(snap.len(), 5);
    assert_eq!(snap[0]["level"], json!("ERROR"));
    assert_eq!(snap[1]["level"], json!("WARN"));
    assert_eq!(snap[2]["level"], json!("DEBUG"));
    assert_eq!(snap[3]["level"], json!("INFO"));

    assert_eq!(received.lock().unwrap().len(), 4);

    // Bounded to 200
    for i in 0..210 {
        cap.emit(&format!("line {i}"));
    }
    assert_eq!(cap.snapshot().len(), 200);
}

#[test]
fn test_logger_and_replay_reader_modes_and_errors() {
    let tmp = TempDir::new().unwrap();
    let logger = TelemetryLogger::with_log_dir(tmp.path().to_path_buf());

    // 1. "all" mode .bin.gz roundtrip
    assert!(logger.start("all", "bin.gz"));
    assert!(logger.is_recording());
    let p1 = build_fh6_packet(1, 2, 5000.0, 20.0, 100);
    let p2 = build_fh6_packet(1, 3, 6200.0, 30.0, 100);
    logger.write_packet(&p1);
    logger.write_packet(&p2);
    let saved = logger.stop(false).unwrap();
    let recs = read_replay_records(std::path::Path::new(&saved)).unwrap();
    assert_eq!(recs.len(), 2);
    assert_eq!(recs[0].1, p1);
    assert_eq!(recs[1].1, p2);

    // 2. "events" mode pre-buffer (60) + mark_event + post-event (30) without duplicates
    assert!(logger.start("events", "bin"));
    for i in 0..70 {
        let pkt = build_fh6_packet(1, 2, 4000.0 + i as f32, 20.0, 100);
        logger.write_packet(&pkt);
    }
    logger.mark_event(); // flushes 60 pre-buffer packets
    for _ in 0..35 {
        logger.write_packet(&p2); // first 30 written, last 5 stay in pre_buffer
    }
    let saved_events = logger.stop(false).unwrap();
    let ev_recs = read_replay_records(std::path::Path::new(&saved_events)).unwrap();
    assert_eq!(ev_recs.len(), 90);

    // 3. Discard deletes capture file
    assert!(logger.start("all", "bin"));
    logger.write_packet(&p1);
    let status = logger.status();
    let fname = status["file"].as_str().unwrap().to_string();
    assert_eq!(logger.stop(true), None);
    assert!(!tmp.path().join(fname).exists());

    // 4. Error handling: invalid magic, truncated header, truncated body
    let bad_magic = tmp.path().join("bad_magic.bin");
    fs::write(&bad_magic, b"NOTMAGIC").unwrap();
    assert!(read_replay_records(&bad_magic)
        .unwrap_err()
        .contains("invalid replay magic"));

    let trunc_hdr = tmp.path().join("trunc_hdr.bin");
    let mut bytes = LOG_MAGIC.to_vec();
    bytes.extend_from_slice(&[1, 2, 3]); // 3-byte truncated header
    fs::write(&trunc_hdr, bytes).unwrap();
    assert!(read_replay_records(&trunc_hdr)
        .unwrap_err()
        .contains("truncated record header"));

    let trunc_body = tmp.path().join("trunc_body.bin");
    let mut b2 = LOG_MAGIC.to_vec();
    b2.extend_from_slice(&100_u32.to_le_bytes());
    b2.extend_from_slice(&50_u16.to_le_bytes());
    b2.extend_from_slice(&[0u8; 10]); // 10 < 50
    fs::write(&trunc_body, b2).unwrap();
    assert!(read_replay_records(&trunc_body)
        .unwrap_err()
        .contains("truncated packet"));
}

#[test]
fn test_replay_formatters_converter_and_snapshot_chart() {
    let tmp = TempDir::new().unwrap();
    let bin_path = tmp.path().join("tcu_replay_20261201_120000.bin.gz");
    {
        let f = fs::File::create(&bin_path).unwrap();
        let mut gz = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        gz.write_all(LOG_MAGIC).unwrap();

        let frames = [
            (0_u32, build_fh6_packet(0, 1, 1500.0, 5.0, 0)),
            (16, build_fh6_packet(1, 1, 5000.0, 15.0, 100)),
            (32, build_fh6_packet(1, 2, 6500.0, 28.0, 100)),
            (48, build_fh6_packet(0, 2, 2000.0, 10.0, 100)),
        ];
        for (ms, pkt) in frames {
            gz.write_all(&ms.to_le_bytes()).unwrap();
            gz.write_all(&(pkt.len() as u16).to_le_bytes()).unwrap();
            gz.write_all(&pkt).unwrap();
        }
        gz.finish().unwrap();
    }

    // format_paths: text, csv, json (with _source_file for multi-file), jsonl, summary, shift_only
    let mut text_buf = Vec::new();
    format_paths(&[bin_path.clone()], &mut text_buf, "text", true).unwrap();
    let text_str = String::from_utf8(text_buf).unwrap();
    assert!(text_str.contains("# file: tcu_replay_20261201_120000.bin.gz"));
    assert!(text_str.contains("<< 1->2"));

    let mut json_buf = Vec::new();
    format_paths(
        &[bin_path.clone(), bin_path.clone()],
        &mut json_buf,
        "json",
        false,
    )
    .unwrap();
    let parsed_json: Vec<Value> = serde_json::from_slice(&json_buf).unwrap();
    assert_eq!(parsed_json.len(), 8);
    assert_eq!(
        parsed_json[0]["_source_file"],
        json!("tcu_replay_20261201_120000.bin.gz")
    );

    let mut sum_buf = Vec::new();
    format_paths(&[bin_path.clone()], &mut sum_buf, "summary", false).unwrap();
    let sum_str = String::from_utf8(sum_buf).unwrap();
    assert!(sum_str.contains("4 parsed, 0 skipped"));
    assert!(sum_str.contains("gear changes: 1"));

    // convert_replay: csv split
    let csv_files = convert_replay(&bin_path, "csv").unwrap();
    assert_eq!(csv_files.len(), 2);
    assert!(csv_files.iter().any(|p| p.to_string_lossy().ends_with("_roaming.csv")));
    assert!(csv_files
        .iter()
        .any(|p| p.to_string_lossy().ends_with("_race1_car100.csv")));

    // convert_replay: csv_chart converts to .chart.html and deletes temp CSVs
    let chart_files = convert_replay(&bin_path, "csv_chart").unwrap();
    assert_eq!(chart_files.len(), 2);
    for c in &chart_files {
        let html = fs::read_to_string(c).unwrap();
        assert_eq!(html.matches("<svg ").count(), 3);
        assert!(html.contains(r##"stroke="#ef4444" stroke-width="1.5" stroke-dasharray="4 3""##));
    }

    // snapshot_chart direct escaping & step polyline test
    let mut row1 = HashMap::new();
    row1.insert("timestamp_ms".into(), "1000".into());
    row1.insert("rpm_pct".into(), "0.5".into());
    row1.insert("speed_kmh".into(), "80".into());
    row1.insert("throttle".into(), "0.8".into());
    row1.insert("brake".into(), "0.0".into());
    row1.insert("gear".into(), "2".into());
    row1.insert("max_slip_ratio".into(), "0.1".into());
    let mut row2 = row1.clone();
    row2.insert("timestamp_ms".into(), "1500".into());
    row2.insert("gear".into(), "3".into());
    let out_html = tmp.path().join("escaped.chart.html");
    assert!(write_chart_html(&[row1, row2], &out_html, Some("A <B> & \"C\"")).is_some());
    let content = fs::read_to_string(&out_html).unwrap();
    assert!(content.contains("A &lt;B&gt; &amp; &quot;C&quot;"));
    assert!(render_chart_html(&tmp.path().join("missing.csv"), None, false).is_none());
}

#[test]
fn test_driving_logger_and_fusion_logger() {
    let tmp = TempDir::new().unwrap();
    let dlog = DrivingLogger::with_log_dir(tmp.path().to_path_buf());
    assert!(dlog.start(100));

    let mut td = Telemetry {
        car_ordinal: 100,
        gear: 2,
        current_rpm: 6000.0,
        engine_max_rpm: 8000.0,
        speed_ms: 25.0,
        accel_raw: 255,
        ..Default::default()
    };
    dlog.log_event("UP", &td, None, None, "UPSHIFT", "RACE", "UPSHIFT", "", 0.2, 0.4);
    let csv_path = dlog.stop().unwrap();
    let bytes = fs::read(&csv_path).unwrap();
    assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    let text = String::from_utf8_lossy(&bytes[3..]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].split(',').count(), 35);
    assert_eq!(lines[1].split(',').count(), 35);

    // FusionSnapshotLogger
    let flog = FusionSnapshotLogger::with_log_dir(180, 60, Some(tmp.path().to_path_buf()));
    let notified = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let n_ref = Arc::clone(&notified);
    flog.set_on_snapshot_created(Some(Arc::new(move |reason, fname, _chart| {
        n_ref
            .lock()
            .unwrap()
            .push((reason.to_string(), fname.to_string()));
    })));
    let mut state = Map::new();
    state.insert("tcu_state".into(), json!("RACE"));
    for i in 0..5 {
        td.gear = 2 + (i % 2) as u8;
        flog.push(&td, &state);
    }
    flog.set_chart_on_save(true);
    let snap_name = flog.dump_snapshot("manual_dump").unwrap();
    assert!(snap_name.ends_with(".chart.html"));
    assert!(tmp.path().join(&snap_name).is_file());
    assert_eq!(notified.lock().unwrap().len(), 1);
}

#[test]
fn test_udp_hub_and_receiver_loopback() {
    // Parse rules
    let targets = parse_udp_hub_targets(Some("5556, :5557; 127.0.0.1:5556 127.0.0.1:5558"), 5555).unwrap();
    assert_eq!(targets.len(), 3);
    assert_eq!(targets[0].address.to_string(), "127.0.0.1:5556");
    assert_eq!(targets[1].address.to_string(), "127.0.0.1:5557");
    assert_eq!(targets[2].address.to_string(), "127.0.0.1:5558");

    assert!(parse_udp_hub_targets(Some("127.0.0.1:5555"), 5555).is_err());
    assert!(parse_udp_hub_targets(Some("127.0.0.1:99999"), 5555).is_err());

    // Live loopback receive + forward
    let tmp = TempDir::new().unwrap();
    let cfg = Arc::new(ConfigStore::from_path(tmp.path().join("cfg.json")));
    let fwd_sink = UdpSocket::bind("127.0.0.1:0").unwrap();
    fwd_sink.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let fwd_port = fwd_sink.local_addr().unwrap().port();

    cfg.set("udp_hub_enabled", json!(true));
    cfg.set("udp_hub_targets", json!(format!("127.0.0.1:{fwd_port}")));

    let logger = Arc::new(TelemetryLogger::with_log_dir(tmp.path().to_path_buf()));
    let got_count = Arc::new(AtomicUsize::new(0));
    let g_ref = Arc::clone(&got_count);
    let recv = TelemetryReceiver::new(
        logger,
        Arc::clone(&cfg),
        Some(Arc::new(move |_td, _raw| {
            g_ref.fetch_add(1, Ordering::AcqRel);
        })),
    );
    assert!(recv.start_on_port(0));
    let rx_port = recv.bound_port();
    assert_ne!(rx_port, 0);

    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    let pkt = build_fh6_packet(1, 3, 5500.0, 32.0, 777);
    sender.send_to(&pkt, ("127.0.0.1", rx_port)).unwrap();

    let mut fwd_buf = [0u8; 512];
    let (n, _) = fwd_sink.recv_from(&mut fwd_buf).unwrap();
    assert_eq!(&fwd_buf[..n], pkt.as_slice());

    thread::sleep(Duration::from_millis(30));
    assert!(recv.is_live());
    assert_eq!(recv.packets_total(), 1);
    assert_eq!(got_count.load(Ordering::Acquire), 1);
    assert_eq!(recv.latest().unwrap().car_ordinal, 777);
    recv.stop();
}

#[derive(Default)]
struct MockKeyInjector {
    events: Mutex<Vec<(String, String)>>,
}

impl MockKeyInjector {
    fn snapshot(&self) -> Vec<(String, String)> {
        self.events.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.events.lock().unwrap().clear();
    }
}

impl KeyInjector for MockKeyInjector {
    fn press(&self, key: &str) -> Result<(), String> {
        self.events
            .lock()
            .unwrap()
            .push(("down".into(), key.to_string()));
        Ok(())
    }

    fn release(&self, key: &str) -> Result<(), String> {
        self.events
            .lock()
            .unwrap()
            .push(("up".into(), key.to_string()));
        Ok(())
    }
}

#[derive(Default)]
struct MockVJoyDevice {
    calls: Mutex<Vec<String>>,
}

impl MockVJoyDevice {
    fn snapshot(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }
}

impl VJoyBackend for MockVJoyDevice {
    fn reset(&self) -> Result<(), String> {
        self.calls.lock().unwrap().push("reset".into());
        Ok(())
    }

    fn reset_buttons(&self) -> Result<(), String> {
        self.calls.lock().unwrap().push("reset_buttons".into());
        Ok(())
    }

    fn set_button(&self, button_id: u32, pressed: bool) -> Result<(), String> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("btn({button_id},{pressed})"));
        Ok(())
    }

    fn update(&self) -> Result<(), String> {
        self.calls.lock().unwrap().push("update".into());
        Ok(())
    }

    fn relinquish(&self) {
        self.calls.lock().unwrap().push("relinquish".into());
    }
}

#[test]
fn test_keyboard_and_vjoy_outputs_and_vk_mapping() {
    assert_eq!(key_name_to_vk("e"), Some((0x45, false)));
    assert_eq!(key_name_to_vk("f9"), Some((0x78, false)));
    assert_eq!(key_name_to_vk("shift"), Some((0xA0, false)));
    assert_eq!(key_name_to_vk("up"), Some((0x26, true)));
    assert_eq!(key_name_to_vk("nonexistent_key"), None);

    let tmp = TempDir::new().unwrap();
    let cfg = Arc::new(ConfigStore::from_path(tmp.path().join("cfg.json")));
    cfg.set("clutch_pre_ms", json!(5));
    cfg.set("clutch_overlap_ms", json!(5));
    cfg.set("clutch_release_ms", json!(5));
    cfg.set("blip_ms", json!(20));

    let mock_inj = Arc::new(MockKeyInjector::default());
    let clock = Arc::new(MockClock::new(100.0));
    let kb = KeyboardOutput::with_injector(Arc::clone(&cfg), mock_inj.clone(), clock.clone());

    // Normal shift
    kb.shift_to(2, 3);
    thread::sleep(Duration::from_millis(120));
    assert_eq!(
        mock_inj.snapshot(),
        vec![("down".into(), "e".into()), ("up".into(), "e".into())]
    );
    assert!(kb.is_self_press("e"));
    mock_inj.clear();

    // Clutch-assisted downshift with rev-blip
    cfg.set("feat_clutch_assist", json!(true));
    cfg.set("feat_rev_blip", json!(true));
    kb.shift_to(4, 3);
    thread::sleep(Duration::from_millis(120));
    assert_eq!(
        mock_inj.snapshot(),
        vec![
            ("down".into(), "shift".into()),
            ("down".into(), "q".into()),
            ("down".into(), "w".into()),
            ("up".into(), "w".into()),
            ("up".into(), "q".into()),
            ("up".into(), "shift".into()),
        ]
    );
    mock_inj.clear();

    // shift_no_clutch retains blip on downshift without clutch
    kb.shift_no_clutch(3, 2);
    thread::sleep(Duration::from_millis(120));
    assert_eq!(
        mock_inj.snapshot(),
        vec![
            ("down".into(), "q".into()),
            ("down".into(), "w".into()),
            ("up".into(), "w".into()),
            ("up".into(), "q".into()),
        ]
    );
    mock_inj.clear();

    // F7 relearn blip hold & release
    kb.begin_relearn_blip("w", "shift");
    kb.end_relearn_blip();
    assert_eq!(
        mock_inj.snapshot(),
        vec![
            ("down".into(), "shift".into()),
            ("down".into(), "w".into()),
            ("up".into(), "w".into()),
            ("up".into(), "shift".into()),
        ]
    );
    kb.shutdown();

    // VJoyOutput tests
    let mock_vj = Arc::new(MockVJoyDevice::default());
    let mock_vj_inj = Arc::new(MockKeyInjector::default());
    let vj = VJoyOutput::with_backends(Arc::clone(&cfg), mock_vj.clone(), mock_vj_inj.clone());
    assert_eq!(vj.effective_mode_name(), "vjoy");
    assert!(!vj.is_self_press("B13"));
    mock_vj.clear();

    // Direct shift to reverse (gear 0 -> B11)
    vj.shift_to(1, 0);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(
        mock_vj.snapshot(),
        vec!["reset_buttons", "btn(11,true)"]
    );
    mock_vj.clear();

    // Sequential SMG with clutch
    cfg.set("vjoy_direct_shift", json!(false));
    cfg.set("vjoy_use_clutch", json!(true));
    vj.shift_to(2, 3);
    thread::sleep(Duration::from_millis(120));
    assert_eq!(
        mock_vj.snapshot(),
        vec![
            "btn(12,true)",
            "btn(13,true)",
            "btn(12,false)",
            "btn(13,false)",
        ]
    );
    mock_vj.clear();

    // Hybrid F7 relearn blip in vJoy mode
    vj.begin_relearn_blip("w", "shift");
    vj.end_relearn_blip();
    assert_eq!(
        mock_vj.snapshot(),
        vec!["btn(12,true)", "btn(12,false)"]
    );
    assert_eq!(
        mock_vj_inj.snapshot(),
        vec![("down".into(), "w".into()), ("up".into(), "w".into())]
    );
    vj.shutdown();

    // DiscordRpc no-op when DISCORD_CLIENT_ID is empty
    let rpc = DiscordRpc::new();
    rpc.update("RACE", 5, 120.0);
    rpc.close();
}
