use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;

use crate::bootstrap;
use crate::config::constants::Cfg;
use crate::config::ConfigStore;
use crate::input::{GlobalKeyboardHook, KeyboardOutput, OutputInterface};
use crate::logic::TCULogic;
use crate::storage::ProfileStore;
use crate::telemetry::{TelemetryLogger, TelemetryReceiver};
use crate::web::WebServerRunner;
use crate::VERSION;

pub const BACKEND_READY_MARKER: &str = "[backend-ready]";

pub fn is_shutdown_command(raw: &[u8]) -> bool {
    let text = String::from_utf8_lossy(raw);
    text.trim_start_matches('\u{feff}')
        .trim()
        .eq_ignore_ascii_case("shutdown")
}

pub fn clutch_assist_enabled(config: &ConfigStore) -> bool {
    config.get_bool("feat_clutch_assist", false)
}

pub fn toggle_clutch_assist(config: &ConfigStore) -> bool {
    let enabled = !clutch_assist_enabled(config);
    config.set("feat_clutch_assist", json!(enabled));
    enabled
}

pub fn setup_hotkeys(
    hook: &GlobalKeyboardHook,
    tcu: Arc<TCULogic>,
    config: Arc<ConfigStore>,
) {
    let tcu_cycle = Arc::clone(&tcu);
    let tcu_snap = Arc::clone(&tcu);
    let tcu_relearn = Arc::clone(&tcu);
    let cfg_clutch = Arc::clone(&config);

    let bindings: Vec<(String, String, Arc<dyn Fn() + Send + Sync>)> = vec![
        (
            config.get_str("hotkey_cycle_mode", "f9"),
            "cycle_mode".to_string(),
            Arc::new(move || tcu_cycle.cycle_mode()),
        ),
        (
            config.get_str("hotkey_snapshot", "f8"),
            "snapshot_dump".to_string(),
            Arc::new(move || tcu_snap.trigger_fusion_snapshot("manual_dump")),
        ),
        (
            config.get_str("hotkey_crossover_relearn", "f7"),
            "crossover_relearn".to_string(),
            Arc::new(move || {
                tcu_relearn.reset_crossover_learning();
            }),
        ),
        (
            config.get_str("hotkey_toggle_clutch", "f10"),
            "toggle_clutch".to_string(),
            Arc::new(move || {
                let state = if toggle_clutch_assist(&cfg_clutch) {
                    "ON"
                } else {
                    "OFF"
                };
                tcu_log!("  [Clutch] {state}");
            }),
        ),
    ];

    hook.register_hotkeys(bindings);
}

fn banner() {
    tcu_log!("{}", "=".repeat(66));
    tcu_log!("  VIRTUAL TCU v{VERSION}  -  FH6");
    tcu_log!("{}", "=".repeat(66));
}

pub fn run_app(backend_only: bool, data_dir: Option<PathBuf>) -> i32 {
    bootstrap::configure_stdio_utf8();
    if let Some(dir) = data_dir {
        std::env::set_var("TCU_DATA_DIR", dir);
    }

    if !cfg!(windows) {
        eprintln!("[ERROR] Windows only.");
        return 1;
    }

    banner();

    let config = Arc::new(ConfigStore::new(None));
    let profiles = ProfileStore::new(None);
    let logger = Arc::new(TelemetryLogger::new());
    let kb: Arc<dyn OutputInterface> = Arc::new(KeyboardOutput::new(Arc::clone(&config)));

    let hook = Arc::new(GlobalKeyboardHook::new());
    let tcu = Arc::new(TCULogic::new(
        Arc::clone(&kb),
        profiles,
        Arc::clone(&config),
        Arc::clone(&logger),
        Some(Arc::clone(&hook)),
    ));
    setup_hotkeys(&hook, Arc::clone(&tcu), Arc::clone(&config));

    let tcu_for_pkt = Arc::clone(&tcu);
    let receiver = Arc::new(TelemetryReceiver::new(
        Arc::clone(&logger),
        Arc::clone(&config),
        Some(Arc::new(move |td, raw| {
            tcu_for_pkt.process(td, Some(raw));
        })),
    ));

    if !receiver.start() {
        let port = config.get_i64("udp_port", Cfg::UDP_PORT as i64);
        let err = receiver.error_msg();
        bootstrap::report_fatal(
            &format!("UDP port {port} bind failed. {err}"),
            !backend_only,
        );
    }

    let web_runner = if config.get_bool("web_enabled", false) {
        match WebServerRunner::start(
            Arc::clone(&receiver),
            Arc::clone(&tcu),
            Arc::clone(&config),
            Arc::clone(&logger),
        ) {
            Ok(runner) => Some(runner),
            Err(err) => {
                tcu_log!("[ERROR] {err}");
                None
            }
        }
    } else {
        None
    };

    if backend_only {
        println!("{BACKEND_READY_MARKER}");
        let _ = io::stdout().flush();
    }

    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if is_shutdown_command(&buf) {
                    break;
                }
            }
        }
    }

    if let Some(runner) = web_runner {
        runner.stop();
    }
    receiver.stop();
    tcu.shutdown();
    kb.shutdown();
    logger.stop(false);
    hook.shutdown();
    0
}
