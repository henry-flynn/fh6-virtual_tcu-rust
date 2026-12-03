use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use virtual_tcu::app::toggle_clutch_assist;
use virtual_tcu::config::constants::Cfg;
use virtual_tcu::config::web_bind::format_startup_urls;
use virtual_tcu::config::ConfigStore;
use virtual_tcu::core::Mode;
use virtual_tcu::input::{GlobalKeyboardHook, KeyboardOutput, OutputInterface};
use virtual_tcu::logic::TCULogic;
use virtual_tcu::paths;
use virtual_tcu::storage::ProfileStore;
use virtual_tcu::tcu_log;
use virtual_tcu::telemetry::log_converter::convert_replay_async;
use virtual_tcu::telemetry::{
    log_capture, parse_udp_hub_targets, Telemetry, TelemetryLogger, TelemetryReceiver,
};
use virtual_tcu::web::WebServerRunner;
use virtual_tcu::VERSION;

const MAX_TELEMETRY_LINES: usize = 200;
const HOTKEY_DEBOUNCE: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    CycleMode = 0,
    Snapshot = 1,
    Relearn = 2,
    ToggleClutch = 3,
}

#[derive(Debug, Clone)]
pub struct ActiveHotkeys {
    pub cycle_mode: String,
    pub snapshot: String,
    pub relearn: String,
    pub toggle_clutch: String,
}

pub struct HotkeyDebouncer {
    last_fired: Mutex<[Option<Instant>; 4]>,
}

impl HotkeyDebouncer {
    pub fn new() -> Self {
        Self {
            last_fired: Mutex::new([None; 4]),
        }
    }

    pub fn try_acquire(&self, action: HotkeyAction, now: Instant) -> bool {
        let mut slots = self.last_fired.lock().expect("hotkey_debouncer poisoned");
        let slot = &mut slots[action as usize];
        if slot.is_some_and(|prev| now.saturating_duration_since(prev) < HOTKEY_DEBOUNCE) {
            return false;
        }
        *slot = Some(now);
        true
    }
}

fn dispatch_hotkey_action(tcu: &TCULogic, config: &ConfigStore, action: HotkeyAction) {
    match action {
        HotkeyAction::CycleMode => tcu.cycle_mode(),
        HotkeyAction::Snapshot => {
            tcu.trigger_fusion_snapshot("manual_dump");
        }
        HotkeyAction::Relearn => {
            tcu.reset_crossover_learning();
        }
        HotkeyAction::ToggleClutch => {
            let state = if toggle_clutch_assist(config) {
                "ON"
            } else {
                "OFF"
            };
            tcu_log!("  [Clutch] {state}");
        }
    }
}

struct RuntimeBackend {
    kb: Arc<dyn OutputInterface>,
    hook: Arc<GlobalKeyboardHook>,
    tcu: Arc<TCULogic>,
    receiver: Arc<TelemetryReceiver>,
    udp_error: Option<String>,
    active_hotkeys: ActiveHotkeys,
}

