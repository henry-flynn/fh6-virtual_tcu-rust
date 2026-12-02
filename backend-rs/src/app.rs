use std::fs::OpenOptions;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;
use tokio::sync::watch;

use crate::bootstrap;
use crate::config::constants::Cfg;
use crate::config::web_bind::{format_startup_urls, web_urls};
use crate::config::ConfigStore;
use crate::input::{GlobalKeyboardHook, KeyboardOutput, OutputInterface, VJoyOutput};
use crate::logic::TCULogic;
use crate::paths;
use crate::storage::ProfileStore;
use crate::telemetry::{TelemetryLogger, TelemetryReceiver};
use crate::web::WebServer;
use crate::VERSION;

pub const BACKEND_READY_MARKER: &str = "[backend-ready]";

pub fn is_shutdown_command(raw: &[u8]) -> bool {
    let text = String::from_utf8_lossy(raw);
    text.trim_start_matches('\u{feff}')
        .trim()
        .eq_ignore_ascii_case("shutdown")
}

pub fn clutch_assist_enabled(config: &ConfigStore) -> bool {
    config.get_bool("feat_clutch_assist", false) || config.get_bool("vjoy_use_clutch", false)
}

pub fn toggle_clutch_assist(config: &ConfigStore) -> bool {
    let enabled = !clutch_assist_enabled(config);
    config.set("feat_clutch_assist", json!(enabled));
    config.set("vjoy_use_clutch", json!(enabled));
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

fn open_browser(url: &str) {
    let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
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
    let output_mode = config.get_str("output_mode", "keyboard");

    let kb: Arc<dyn OutputInterface> = if output_mode == "vjoy" {
        match VJoyOutput::new(Arc::clone(&config)) {
            Ok(vj) => Arc::new(vj),
            Err(e) => {
                tcu_log!("{}", "-".repeat(66));
                tcu_log!("  [!!] VJOY MODE UNAVAILABLE");
                tcu_log!("  {e}");
                tcu_log!("  The vJoy driver is not installed.");
                tcu_log!("  After installing and rebooting, vJoy mode will activate");
                tcu_log!("  automatically (output_mode is already set to 'vjoy').");
                tcu_log!("{}", "-".repeat(66));
                Arc::new(KeyboardOutput::new(Arc::clone(&config)))
            }
        }
    } else {
        Arc::new(KeyboardOutput::new(Arc::clone(&config)))
    };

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

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            receiver.stop();
            tcu.shutdown();
            kb.shutdown();
            logger.stop(false);
            hook.shutdown();
            bootstrap::report_fatal(&format!("Failed to start async runtime: {e}"), !backend_only);
        }
    };

    let restart_requested = Arc::new(AtomicBool::new(false));
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

    rt.block_on(async {
        let restart_flag = Arc::clone(&restart_requested);
        let restart_tx = shutdown_tx.clone();
        let ui_mode = if backend_only { "view_only" } else { "full" };
        let server = WebServer::new(
            Arc::clone(&receiver),
            Arc::clone(&tcu),
            Arc::clone(&config),
            Arc::clone(&logger),
            ui_mode,
            Some(Arc::new(move || {
                restart_flag.store(true, Ordering::Release);
                let _ = restart_tx.send(true);
            })),
        );

        if let Err(e) = server.start().await {
            tcu_log!("[ERROR] {e}");
            return;
        }

        let urls = format_startup_urls(&config);
        if urls.len() > 1 {
            tcu_log!("  [OK] Web UI at {}, {}", urls[0], urls[1]);
        } else {
            tcu_log!("  [OK] Web UI at {}", urls[0]);
        }

        let local_url = web_urls(&config)
            .get("local")
            .and_then(|v| v.as_str())
            .unwrap_or("http://127.0.0.1:8765")
            .to_string();

        tokio::time::sleep(Duration::from_millis(500)).await;

        if backend_only {
            let stdin_tx = shutdown_tx.clone();
            let _ = thread::Builder::new()
                .name("Parent_Watcher".to_string())
                .spawn(move || {
                    let stdin = io::stdin();
                    let mut reader = stdin.lock();
                    let mut buf = Vec::new();
                    loop {
                        buf.clear();
                        match reader.read_until(b'\n', &mut buf) {
                            Ok(0) => {
                                let _ = stdin_tx.send(true);
                                break;
                            }
                            Ok(_) => {
                                if is_shutdown_command(&buf) {
                                    let _ = stdin_tx.send(true);
                                    break;
                                }
                            }
                            Err(_) => {
                                let _ = stdin_tx.send(true);
                                break;
                            }
                        }
                    }
                });
            println!("{BACKEND_READY_MARKER}");
            let _ = io::stdout().flush();
        } else {
            let marker = paths::last_run_marker();
            let mut should_open = true;
            if let Ok(meta) = marker.metadata() {
                if let Ok(modified) = meta.modified() {
                    if let Ok(elapsed) = SystemTime::now().duration_since(modified) {
                        if elapsed.as_secs_f64() < 30.0 {
                            should_open = false;
                        }
                    }
                }
            }
            if should_open {
                open_browser(&local_url);
            }
            if let Ok(f) = OpenOptions::new().create(true).write(true).open(&marker) {
                let _ = f.set_modified(SystemTime::now());
            } else {
                let _ = UNIX_EPOCH;
            }
        }

        tokio::select! {
            _ = shutdown_rx.wait_for(|&stopped| stopped) => {}
            _ = tokio::signal::ctrl_c() => {
                println!("\n  Shutting down...");
            }
        }

        server.stop().await;
    });

    receiver.stop();
    tcu.shutdown();
    kb.shutdown();
    logger.stop(false);
    hook.shutdown();
    rt.shutdown_timeout(Duration::from_millis(500));

    if restart_requested.load(Ordering::Acquire) {
        if let Err(e) = bootstrap::spawn_self_restart() {
            tcu_log!("[ERROR] Restart spawn failed: {e}");
            return 1;
        }
    }
    0
}