impl RuntimeBackend {
    fn start(
        config: Arc<ConfigStore>,
        logger: Arc<TelemetryLogger>,
        debouncer: Arc<HotkeyDebouncer>,
        telem_stream: Arc<AtomicBool>,
        telem_lines: Arc<Mutex<VecDeque<String>>>,
        last_telem_push: Arc<Mutex<Instant>>,
    ) -> Self {
        let kb: Arc<dyn OutputInterface> = Arc::new(KeyboardOutput::new(Arc::clone(&config)));

        let hook = Arc::new(GlobalKeyboardHook::new());
        let profiles = ProfileStore::new(None);
        let tcu = Arc::new(TCULogic::new(
            Arc::clone(&kb),
            profiles,
            Arc::clone(&config),
            Arc::clone(&logger),
            Some(Arc::clone(&hook)),
        ));
        let active_hotkeys = ActiveHotkeys {
            cycle_mode: config.get_str("hotkey_cycle_mode", "f9"),
            snapshot: config.get_str("hotkey_snapshot", "f8"),
            relearn: config.get_str("hotkey_crossover_relearn", "f7"),
            toggle_clutch: config.get_str("hotkey_toggle_clutch", "f10"),
        };

        let make_cb = |action: HotkeyAction| {
            let tcu_ref = Arc::clone(&tcu);
            let cfg_ref = Arc::clone(&config);
            let deb_ref = Arc::clone(&debouncer);
            Arc::new(move || {
                if deb_ref.try_acquire(action, Instant::now()) {
                    dispatch_hotkey_action(&tcu_ref, &cfg_ref, action);
                }
            }) as Arc<dyn Fn() + Send + Sync>
        };
        hook.register_hotkeys(vec![
            (
                active_hotkeys.cycle_mode.clone(),
                "cycle_mode".to_string(),
                make_cb(HotkeyAction::CycleMode),
            ),
            (
                active_hotkeys.snapshot.clone(),
                "snapshot_dump".to_string(),
                make_cb(HotkeyAction::Snapshot),
            ),
            (
                active_hotkeys.relearn.clone(),
                "crossover_relearn".to_string(),
                make_cb(HotkeyAction::Relearn),
            ),
            (
                active_hotkeys.toggle_clutch.clone(),
                "toggle_clutch".to_string(),
                make_cb(HotkeyAction::ToggleClutch),
            ),
        ]);

        let tcu_for_pkt = Arc::clone(&tcu);
        let stream_flag = Arc::clone(&telem_stream);
        let lines_ref = Arc::clone(&telem_lines);
        let last_push_ref = Arc::clone(&last_telem_push);

        let receiver = Arc::new(TelemetryReceiver::new(
            Arc::clone(&logger),
            Arc::clone(&config),
            Some(Arc::new(move |td, raw| {
                tcu_for_pkt.process(td.clone(), Some(raw));
                if stream_flag.load(Ordering::Acquire) {
                    let should_push = {
                        let mut last = last_push_ref.lock().expect("last_telem_push poisoned");
                        if last.elapsed() >= Duration::from_millis(100) {
                            *last = Instant::now();
                            true
                        } else {
                            false
                        }
                    };
                    if should_push {
                        let line = format_live_telemetry_line(&td);
                        let mut q = lines_ref.lock().expect("telem_lines poisoned");
                        if q.len() >= MAX_TELEMETRY_LINES {
                            q.pop_front();
                        }
                        q.push_back(line);
                    }
                }
            })),
        ));

        let udp_error = if receiver.start() {
            None
        } else {
            let port = config.get_i64("udp_port", Cfg::UDP_PORT as i64);
            let err = receiver.error_msg();
            tcu_log!("[ERROR] UDP 端口 {port} 绑定失败：{err}");
            Some(format!("UDP 端口 {port} 绑定失败：{err}"))
        };

        Self {
            kb,
            hook,
            tcu,
            receiver,
            udp_error,
            active_hotkeys,
        }
    }

    fn stop(&self) {
        self.receiver.stop();
        self.tcu.shutdown();
        self.kb.shutdown();
        self.hook.shutdown();
    }
}

fn format_live_telemetry_line(td: &Telemetry) -> String {
    let gear = match td.gear {
        0 => "R".to_string(),
        g => g.to_string(),
    };
    format!(
        "G{:<2} | {:>5.1} km/h | {:>5.0} rpm ({:>3.0}%) | Thr {:>3.0}% | Brk {:>3.0}% | {:>6.1} Nm | Yaw {:>5.2}",
        gear,
        td.speed_kmh(),
        td.current_rpm,
        td.rpm_pct() * 100.0,
        td.throttle() * 100.0,
        td.brake() * 100.0,
        td.torque_nm,
        td.ang_vel_z
    )
}

pub struct TcuRuntime {
    config: Arc<ConfigStore>,
    logger: Arc<TelemetryLogger>,
    hotkey_debouncer: Arc<HotkeyDebouncer>,
    backend: RwLock<RuntimeBackend>,
    web_runner: Mutex<Option<WebServerRunner>>,
    web_error: Mutex<Option<String>>,
    telemetry_stream: Arc<AtomicBool>,
    telemetry_lines: Arc<Mutex<VecDeque<String>>>,
    last_telemetry_push: Arc<Mutex<Instant>>,
    conversion_notice: Arc<Mutex<Option<(bool, String)>>>,
    shut_down: AtomicBool,
}

impl TcuRuntime {
    pub fn new() -> Self {
        tcu_log!("{}", "=".repeat(66));
        tcu_log!("  VIRTUAL TCU v{VERSION}  -  FH6 Native Desktop");
        tcu_log!("{}", "=".repeat(66));

        let config = Arc::new(ConfigStore::new(None));
        let logger = Arc::new(TelemetryLogger::new());
        let hotkey_debouncer = Arc::new(HotkeyDebouncer::new());
        let telemetry_stream = Arc::new(AtomicBool::new(false));
        let telemetry_lines = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_TELEMETRY_LINES)));
        let last_telemetry_push = Arc::new(Mutex::new(
            Instant::now() - Duration::from_secs(1),
        ));

        let backend = RuntimeBackend::start(
            Arc::clone(&config),
            Arc::clone(&logger),
            Arc::clone(&hotkey_debouncer),
            Arc::clone(&telemetry_stream),
            Arc::clone(&telemetry_lines),
            Arc::clone(&last_telemetry_push),
        );

        let rt = Self {
            config,
            logger,
            hotkey_debouncer,
            backend: RwLock::new(backend),
            web_runner: Mutex::new(None),
            web_error: Mutex::new(None),
            telemetry_stream,
            telemetry_lines,
            last_telemetry_push,
            conversion_notice: Arc::new(Mutex::new(None)),
            shut_down: AtomicBool::new(false),
        };
        if rt.config.get_bool("web_enabled", false) {
            rt.sync_web_server_with_config();
        }
        rt
    }

    pub fn config(&self) -> &Arc<ConfigStore> {
        &self.config
    }

    pub fn logger(&self) -> &Arc<TelemetryLogger> {
        &self.logger
    }

    pub fn restart(&self) {
        tcu_log!("[System] 正在重启 TCU 后端核心...");
        if let Some(runner) = self
            .web_runner
            .lock()
            .expect("web_runner lock poisoned")
            .take()
        {
            runner.stop();
        }
        {
            let mut guard = self.backend.write().expect("backend lock poisoned");
            guard.stop();
            *guard = RuntimeBackend::start(
                Arc::clone(&self.config),
                Arc::clone(&self.logger),
                Arc::clone(&self.hotkey_debouncer),
                Arc::clone(&self.telemetry_stream),
                Arc::clone(&self.telemetry_lines),
                Arc::clone(&self.last_telemetry_push),
            );
        }
        if self.config.get_bool("web_enabled", false) {
            let _ = self.set_web_enabled(true);
        }
        tcu_log!("[System] TCU 后端重启完成。");
    }

    pub fn shutdown(&self) {
        if self.shut_down.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(runner) = self
            .web_runner
            .lock()
            .expect("web_runner lock poisoned")
            .take()
        {
            runner.stop();
        }
        let guard = self.backend.read().expect("backend lock poisoned");
        guard.stop();
        self.logger.stop(false);
    }

    pub fn snapshot(&self) -> Map<String, Value> {
        let guard = self.backend.read().expect("backend lock poisoned");
        let td = guard.receiver.latest();
        let mut map = guard.tcu.snapshot(td.as_ref());
        map.insert("mode".into(), json!(guard.tcu.mode().as_str()));
        map.insert("live".into(), json!(guard.receiver.is_live()));
        map.insert("packets_total".into(), json!(guard.receiver.packets_total()));
        map.insert("shift_count".into(), json!(guard.tcu.shift_count()));
        map.insert(
            "effective_output_mode".into(),
            json!(guard.tcu.effective_output_mode()),
        );
        map
    }

    pub fn is_live(&self) -> bool {
        self.backend
            .read()
            .expect("backend lock poisoned")
            .receiver
            .is_live()
    }

    pub fn udp_error(&self) -> Option<String> {
        self.backend
            .read()
            .expect("backend lock poisoned")
            .udp_error
            .clone()
    }

    pub fn mode(&self) -> Mode {
        self.backend
            .read()
            .expect("backend lock poisoned")
            .tcu
            .mode()
    }

    pub fn set_mode(&self, mode: &str) {
        self.backend
            .read()
            .expect("backend lock poisoned")
            .tcu
            .set_mode(mode);
    }

    pub fn refresh_shift_keys(&self) {
        self.backend
            .read()
            .expect("backend lock poisoned")
            .tcu
            .refresh_shift_keys();
    }

    pub fn set_telemetry_stream(&self, enabled: bool) {
        self.telemetry_stream.store(enabled, Ordering::Release);
    }

    pub fn telemetry_stream_enabled(&self) -> bool {
        self.telemetry_stream.load(Ordering::Acquire)
    }

    pub fn telemetry_lines(&self) -> Vec<String> {
        self.telemetry_lines
            .lock()
            .expect("telem_lines poisoned")
            .iter()
            .cloned()
            .collect()
    }

    pub fn system_logs(&self) -> Vec<(String, String)> {
        log_capture()
            .snapshot()
            .into_iter()
            .filter_map(|v| {
                let level = v
                    .get("level")
                    .and_then(|x| x.as_str())
                    .unwrap_or("INFO")
                    .to_string();
                let msg = v
                    .get("msg")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if msg.is_empty() {
                    None
                } else {
                    Some((level, msg))
                }
            })
            .collect()
    }

    pub fn apply_udp_settings(
        &self,
        udp_port_str: &str,
        hub_enabled: bool,
        hub_targets: &str,
    ) -> Result<(), String> {
        let port: i64 = udp_port_str
            .trim()
            .parse::<i64>()
            .map_err(|_| "UDP 端口无效（需为 1–65535 整数）".to_string())?;
        if !(1..=65535).contains(&port) {
            return Err("UDP 端口无效（范围 1–65535）".to_string());
        }

        let trimmed_targets = hub_targets.trim();
        if hub_enabled && !trimmed_targets.is_empty() {
            parse_udp_hub_targets(Some(trimmed_targets), port as u16)
                .map_err(|e| format!("UDP 转发目标无效：{e}"))?;
        }

        let udp_val = Value::from(port);
        self.config
            .set_udp_port(&udp_val)
            .map_err(|e| format!("保存 UDP 端口失败：{e}"))?;
        self.config.set("udp_hub_enabled", json!(hub_enabled));
        self.config.set("udp_hub_targets", json!(trimmed_targets));

        self.restart();
        if let Some(err) = self.udp_error() {
            return Err(err);
        }
        Ok(())
    }

    pub fn export_config_json(&self) -> String {
        let snap = self.config.data_snapshot();
        serde_json::to_string_pretty(&Value::Object(snap)).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn import_config_json(&self, raw: &str) -> Result<(), String> {
        let parsed: Value =
            serde_json::from_str(raw.trim()).map_err(|e| format!("JSON 格式无效：{e}"))?;
        let obj = parsed
            .as_object()
            .ok_or_else(|| "配置必须是 JSON 对象".to_string())?;
        for (k, v) in obj {
            if matches!(k.as_str(), "udp_port" | "web_host" | "web_port") {
                continue;
            }
            self.config.set(k, v.clone());
        }
        let mode_str = self.config.get_str("current_mode", "COMFORT");
        self.set_mode(&mode_str);
        self.refresh_shift_keys();
        self.sync_web_server_with_config();
        Ok(())
    }

    pub fn web_running(&self) -> bool {
        self.web_runner
            .lock()
            .expect("web_runner lock poisoned")
            .is_some()
    }

    pub fn web_bound_addr(&self) -> Option<(String, u16)> {
        self.web_runner
            .lock()
            .expect("web_runner lock poisoned")
            .as_ref()
            .map(|r| {
                let (h, p) = r.bound_addr();
                (h.to_string(), p)
            })
    }

    pub fn web_error(&self) -> Option<String> {
        self.web_error
            .lock()
            .expect("web_error lock poisoned")
            .clone()
    }

    pub fn set_web_enabled(&self, enabled: bool) -> Result<(), String> {
        self.config.set("web_enabled", json!(enabled));
        if enabled {
            if self.web_running() {
                *self.web_error.lock().expect("web_error lock poisoned") = None;
                return Ok(());
            }
            let (recv, tcu) = {
                let guard = self.backend.read().expect("backend lock poisoned");
                (Arc::clone(&guard.receiver), Arc::clone(&guard.tcu))
            };
            match WebServerRunner::start(
                recv,
                tcu,
                Arc::clone(&self.config),
                Arc::clone(&self.logger),
            ) {
                Ok(runner) => {
                    let urls = format_startup_urls(&self.config);
                    tcu_log!("[Web] WEB 遥测服务已开启：{}", urls.join(" , "));
                    *self.web_runner.lock().expect("web_runner lock poisoned") = Some(runner);
                    *self.web_error.lock().expect("web_error lock poisoned") = None;
                    Ok(())
                }
                Err(err) => {
                    self.config.set("web_enabled", json!(false));
                    *self.web_error.lock().expect("web_error lock poisoned") = Some(err.clone());
                    tcu_log!("[ERROR] {err}");
                    Err(err)
                }
            }
        } else {
            let existing = self
                .web_runner
                .lock()
                .expect("web_runner lock poisoned")
                .take();
            if let Some(runner) = existing {
                runner.stop();
                tcu_log!("[Web] WEB 遥测服务已关闭");
            }
            *self.web_error.lock().expect("web_error lock poisoned") = None;
            Ok(())
        }
    }

    pub fn apply_web_settings(&self, port_str: &str) -> Result<(), String> {
        let port: i64 = port_str
            .trim()
            .parse::<i64>()
            .map_err(|_| "WEB 端口无效（需为 1024–65535 整数）".to_string())?;
        if !(1024..=65535).contains(&port) {
            return Err("WEB 端口无效（范围 1024–65535）".to_string());
        }

        self.config
            .set_web_bind(Cfg::WEB_HOST, &Value::from(port))
            .map_err(|e| format!("保存 WEB 设置失败：{e}"))?;

        let mut guard = self.web_runner.lock().expect("web_runner lock poisoned");
        if let Some(ref mut runner) = *guard {
            match runner.rebind() {
                Ok((bound_host, bound_port)) => {
                    *self.web_error.lock().expect("web_error lock poisoned") = None;
                    tcu_log!("[Web] WEB 遥测地址已更新为 http://{bound_host}:{bound_port}");
                }
                Err(err) => {
                    *self.web_error.lock().expect("web_error lock poisoned") = Some(err.clone());
                    tcu_log!("[ERROR] {err}");
                    return Err(err);
                }
            }
        } else {
            *self.web_error.lock().expect("web_error lock poisoned") = None;
        }
        Ok(())
    }

    pub fn sync_web_server_with_config(&self) {
        let want = self.config.get_bool("web_enabled", false);
        if want && self.web_running() {
            let mut guard = self.web_runner.lock().expect("web_runner lock poisoned");
            if let Some(ref mut runner) = *guard {
                if let Err(err) = runner.rebind() {
                    *self.web_error.lock().expect("web_error lock poisoned") = Some(err);
                } else {
                    *self.web_error.lock().expect("web_error lock poisoned") = None;
                }
            }
        } else {
            let _ = self.set_web_enabled(want);
        }
    }

    pub fn start_recording(&self, mode: &str, format: &str) {
        self.config.set("log_output_format", json!(format));
        self.logger.start(mode, format);
        let guard = self.backend.read().expect("backend lock poisoned");
        guard
            .tcu
            .fusion_logger()
            .set_chart_on_save(format.eq_ignore_ascii_case("csv_chart"));
    }

    pub fn stop_recording_save_file(&self) -> Option<String> {
        let saved_path = self.logger.stop(false)?;
        let fmt = self.config.get_str("log_output_format", "bin.gz");
        if fmt != "bin.gz" {
            let bin_path = PathBuf::from(&saved_path);
            if bin_path.extension().and_then(|e| e.to_str()) == Some("gz") {
                let notice = Arc::clone(&self.conversion_notice);
                let notice_err = Arc::clone(&self.conversion_notice);
                let fmt_ok = fmt.clone();
                convert_replay_async(
                    bin_path,
                    fmt,
                    move |files| {
                        let names: Vec<String> = files
                            .iter()
                            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                            .collect();
                        tcu_log!("[LogConverter] 已转换为 {fmt_ok}: {names:?}");
                        *notice.lock().expect("notice lock poisoned") =
                            Some((true, format!("已转换为 {fmt_ok}：{}", names.join(", "))));
                    },
                    move |err| {
                        tcu_log!("[LogConverter] 转换失败：{err}");
                        *notice_err.lock().expect("notice lock poisoned") =
                            Some((false, format!("转换失败：{err}")));
                    },
                );
            }
        }
        Some(saved_path)
    }

    pub fn stop_recording_fusion_snapshot(&self) -> Option<String> {
        let fmt = self.config.get_str("log_output_format", "bin.gz");
        let filename = {
            let guard = self.backend.read().expect("backend lock poisoned");
            guard
                .tcu
                .fusion_logger()
                .set_chart_on_save(fmt.eq_ignore_ascii_case("csv_chart"));
            guard.tcu.dump_fusion_snapshot("manual_dump")
        };
        self.logger.stop(true);
        filename.map(|f| paths::log_dir().join(f).to_string_lossy().into_owned())
    }

    pub fn active_hotkeys(&self) -> ActiveHotkeys {
        self.backend
            .read()
            .expect("backend lock poisoned")
            .active_hotkeys
            .clone()
    }

    pub fn trigger_hotkey(&self, action: HotkeyAction) -> bool {
        if !self.hotkey_debouncer.try_acquire(action, Instant::now()) {
            return false;
        }
        let guard = self.backend.read().expect("backend lock poisoned");
        dispatch_hotkey_action(&guard.tcu, &self.config, action);
        true
    }

    pub fn take_conversion_notice(&self) -> Option<(bool, String)> {
        self.conversion_notice
            .lock()
            .expect("notice lock poisoned")
            .take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_debouncer_prevents_double_fire_within_window() {
        let deb = HotkeyDebouncer::new();
        let t0 = Instant::now();
        assert!(deb.try_acquire(HotkeyAction::CycleMode, t0));
        assert!(!deb.try_acquire(HotkeyAction::CycleMode, t0 + Duration::from_millis(50)));
        assert!(deb.try_acquire(HotkeyAction::ToggleClutch, t0 + Duration::from_millis(50)));
        assert!(deb.try_acquire(HotkeyAction::CycleMode, t0 + Duration::from_millis(401)));
    }
}
