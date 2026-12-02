use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use chrono::Utc;
use serde_json::{json, Map, Value};
use windows_sys::Win32::System::Diagnostics::Debug::Beep;

use crate::clock::{Clock, SystemClock};
use crate::config::constants::Cfg;
use crate::config::store::ConfigStore;
use crate::core::mode::{Mode, MODE_ORDER};
use crate::detectors::{AirtimeDetector, ReverseHoldDetector, ReverseHoldEvent, YawTransientDetector};
use crate::input::{GlobalKeyboardHook, OutputInterface};
use crate::integrations::DiscordRpc;
use crate::learning::{
    DriveStyleTracker, GearRatioCalibrator, PowerCurveDetector, RevLimiterDetector,
};
use crate::state::{GraphBuffer, SessionStats, ShiftHistory, Watchdog};
use crate::storage::ProfileStore;
use crate::telemetry::car_key::{
    car_key_base, storage_key, CarKey, CarKeyBase, RATIO_DRIFT_BASELINE_MIN_SAMPLES,
    RATIO_DRIFT_GEARS_NEEDED, RATIO_DRIFT_GEAR_FLAG_SAMPLES, RATIO_DRIFT_THRESHOLD,
};
use crate::telemetry::{FusionSnapshotLogger, Telemetry, TelemetryLogger};

pub const CROSSOVER_RELEARN_FLASH_S: f64 = 5.0;
pub const RELEARN_BLIP_MOVE_KMH: f64 = 3.0;
pub const LEARN_MATURE_SAMPLES: usize = 5;
pub const LEARN_CONF_FLOOR: f64 = 0.5;
pub const LEARN_PLATEAU_S: f64 = 30.0;
pub const LEARN_MIN_TOP_FALLBACK: u8 = 4;
pub const CAP_CONFIRM_STICKY: usize = 2;
pub const PROFILE_AUTOSAVE_S: f64 = 15.0;
pub const TRANSMISSION_PROBE_TIMEOUT_S: f64 = 0.35;
pub const RELEARN_BLIP_MIN_TIMEOUT_S: f64 = 3.0;

struct ModeState {
    mode: Mode,
    last_auto_mode: Mode,
}

struct TcuInner {
    profiles: ProfileStore,
    last_processed_mode: Mode,

    lock_until: f64,
    no_upshift_until: f64,
    shift_count: u64,
    peak_rpm: f64,
    peak_g: f64,
    turbo_bar: f64,
    slip_streak: usize,

    brake_history: VecDeque<f64>,
    throttle_history: VecDeque<f64>,
    speed_history: VecDeque<f64>,
    brake_raw_history: VecDeque<f64>,
    throttle_raw_history: VecDeque<f64>,
    no_downshift_until: f64,
    no_predictive_until: f64,
    landing_recovery_until: f64,
    airtime_state: String,
    last_brake_time: f64,
    last_hard_brake_time: f64,
    last_downshift_time: f64,
    last_packet_time: f64,
    prev_gear: i32,
    rpm_rate_gear: i32,
    rpm_rate_last: f64,
    rpm_rate_ema: f64,
    we_shifted: bool,
    pending_upshift_from: Option<u8>,
    pending_upshift_until: f64,
    upshift_cap_by_key: HashMap<CarKey, u8>,
    upshift_cap_set_at: HashMap<CarKey, f64>,
    cap_confirm: HashMap<CarKey, usize>,
    max_gear_seen: HashMap<CarKey, u8>,
    gear_plateau_s: HashMap<CarKey, f64>,
    crossover_relearn_until: f64,
    relearn_status: Option<String>,
    relearn_status_rpm: Option<f64>,
    relearn_status_until: f64,
    last_td: Option<Telemetry>,

    reverse_lock_until: f64,
    current_car_key: Option<CarKey>,
    tune_id_by_base: HashMap<CarKeyBase, i64>,
    signature_by_key: HashMap<CarKey, i64>,
    last_profile_save: f64,
    profile_baseline_ratios: HashMap<CarKey, HashMap<u8, f64>>,
    drift_streak: HashMap<CarKey, HashMap<u8, usize>>,
    active_tune_signature: Option<i64>,
    prev_base: Option<CarKeyBase>,
    was_race_on: bool,

    racing_transmission: HashMap<CarKey, bool>,
    detect_active: Option<CarKey>,
    detect_total_frames: usize,
    detect_from_gear: u8,
    detect_gear_moved: bool,
    detect_deadline: f64,

    reverse_hold: ReverseHoldDetector,
    calibrator: GearRatioCalibrator,
    power_curve: PowerCurveDetector,
    airtime: AirtimeDetector,
    yaw_transient: YawTransientDetector,
    drive_style: DriveStyleTracker,
    rev_limiter: RevLimiterDetector,

    redline_time: f64,
    tcu_state: String,
    tcu_state_sub: String,
    attitude: String,
    attitude_sub: String,
    shift_hint: String,
    shift_advice: String,
    grip_usage: f64,
    g_lat: f64,
    g_lon: f64,

    launch_armed: bool,
    cornering_locked: bool,
    paddle_keys: (String, String),
}

pub struct TCULogic {
    kb: Arc<dyn OutputInterface>,
    config: Arc<ConfigStore>,
    logger: Arc<TelemetryLogger>,
    clock: Arc<dyn Clock>,
    mode_state: Mutex<ModeState>,
    inner: Mutex<TcuInner>,
    shift_history: ShiftHistory,
    session_stats: SessionStats,
    graph_buffer: GraphBuffer,
    watchdog: Watchdog,
    fusion_logger: Arc<FusionSnapshotLogger>,
    relearn_blip_active: Arc<AtomicBool>,
    shutdown_flag: Arc<AtomicBool>,
    down_held: Arc<AtomicBool>,
    up_held: Arc<AtomicBool>,
    keyboard_hook: Option<Arc<GlobalKeyboardHook>>,
    audio_tx: Mutex<Option<Sender<(u32, u32)>>>,
    discord_tx: Mutex<Option<Sender<(String, u64, f64)>>>,
}

fn push_bounded(dq: &mut VecDeque<f64>, cap: usize, val: f64) {
    if dq.len() >= cap {
        dq.pop_front();
    }
    dq.push_back(val);
}

impl TCULogic {
    pub fn new(
        kb: Arc<dyn OutputInterface>,
        profiles: ProfileStore,
        config: Arc<ConfigStore>,
        logger: Arc<TelemetryLogger>,
        keyboard_hook: Option<Arc<GlobalKeyboardHook>>,
    ) -> Self {
        Self::with_clock(
            kb,
            profiles,
            config,
            logger,
            Arc::new(SystemClock::new()),
            keyboard_hook,
        )
    }

    pub fn with_clock(
        kb: Arc<dyn OutputInterface>,
        profiles: ProfileStore,
        config: Arc<ConfigStore>,
        logger: Arc<TelemetryLogger>,
        clock: Arc<dyn Clock>,
        keyboard_hook: Option<Arc<GlobalKeyboardHook>>,
    ) -> Self {
        let mode_str = config.get_str("current_mode", "COMFORT");
        let initial_mode = Mode::from_str_exact(&mode_str).unwrap_or(Mode::Comfort);
        let last_auto = if initial_mode != Mode::Manual {
            initial_mode
        } else {
            Mode::Comfort
        };

        let (audio_tx, audio_rx) = mpsc::channel::<(u32, u32)>();
        let _ = thread::Builder::new()
            .name("TCU_Audio".to_string())
            .spawn(move || {
                while let Ok((freq, dur_ms)) = audio_rx.recv() {
                    unsafe {
                        Beep(freq, dur_ms);
                    }
                }
            });

        let (discord_tx, discord_rx) = mpsc::channel::<(String, u64, f64)>();
        let discord_enabled = config.get_bool("feat_discord_rpc", false);
        let _ = thread::Builder::new()
            .name("TCU_Discord".to_string())
            .spawn(move || {
                let rpc = if discord_enabled {
                    Some(DiscordRpc::new())
                } else {
                    None
                };
                while let Ok((mode_s, shifts, spd)) = discord_rx.recv() {
                    if let Some(ref r) = rpc {
                        r.update(&mode_s, shifts, spd);
                    }
                }
                if let Some(r) = rpc {
                    r.close();
                }
            });

        let tcu = Self {
            kb,
            config,
            logger,
            clock: Arc::clone(&clock),
            mode_state: Mutex::new(ModeState {
                mode: initial_mode,
                last_auto_mode: last_auto,
            }),
            inner: Mutex::new(TcuInner {
                profiles,
                last_processed_mode: initial_mode,
                lock_until: 0.0,
                no_upshift_until: 0.0,
                shift_count: 0,
                peak_rpm: 0.0,
                peak_g: 0.0,
                turbo_bar: 0.0,
                slip_streak: 0,
                brake_history: VecDeque::with_capacity(10),
                throttle_history: VecDeque::with_capacity(6),
                speed_history: VecDeque::with_capacity(20),
                brake_raw_history: VecDeque::with_capacity(10),
                throttle_raw_history: VecDeque::with_capacity(10),
                no_downshift_until: 0.0,
                no_predictive_until: 0.0,
                landing_recovery_until: 0.0,
                airtime_state: "GROUND".to_string(),
                last_brake_time: 0.0,
                last_hard_brake_time: 0.0,
                last_downshift_time: 0.0,
                last_packet_time: 0.0,
                prev_gear: -1,
                rpm_rate_gear: -1,
                rpm_rate_last: 0.0,
                rpm_rate_ema: 0.0,
                we_shifted: false,
                pending_upshift_from: None,
                pending_upshift_until: 0.0,
                upshift_cap_by_key: HashMap::new(),
                upshift_cap_set_at: HashMap::new(),
                cap_confirm: HashMap::new(),
                max_gear_seen: HashMap::new(),
                gear_plateau_s: HashMap::new(),
                crossover_relearn_until: 0.0,
                relearn_status: None,
                relearn_status_rpm: None,
                relearn_status_until: 0.0,
                last_td: None,
                reverse_lock_until: 0.0,
                current_car_key: None,
                tune_id_by_base: HashMap::new(),
                signature_by_key: HashMap::new(),
                last_profile_save: 0.0,
                profile_baseline_ratios: HashMap::new(),
                drift_streak: HashMap::new(),
                active_tune_signature: None,
                prev_base: None,
                was_race_on: false,
                racing_transmission: HashMap::new(),
                detect_active: None,
                detect_total_frames: 0,
                detect_from_gear: 0,
                detect_gear_moved: false,
                detect_deadline: 0.0,
                reverse_hold: ReverseHoldDetector::new(),
                calibrator: GearRatioCalibrator::new(),
                power_curve: PowerCurveDetector::new(),
                airtime: AirtimeDetector::new(),
                yaw_transient: YawTransientDetector::new(),
                drive_style: DriveStyleTracker::new(),
                rev_limiter: RevLimiterDetector::new(),
                redline_time: 0.0,
                tcu_state: "STANDBY".to_string(),
                tcu_state_sub: String::new(),
                attitude: "NEUTRAL".to_string(),
                attitude_sub: String::new(),
                shift_hint: String::new(),
                shift_advice: String::new(),
                grip_usage: 0.0,
                g_lat: 0.0,
                g_lon: 0.0,
                launch_armed: false,
                cornering_locked: false,
                paddle_keys: (String::new(), String::new()),
            }),
            shift_history: ShiftHistory::with_clock(20, Arc::clone(&clock)),
            session_stats: SessionStats::with_clock(Arc::clone(&clock)),
            graph_buffer: GraphBuffer::with_clock(300, Arc::clone(&clock)),
            watchdog: Watchdog::with_clock(Arc::clone(&clock)),
            fusion_logger: Arc::new(FusionSnapshotLogger::new(180, 60)),
            relearn_blip_active: Arc::new(AtomicBool::new(false)),
            shutdown_flag: Arc::new(AtomicBool::new(false)),
            down_held: Arc::new(AtomicBool::new(false)),
            up_held: Arc::new(AtomicBool::new(false)),
            keyboard_hook,
            audio_tx: Mutex::new(Some(audio_tx)),
            discord_tx: Mutex::new(Some(discord_tx)),
        };

        if Cfg::REVERSE_HOLD_MS > 0 {
            tcu.setup_paddle_listeners();
        }
        tcu
    }

    pub fn fusion_logger(&self) -> &Arc<FusionSnapshotLogger> {
        &self.fusion_logger
    }

    pub fn effective_output_mode(&self) -> &'static str {
        self.kb.effective_mode_name()
    }

    pub fn clutch_assist_enabled(&self) -> bool {
        self.config.get_bool("feat_clutch_assist", false)
            || self.config.get_bool("vjoy_use_clutch", false)
    }

    pub fn mode(&self) -> Mode {
        self.mode_state.lock().expect("mode_state poisoned").mode
    }

    pub fn set_mode(&self, mode_name: &str) {
        let Some(new_mode) = Mode::from_str_exact(mode_name) else {
            return;
        };
        {
            let mut ms = self.mode_state.lock().expect("mode_state poisoned");
            if new_mode == Mode::Manual && ms.mode != Mode::Manual {
                ms.last_auto_mode = ms.mode;
            }
            ms.mode = new_mode;
        }
        self.config
            .set("current_mode", Value::String(new_mode.as_str().to_string()));
    }

    pub fn cycle_mode(&self) {
        let new_val = {
            let mut ms = self.mode_state.lock().expect("mode_state poisoned");
            let idx = MODE_ORDER.iter().position(|&m| m == ms.mode).unwrap_or(0);
            let new_mode = MODE_ORDER[(idx + 1) % MODE_ORDER.len()];
            if new_mode == Mode::Manual && ms.mode != Mode::Manual {
                ms.last_auto_mode = ms.mode;
            }
            ms.mode = new_mode;
            new_mode.as_str()
        };
        self.config
            .set("current_mode", Value::String(new_val.to_string()));
    }

    pub fn shift_count(&self) -> u64 {
        self.inner.lock().expect("TCU inner poisoned").shift_count
    }

    fn setup_paddle_listeners(&self) {
        let Some(hook) = self.keyboard_hook.as_ref() else {
            return;
        };
        let down_key = self.kb.key_down();
        let up_key = self.kb.key_up();
        if down_key.is_empty() || up_key.is_empty() {
            return;
        }
        {
            let mut g = self.inner.lock().expect("TCU inner poisoned");
            if g.paddle_keys.0 == down_key && g.paddle_keys.1 == up_key {
                return;
            }
            g.paddle_keys = (down_key.clone(), up_key.clone());
        }
        let kb_ref = Arc::clone(&self.kb);
        hook.set_paddle_listeners(
            &down_key,
            &up_key,
            Arc::clone(&self.down_held),
            Arc::clone(&self.up_held),
            Arc::new(move |k| kb_ref.is_self_press(k)),
        );
    }

    pub fn refresh_shift_keys(&self) {
        if Cfg::REVERSE_HOLD_MS > 0 {
            self.setup_paddle_listeners();
        }
    }

    pub fn save_profiles(&self) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        self.save_profiles_locked(&mut g);
    }

    fn save_profiles_locked(&self, g: &mut TcuInner) {
        let Some(ck) = g.current_car_key else {
            return;
        };
        if ck.0 <= 0 {
            return;
        }
        let mut profile = Map::new();
        if let Some((ratios, counts)) = g.calibrator.dump(ck) {
            profile.insert("gear_ratios".into(), Value::Object(ratios));
            profile.insert("gear_counts".into(), Value::Object(counts));
        }
        if let Some(pc) = g.power_curve.dump(ck) {
            profile.insert("power_curve".into(), pc);
        }
        if let Some(rl) = g.rev_limiter.dump(ck) {
            profile.insert("rev_limiter".into(), json!(rl));
        }
        if let Some(&rt) = g.racing_transmission.get(&ck) {
            profile.insert("racing_transmission".into(), json!(rt));
        }
        profile.insert(
            "learning_state".into(),
            json!({
                "max_gear_seen": g.max_gear_seen.get(&ck).copied().unwrap_or(0),
                "gear_plateau_s": g.gear_plateau_s.get(&ck).copied().unwrap_or(0.0),
                "upshift_cap": g.upshift_cap_by_key.get(&ck).copied().unwrap_or(10),
                "cap_confirm": g.cap_confirm.get(&ck).copied().unwrap_or(0),
            }),
        );
        profile.insert("updated_at".into(), json!(Utc::now().to_rfc3339()));
        if let Some(&sig) = g.signature_by_key.get(&ck) {
            profile.insert("tune_signature".into(), json!(sig));
        }
        if g.profiles.set(ck, profile) {
            g.last_profile_save = self.clock.now_monotonic();
        }
    }

    fn sync_profile_tune_id_locked(&self, g: &mut TcuInner, td: &mut Telemetry) {
        let base = car_key_base(td);
        if base.0 <= 0 {
            return;
        }
        let prev_sig = g.active_tune_signature;
        let prev_base = g.prev_base;
        let live_sig = td.tune_signature();
        let signature_changed =
            prev_base == Some(base) && prev_sig.is_some_and(|ps| ps != live_sig);
        if !g.tune_id_by_base.contains_key(&base) || signature_changed {
            let saved_key = g.profiles.find_tune_key(base, live_sig);
            g.tune_id_by_base
                .insert(base, saved_key.map(|k| k.3).unwrap_or(live_sig));
        }
        td.profile_tune_id = g.tune_id_by_base[&base];
        let ck = td.car_key();
        g.signature_by_key.insert(ck, live_sig);
        g.active_tune_signature = Some(live_sig);
        g.prev_base = Some(base);
        if prev_base == Some(base) && prev_sig.is_some_and(|ps| ps != live_sig) {
            g.racing_transmission.remove(&ck);
        }
    }

    fn clear_learning_for_key_locked(g: &mut TcuInner, ck: CarKey) {
        g.calibrator.clear_car(ck);
        g.power_curve.clear_car(ck);
        g.rev_limiter.reset(ck, true);
        g.profile_baseline_ratios.remove(&ck);
        g.drift_streak.remove(&ck);
        g.upshift_cap_by_key.remove(&ck);
        g.upshift_cap_set_at.remove(&ck);
        g.cap_confirm.remove(&ck);
        g.max_gear_seen.remove(&ck);
        g.gear_plateau_s.remove(&ck);
        g.racing_transmission.remove(&ck);
    }

    fn shift_to_locked(&self, g: &mut TcuInner, from_gear: u8, target_gear: u8) {
        if self.relearn_blip_active.load(Ordering::Acquire) {
            return;
        }
        if !self.clutch_assist_enabled() {
            self.kb.shift_to(from_gear, target_gear);
            return;
        }
        let is_upshift = target_gear > from_gear;
        if let Some(ck) = g.current_car_key.filter(|ck| ck.0 > 0) {
            let trans_type = g.racing_transmission.get(&ck).copied();
            if trans_type.is_none() && is_upshift && g.detect_active.is_none() {
                println!("[Shift] {from_gear}->{target_gear} - detect gearbox without clutch");
                g.detect_active = Some(ck);
                g.detect_total_frames = 0;
                g.detect_from_gear = from_gear;
                g.detect_gear_moved = false;
                g.detect_deadline = self.clock.now_monotonic() + TRANSMISSION_PROBE_TIMEOUT_S;
                self.kb.shift_no_clutch(from_gear, target_gear);
                return;
            }
            if trans_type == Some(true) {
                self.kb.shift_no_clutch(from_gear, target_gear);
                return;
            }
        }
        self.kb.shift_to(from_gear, target_gear);
    }

    fn detect_transmission_frame_locked(&self, g: &mut TcuInner, td: &Telemetry) {
        let Some(ck) = g.detect_active else {
            return;
        };
        g.detect_total_frames += 1;
        if td.gear != g.detect_from_gear {
            g.detect_gear_moved = true;
        }
        if self.clock.now_monotonic() > g.detect_deadline {
            if !g.detect_gear_moved {
                g.racing_transmission.insert(ck, false);
                let from_gear = g.detect_from_gear;
                println!(
                    "[TransDetect] clutch retry ({} frames)",
                    g.detect_total_frames
                );
                g.detect_active = None;
                if (1..10).contains(&from_gear) {
                    self.kb.shift_to(from_gear, from_gear + 1);
                }
                return;
            }
            g.racing_transmission.insert(ck, false);
            println!(
                "[TransDetect] clutch ({} frames, timeout)",
                g.detect_total_frames
            );
            g.detect_active = None;
            return;
        }

        if (1..=10).contains(&td.gear) && td.gear != g.detect_from_gear {
            let sequential = g.detect_total_frames <= 5;
            g.racing_transmission.insert(ck, sequential);
            let label = if sequential { "sequential" } else { "clutch" };
            println!("[TransDetect] {label} ({} frames)", g.detect_total_frames);
            g.detect_active = None;
        }
    }

    pub fn relearn_blip_timeout_s(&self) -> f64 {
        let requested_ms = self.config.get_i64("relearn_blip_timeout_ms", 3000);
        RELEARN_BLIP_MIN_TIMEOUT_S.max(requested_ms as f64 / 1000.0)
    }

    fn set_relearn_status_locked(&self, g: &mut TcuInner, code: &str, rpm: Option<f64>, secs: f64) {
        g.relearn_status = Some(code.to_string());
        g.relearn_status_rpm = rpm;
        g.relearn_status_until = self.clock.now_monotonic() + secs;
    }

    pub fn reset_crossover_learning(&self) -> bool {
        self.reset_crossover_learning_impl(true)
    }

    pub fn reset_crossover_learning_no_blip(&self) -> bool {
        self.reset_crossover_learning_impl(false)
    }

    fn reset_crossover_learning_impl(&self, allow_blip: bool) -> bool {
        let (ck, td_opt) = {
            let mut g = self.inner.lock().expect("TCU inner poisoned");
            let Some(ck) = g.current_car_key.filter(|k| k.0 > 0) else {
                return false;
            };
            if self.relearn_blip_active.load(Ordering::Acquire) {
                return false;
            }
            g.calibrator.clear_car(ck);
            g.power_curve.clear_car(ck);
            g.rev_limiter.reset(ck, true);
            g.profile_baseline_ratios.remove(&ck);
            g.drift_streak.remove(&ck);
            g.upshift_cap_by_key.remove(&ck);
            g.upshift_cap_set_at.remove(&ck);
            g.cap_confirm.remove(&ck);
            g.max_gear_seen.remove(&ck);
            g.gear_plateau_s.remove(&ck);
            Self::reset_rpm_rise_rate_locked(&mut g);

            if let Some(mut profile) = g.profiles.get(ck).cloned() {
                for stale in ["gear_ratios", "gear_counts", "power_curve", "rev_limiter"] {
                    profile.remove(stale);
                }
                g.profiles.set(ck, profile);
            }
            g.crossover_relearn_until = self.clock.now_monotonic() + CROSSOVER_RELEARN_FLASH_S;
            println!(
                "[Crossover] relearn {}: cleared gear ratios + power curve + rev limiter",
                storage_key(ck)
            );
            (ck, g.last_td.clone())
        };

        if allow_blip {
            self.run_relearn_blip(ck, td_opt.as_ref());
        }
        true
    }

    fn run_relearn_blip(&self, ck: CarKey, td: Option<&Telemetry>) {
        if !self.config.get_bool("feat_relearn_blip", true) {
            return;
        }
        if !self.kb.relearn_blip_supported() {
            let mut g = self.inner.lock().expect("TCU inner poisoned");
            self.set_relearn_status_locked(&mut g, "skipped", None, 5.0);
            println!(
                "[Relearn] blip skipped: this output mode has no throttle channel — rev to fuel cut manually."
            );
            return;
        }
        let (last_pkt, air_state) = {
            let g = self.inner.lock().expect("TCU inner poisoned");
            (g.last_packet_time, g.airtime_state.clone())
        };
        let now = self.clock.now_unix();
        let fresh = (now - last_pkt) < 0.5;
        let ok = td.is_some_and(|t| {
            fresh && t.is_race_on != 0 && t.speed_kmh() <= 1.0 && air_state == "GROUND"
        });
        if !ok {
            let mut g = self.inner.lock().expect("TCU inner poisoned");
            self.set_relearn_status_locked(&mut g, "skipped", None, 5.0);
            println!("[Relearn] blip skipped: stop the car (race on, parked) before F7.");
            return;
        }

        let throttle_key = self
            .config
            .get_str("throttle_key", "w")
            .to_ascii_lowercase();
        let clutch_key = self
            .config
            .get_str("clutch_key", "shift")
            .to_ascii_lowercase();
        let timeout_s = self.relearn_blip_timeout_s();

        self.relearn_blip_active.store(true, Ordering::Release);
        let mut learned = false;
        let mut moved = false;

        self.kb.begin_relearn_blip(&throttle_key, &clutch_key);
        let deadline = self.clock.now_monotonic() + timeout_s;
        while self.clock.now_monotonic() < deadline {
            thread::sleep(Duration::from_millis(50));
            if self.shutdown_flag.load(Ordering::Acquire) {
                break;
            }
            let g = self.inner.lock().expect("TCU inner poisoned");
            if g.rev_limiter.dump(ck).is_some() {
                learned = true;
                break;
            }
            if g.last_td
                .as_ref()
                .is_some_and(|cur| cur.speed_kmh() > RELEARN_BLIP_MOVE_KMH)
            {
                moved = true;
                break;
            }
        }
        self.kb.end_relearn_blip();
        self.relearn_blip_active.store(false, Ordering::Release);

        let mut g = self.inner.lock().expect("TCU inner poisoned");
        if learned {
            let rpm = g.rev_limiter.dump(ck);
            self.set_relearn_status_locked(&mut g, "learned", rpm, 5.0);
            if let Some(r) = rpm {
                println!("[Relearn] fuel cut learned: {r:.0} rpm");
            }
        } else if moved {
            self.set_relearn_status_locked(&mut g, "aborted_moved", None, 5.0);
            println!(
                "[Relearn] aborted: car moved — clutch did not disengage. Set the game transmission to Manual or Manual w/ Clutch (not Automatic)."
            );
        } else {
            self.set_relearn_status_locked(&mut g, "timeout", None, 5.0);
            println!("[Relearn] timed out before locking the fuel cut; try again while parked.");
        }
    }

    fn resolve_pending_upshift_locked(g: &mut TcuInner, td: &Telemetry, now: f64) {
        let Some(pending_from) = g.pending_upshift_from else {
            return;
        };
        if td.gear > 0 && td.gear < pending_from {
            g.pending_upshift_from = None;
            g.pending_upshift_until = 0.0;
            return;
        }
        if td.gear > pending_from {
            g.pending_upshift_from = None;
            g.pending_upshift_until = 0.0;
            let ck = td.car_key();
            if ck.0 > 0 {
                g.upshift_cap_by_key.insert(ck, 10);
                g.upshift_cap_set_at.remove(&ck);
                g.cap_confirm.remove(&ck);
            }
            return;
        }
        if td.is_shifting {
            g.pending_upshift_until = g.pending_upshift_until.max(now + 0.25);
            return;
        }
        if now >= g.pending_upshift_until {
            let ck = td.car_key();
            if ck.0 > 0 {
                let rejected_gear = td.gear;
                let old_cap = g.upshift_cap_by_key.get(&ck).copied().unwrap_or(10);
                g.upshift_cap_by_key.insert(ck, old_cap.min(rejected_gear));
                if old_cap >= 10 || rejected_gear == old_cap {
                    let c = g.cap_confirm.get(&ck).copied().unwrap_or(0) + 1;
                    g.cap_confirm.insert(ck, c);
                } else {
                    g.cap_confirm.insert(ck, 1);
                }
                let confirm_cnt = g.cap_confirm.get(&ck).copied().unwrap_or(0);
                let confirmed = rejected_gear >= Cfg::UPSHIFT_CAP_HARD_FROM_GEAR
                    && confirm_cnt >= CAP_CONFIRM_STICKY;
                if td.gear < Cfg::UPSHIFT_CAP_HARD_FROM_GEAR && !confirmed {
                    g.upshift_cap_set_at.insert(ck, now);
                } else {
                    g.upshift_cap_set_at.remove(&ck);
                }
            }
            g.pending_upshift_from = None;
            g.pending_upshift_until = 0.0;
        }
    }

    fn maybe_retry_upshift_cap_locked(g: &mut TcuInner, td: &Telemetry, now: f64) {
        let ck = td.car_key();
        if ck.0 <= 0 {
            return;
        }
        let cap = g.upshift_cap_by_key.get(&ck).copied().unwrap_or(10);
        if cap >= 10 || td.gear < cap {
            return;
        }
        if cap >= Cfg::UPSHIFT_CAP_HARD_FROM_GEAR
            && g.cap_confirm.get(&ck).copied().unwrap_or(0) >= CAP_CONFIRM_STICKY
        {
            return;
        }
        if td.gear >= Cfg::UPSHIFT_CAP_HARD_FROM_GEAR {
            return;
        }
        let Some(&set_at) = g.upshift_cap_set_at.get(&ck) else {
            return;
        };
        if (now - set_at) < Cfg::UPSHIFT_CAP_RETRY_S {
            return;
        }
        if td.rpm_pct() < 0.78 || td.throttle() < 0.35 || td.brake() > 0.08 {
            return;
        }
        g.upshift_cap_by_key.insert(ck, 10);
        g.upshift_cap_set_at.remove(&ck);
    }

    fn reset_rpm_rise_rate_locked(g: &mut TcuInner) {
        g.rpm_rate_gear = -1;
        g.rpm_rate_last = 0.0;
        g.rpm_rate_ema = 0.0;
    }

    fn update_rpm_rise_rate_locked(&self, g: &mut TcuInner, td: &Telemetry, dt: f64) {
        let invalid = td.gear < 1
            || td.gear > 10
            || td.is_shifting
            || td.throttle() < 0.45
            || td.brake() > 0.05
            || td.rear_slip() > 0.8
            || td.front_slip() > 0.8
            || (self.config.get_bool("feat_airtime_lock", true) && g.airtime.is_airborne());
        if invalid {
            Self::reset_rpm_rise_rate_locked(g);
            return;
        }

        let gear_i32 = td.gear as i32;
        if g.rpm_rate_gear != gear_i32 || g.rpm_rate_last <= 0.0 {
            g.rpm_rate_gear = gear_i32;
            g.rpm_rate_last = td.current_rpm as f64;
            g.rpm_rate_ema = 0.0;
            return;
        }

        let raw_rate = ((td.current_rpm as f64 - g.rpm_rate_last) / dt.max(0.001))
            .max(0.0)
            .min(Cfg::PRE_LIMITER_MAX_RPM_RATE);
        let alpha = (dt / Cfg::PRE_LIMITER_RATE_TAU_S).min(1.0);
        g.rpm_rate_ema += alpha * (raw_rate - g.rpm_rate_ema);
        g.rpm_rate_last = td.current_rpm as f64;
    }

    fn pre_limiter_ceiling_pct_locked(g: &TcuInner, td: &Telemetry) -> f64 {
        let Some(redline) = g.rev_limiter.effective_redline(td) else {
            return Cfg::UPSHIFT_LIMITER_CEIL;
        };
        if redline <= 0.0 {
            return Cfg::UPSHIFT_LIMITER_CEIL;
        }
        let base_margin = (redline * Cfg::PRE_LIMITER_BASE_MARGIN_PCT)
            .min(Cfg::PRE_LIMITER_BASE_MARGIN_MAX_RPM)
            .max(Cfg::PRE_LIMITER_BASE_MARGIN_MIN_RPM);
        let predicted_rise = g.rpm_rate_ema * Cfg::PRE_LIMITER_LOOKAHEAD_S;
        let ceiling = (redline - base_margin - predicted_rise) / redline;
        ceiling.clamp(Cfg::PRE_LIMITER_MIN_PCT, Cfg::PRE_LIMITER_MAX_PCT)
    }

    fn update_learn_tracking_locked(g: &mut TcuInner, td: &Telemetry, dt: f64) {
        let ck = td.car_key();
        if ck.0 <= 0 || td.gear < 1 || td.gear > 10 {
            return;
        }
        let seen = g.max_gear_seen.get(&ck).copied().unwrap_or(0);
        if td.gear > seen {
            g.max_gear_seen.insert(ck, td.gear);
            g.gear_plateau_s.insert(ck, 0.0);
            return;
        }
        if td.is_race_on != 0 && td.speed_kmh() > 30.0 && td.throttle() > 0.10 {
            let cur = g.gear_plateau_s.get(&ck).copied().unwrap_or(0.0);
            g.gear_plateau_s.insert(ck, cur + dt);
        }
    }

    fn resolve_car_key_locked(g: &TcuInner, td: &Telemetry) -> CarKey {
        if td.profile_tune_id == 0 {
            let base = car_key_base(td);
            if base.0 > 0 {
                if let Some(&tune_id) = g.tune_id_by_base.get(&base) {
                    return (base.0, base.1, base.2, tune_id);
                }
                if let Some(cur) = g.current_car_key {
                    if (cur.0, cur.1, cur.2) == base {
                        return cur;
                    }
                }
            }
        }
        td.car_key()
    }

    fn learn_status_locked(g: &mut TcuInner, td: &Telemetry) -> (usize, usize, f64, bool) {
        let ck = Self::resolve_car_key_locked(g, td);
        if ck.0 <= 0 {
            return (0, 0, 0.0, false);
        }
        let mature = g.calibrator.mature_gear_count(ck, LEARN_MATURE_SAMPLES);
        let max_seen = g
            .max_gear_seen
            .get(&ck)
            .copied()
            .unwrap_or(0)
            .max(g.calibrator.max_gear_seen(ck));
        let cap = g.upshift_cap_by_key.get(&ck).copied().unwrap_or(10);
        let cap_known = cap < 10;
        let target = (if cap_known { cap } else { max_seen }).max(1) as usize;
        let conf_ok = g.power_curve.confidence(ck) >= LEARN_CONF_FLOOR;
        let top_confirmed = if cap_known {
            true
        } else {
            let plateau = g.gear_plateau_s.get(&ck).copied().unwrap_or(0.0) >= LEARN_PLATEAU_S;
            plateau && max_seen >= LEARN_MIN_TOP_FALLBACK
        };
        let full_coverage = target >= 2 && mature >= target;
        let learned = conf_ok && full_coverage && top_confirmed;
        let progress = if target > 0 {
            (mature as f64 / target as f64).min(1.0)
        } else {
            0.0
        };
        (mature, target, progress, learned)
    }

    fn reverse_exit_allows_shifts(td: &Telemetry) -> bool {
        if td.gear < 1 || td.speed_kmh() < Cfg::MIN_SPEED_KMH || td.vel_z < -0.5 {
            return false;
        }
        td.rpm_pct() >= 0.70 || td.throttle() >= 0.50
    }

    fn load_profiles_locked(g: &mut TcuInner, ck: CarKey, td: &Telemetry) {
        let Some(data) = g.profiles.get(ck).cloned() else {
            return;
        };
        if let Some(stored_sig_v) = data.get("tune_signature").filter(|v| !v.is_null()) {
            let stored_sig = stored_sig_v.as_i64();
            let live_sig = g
                .signature_by_key
                .get(&ck)
                .copied()
                .unwrap_or_else(|| td.tune_signature());
            if stored_sig != Some(live_sig) {
                println!(
                    "[Profiles] engine/drivetrain changed for {} (sig {stored_sig:?} -> {live_sig}), not loading stale data",
                    storage_key(ck)
                );
                return;
            }
        }

        if let Some(Value::Object(ratios)) = data.get("gear_ratios") {
            let empty_counts = Map::new();
            let counts = data
                .get("gear_counts")
                .and_then(|v| v.as_object())
                .unwrap_or(&empty_counts);
            g.calibrator.load(ck, ratios, counts);

            let mut baseline = HashMap::new();
            for (gk, gv) in ratios {
                let Ok(gear_num) = gk.parse::<u8>() else {
                    continue;
                };
                let Some(rv) = gv.as_f64() else {
                    continue;
                };
                if rv <= 0.0 {
                    continue;
                }
                let n = counts
                    .get(gk)
                    .or_else(|| counts.get(&gear_num.to_string()))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                if n >= RATIO_DRIFT_BASELINE_MIN_SAMPLES as i64 {
                    baseline.insert(gear_num, rv);
                }
            }
            if !baseline.is_empty() {
                g.profile_baseline_ratios.insert(ck, baseline);
            }
            g.drift_streak.remove(&ck);
        }

        if let Some(Value::Object(pc)) = data.get("power_curve") {
            g.power_curve.load(ck, pc);
        }
        if let Some(rl) = data.get("rev_limiter").and_then(|v| v.as_f64()) {
            g.rev_limiter.load(ck, rl);
        }
        if let Some(rt) = data.get("racing_transmission").and_then(|v| v.as_bool()) {
            g.racing_transmission.insert(ck, rt);
        }
        if let Some(Value::Object(ls)) = data.get("learning_state") {
            let max_seen = ls
                .get("max_gear_seen")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .clamp(0, 10) as u8;
            let plateau = ls
                .get("gear_plateau_s")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                .max(0.0);
            let mut cap = ls
                .get("upshift_cap")
                .and_then(|v| v.as_i64())
                .unwrap_or(10)
                .clamp(1, 10) as u8;
            let mut cap_confirm = ls
                .get("cap_confirm")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .max(0) as usize;
            if cap < Cfg::UPSHIFT_CAP_HARD_FROM_GEAR {
                cap = 10;
                cap_confirm = 0;
            }
            g.max_gear_seen.insert(ck, max_seen);
            g.gear_plateau_s.insert(ck, plateau);
            g.upshift_cap_by_key.insert(ck, cap);
            g.cap_confirm.insert(ck, cap_confirm);
        }
    }

    fn split_tune_profile_locked(&self, g: &mut TcuInner, td: &mut Telemetry, reason: &str) {
        let base = car_key_base(td);
        let old_ck = g.current_car_key;
        if old_ck.is_some() {
            self.save_profiles_locked(g);
        }
        let old_trans = old_ck.and_then(|k| g.racing_transmission.get(&k).copied());
        let new_id = self.clock.now_unix() as i64;
        g.tune_id_by_base.insert(base, new_id);
        td.profile_tune_id = new_id;
        g.last_td = Some(td.clone());
        let new_ck = td.car_key();
        g.signature_by_key.insert(new_ck, td.tune_signature());
        if let Some(ock) = old_ck {
            Self::clear_learning_for_key_locked(g, ock);
        }
        Self::clear_learning_for_key_locked(g, new_ck);
        if let Some(rt) = old_trans {
            g.racing_transmission.insert(new_ck, rt);
        }
        g.current_car_key = Some(new_ck);
        Self::reset_rpm_rise_rate_locked(g);
        println!(
            "[Profiles] new tune slot {} ({reason}){}",
            storage_key(new_ck),
            old_ck
                .map(|k| format!(", replaced {}", storage_key(k)))
                .unwrap_or_default()
        );
    }

    fn check_tune_ratio_drift_locked(&self, g: &mut TcuInner, td: &mut Telemetry) {
        if !self.config.get_bool("feat_per_car_profiles", true) {
            return;
        }
        let Some(ck) = g.current_car_key else {
            return;
        };
        let Some(base_ratio) = g
            .profile_baseline_ratios
            .get(&ck)
            .and_then(|m| m.get(&td.gear).copied())
        else {
            return;
        };
        if base_ratio <= 0.0 || td.gear < 2 {
            return;
        }
        if td.is_shifting
            || td.speed_kmh() < GearRatioCalibrator::MIN_SPEED_KMH
            || td.current_rpm <= 0.0
            || td.throttle() < 0.45
            || td.torque_nm <= 0.0
            || td.rear_slip() > 0.8
            || td.front_slip() > 0.8
        {
            return;
        }
        let raw = td.current_rpm as f64 / td.speed_kmh();
        if !(GearRatioCalibrator::RATIO_MIN_RPM_PER_KMH
            ..=GearRatioCalibrator::RATIO_MAX_RPM_PER_KMH)
            .contains(&raw)
        {
            return;
        }
        let dev = (raw - base_ratio).abs() / base_ratio;
        let streak = g.drift_streak.entry(ck).or_default();
        if dev > RATIO_DRIFT_THRESHOLD {
            let c = streak.get(&td.gear).copied().unwrap_or(0) + 1;
            streak.insert(td.gear, c);
        } else if dev < RATIO_DRIFT_THRESHOLD * 0.5 {
            streak.insert(td.gear, 0);
        }
        let flagged = streak
            .values()
            .filter(|&&s| s >= RATIO_DRIFT_GEAR_FLAG_SAMPLES)
            .count();
        if flagged >= RATIO_DRIFT_GEARS_NEEDED {
            let reason = format!("gearbox change ({flagged} gears drifted)");
            self.split_tune_profile_locked(g, td, &reason);
        }
    }

    pub fn shutdown(&self) {
        self.shutdown_flag.store(true, Ordering::Release);
        if self.relearn_blip_active.load(Ordering::Acquire) {
            self.kb.end_relearn_blip();
        }
        self.save_profiles();
        drop(self.audio_tx.lock().expect("audio_tx poisoned").take());
        drop(self.discord_tx.lock().expect("discord_tx poisoned").take());
        if let Some(ref hook) = self.keyboard_hook {
            hook.clear_paddle_listeners();
        }
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.paddle_keys = (String::new(), String::new());
    }

    pub fn snapshot(&self, td: Option<&Telemetry>) -> Map<String, Value> {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        self.snapshot_locked(&mut g, td)
    }

    fn snapshot_locked(&self, g: &mut TcuInner, td: Option<&Telemetry>) -> Map<String, Value> {
        let Some(td) = td else {
            let mut m = Map::new();
            m.insert("gear".into(), json!(-1));
            m.insert("speed_kmh".into(), json!(0));
            m.insert("rpm".into(), json!(0));
            m.insert("rpm_max".into(), json!(0));
            m.insert("rpm_pct".into(), json!(0));
            m.insert("throttle".into(), json!(0));
            m.insert("brake".into(), json!(0));
            m.insert("tcu_state".into(), json!("OFFLINE"));
            m.insert("tcu_state_sub".into(), json!("no telemetry"));
            m.insert("power_kw".into(), json!(0));
            m.insert("torque_nm".into(), json!(0));
            m.insert("turbo_bar".into(), json!(0));
            m.insert("drivetrain".into(), json!("—"));
            m.insert("attitude".into(), json!("NEUTRAL"));
            m.insert("attitude_sub".into(), json!(""));
            m.insert("g_lat".into(), json!(0));
            m.insert("g_lon".into(), json!(0));
            m.insert("grip_usage".into(), json!(0));
            m.insert("shift_hint".into(), json!(""));
            m.insert("shift_advice".into(), json!(""));
            m.insert("peak_rpm".into(), json!(g.peak_rpm));
            m.insert("peak_g".into(), json!(g.peak_g));
            m.insert("calibrated".into(), json!(false));
            m.insert("log_status".into(), self.logger.status());
            m.insert("power_curve_learned".into(), json!(false));
            m.insert("crossover_relearning".into(), json!(false));
            m.insert("crossover_learned".into(), json!(false));
            m.insert("clutch_assist_enabled".into(), json!(self.clutch_assist_enabled()));
            m.insert("transmission_type".into(), json!("unknown"));
            m.insert("relearn_status".into(), Value::Null);
            m.insert("relearn_status_rpm".into(), Value::Null);
            m.insert("learn_mature_gears".into(), json!(0));
            m.insert("learn_target_gears".into(), json!(0));
            m.insert("learn_progress".into(), json!(0.0));
            m.insert("shift_history".into(), json!([]));
            m.insert("session_stats".into(), self.session_stats.snapshot());
            m.insert("watchdog_stuck".into(), json!(self.watchdog.check()));
            m.insert("drive_style_index".into(), json!(0.0));
            m.insert("drive_style_regime".into(), json!("CRUISE"));
            m.insert("airborne".into(), json!(false));
            m.insert("landing_recovery".into(), json!(false));
            m.insert("airtime_state".into(), json!("GROUND"));
            m.insert("yaw_transient".into(), json!(false));
            m.insert("peak_power_rpm_pct".into(), Value::Null);
            m.insert("peak_torque_rpm_pct".into(), Value::Null);
            m.insert("is_race_on".into(), json!(false));
            m.insert("driving_log".into(), json!(false));
            return m;
        };

        let ck = Self::resolve_car_key_locked(g, td);
        let (mature_gears, target_gears, learn_progress, crossover_learned) =
            Self::learn_status_locked(g, td);
        let trans_type = if ck.0 <= 0 {
            Value::Null
        } else {
            match g.racing_transmission.get(&ck).copied() {
                Some(true) => Value::String("sequential".into()),
                Some(false) => Value::String("clutch".into()),
                None => Value::String("unknown".into()),
            }
        };
        let mono = self.clock.now_monotonic();
        let now = self.clock.now_unix();
        let relearn_status_val = if mono < g.relearn_status_until {
            g.relearn_status
                .as_ref()
                .map(|s| Value::String(s.clone()))
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };

        let mut m = Map::new();
        m.insert("gear".into(), json!(td.gear));
        m.insert("is_race_on".into(), json!(td.is_race_on != 0));
        m.insert("speed_kmh".into(), json!(td.speed_kmh()));
        m.insert("rpm".into(), json!(td.current_rpm));
        m.insert("rpm_max".into(), json!(td.engine_max_rpm));
        m.insert("rpm_pct".into(), json!(td.rpm_pct()));
        m.insert("throttle".into(), json!(td.throttle()));
        m.insert("brake".into(), json!(td.brake()));
        m.insert("tcu_state".into(), json!(g.tcu_state));
        m.insert("tcu_state_sub".into(), json!(g.tcu_state_sub));
        m.insert("power_kw".into(), json!(td.power_w as f64 / 1000.0));
        m.insert("torque_nm".into(), json!(td.torque_nm));
        m.insert("turbo_bar".into(), json!(g.turbo_bar));
        m.insert("drivetrain".into(), json!(td.drivetrain_name()));
        m.insert("attitude".into(), json!(g.attitude));
        m.insert("attitude_sub".into(), json!(g.attitude_sub));
        m.insert("g_lat".into(), json!(g.g_lat));
        m.insert("g_lon".into(), json!(g.g_lon));
        m.insert("grip_usage".into(), json!(g.grip_usage));
        m.insert("shift_hint".into(), json!(g.shift_hint));
        m.insert("shift_advice".into(), json!(g.shift_advice));
        m.insert("peak_rpm".into(), json!(g.peak_rpm));
        m.insert("peak_g".into(), json!(g.peak_g));
        m.insert("calibrated".into(), json!(g.calibrator.has_data(ck)));
        m.insert("power_curve_learned".into(), json!(g.power_curve.has_data(ck)));
        m.insert(
            "crossover_relearning".into(),
            json!(mono < g.crossover_relearn_until),
        );
        m.insert("crossover_learned".into(), json!(crossover_learned));
        m.insert("clutch_assist_enabled".into(), json!(self.clutch_assist_enabled()));
        m.insert("transmission_type".into(), trans_type);
        m.insert("relearn_status".into(), relearn_status_val);
        m.insert(
            "relearn_status_rpm".into(),
            g.relearn_status_rpm.map(|r| json!(r)).unwrap_or(Value::Null),
        );
        m.insert("learn_mature_gears".into(), json!(mature_gears));
        m.insert("learn_target_gears".into(), json!(target_gears));
        m.insert("learn_progress".into(), json!(learn_progress));
        m.insert("log_status".into(), self.logger.status());
        m.insert("shift_history".into(), Value::Array(self.shift_history.snapshot()));
        m.insert("session_stats".into(), self.session_stats.snapshot());
        m.insert("watchdog_stuck".into(), json!(self.watchdog.check()));
        m.insert("car_ordinal".into(), json!(td.car_ordinal));
        m.insert("car_class".into(), json!(td.car_class));
        m.insert("pi".into(), json!(td.pi));
        m.insert(
            "drive_style_index".into(),
            json!((g.drive_style.index() * 100.0).round() / 100.0),
        );
        m.insert("drive_style_regime".into(), json!(g.drive_style.regime()));
        m.insert("airborne".into(), json!(g.airtime.is_airborne()));
        m.insert("landing_recovery".into(), json!(g.landing_recovery_until > now));
        m.insert("airtime_state".into(), json!(g.airtime_state));
        m.insert("yaw_transient".into(), json!(g.yaw_transient.is_blocking()));
        m.insert(
            "peak_power_rpm_pct".into(),
            g.power_curve
                .peak_power_rpm(ck)
                .map(|v| json!(v))
                .unwrap_or(Value::Null),
        );
        m.insert(
            "peak_torque_rpm_pct".into(),
            g.power_curve
                .peak_torque_rpm(ck)
                .map(|v| json!(v))
                .unwrap_or(Value::Null),
        );
        m.insert("driving_log".into(), json!(false));
        m
    }

    pub fn snapshot_graph(&self) -> Vec<Value> {
        self.graph_buffer.snapshot()
    }

    pub fn process(&self, mut td: Telemetry, _raw_packet: Option<&[u8]>) {
        let push_snapshot = {
            let mut g = self.inner.lock().expect("TCU inner poisoned");
            self.process_internal_locked(&mut g, &mut td);
            if self.config.get_bool("feat_fusion_logger", false) || self.logger.is_recording() {
                Some(self.snapshot_locked(&mut g, Some(&td)))
            } else {
                None
            }
        };
        if let Some(snap) = push_snapshot {
            self.fusion_logger.push(&td, &snap);
        }
    }

    fn process_internal_locked(&self, g: &mut TcuInner, td: &mut Telemetry) {
        let now = self.clock.now_unix();

        let incoming_base = car_key_base(td);
        let current_base = g.current_car_key.map(|k| (k.0, k.1, k.2));
        let switched_base = incoming_base.0 > 0 && current_base != Some(incoming_base);
        let live_sig = td.tune_signature();
        let switched_signature = incoming_base.0 > 0
            && current_base == Some(incoming_base)
            && g.active_tune_signature.is_some_and(|s| s != live_sig);
        let saved_previous = (switched_base || switched_signature) && g.current_car_key.is_some();
        if saved_previous {
            self.save_profiles_locked(g);
        }

        self.sync_profile_tune_id_locked(g, td);
        g.last_td = Some(td.clone());
        let ck = td.car_key();
        if g.detect_active.is_some_and(|active| active != ck) {
            g.detect_active = None;
        }
        self.detect_transmission_frame_locked(g, td);

        if ck.0 > 0 && Some(ck) != g.current_car_key {
            if g.current_car_key.is_some() && !saved_previous {
                self.save_profiles_locked(g);
            }
            g.current_car_key = Some(ck);
            g.peak_rpm = 0.0;
            g.peak_g = 0.0;
            g.pending_upshift_from = None;
            g.pending_upshift_until = 0.0;
            Self::reset_rpm_rise_rate_locked(g);
            Self::clear_learning_for_key_locked(g, ck);
            Self::load_profiles_locked(g, ck, td);
        }

        g.was_race_on = td.is_race_on != 0;

        let dt = if g.last_packet_time > 0.0 {
            (now - g.last_packet_time).clamp(0.001, 0.100)
        } else {
            0.016
        };

        if g.last_packet_time > 0.0 && (now - g.last_packet_time) > 0.8 {
            g.prev_gear = td.gear as i32;
            g.no_downshift_until = 0.0;
            g.no_upshift_until = 0.0;
            g.lock_until = 0.0;
            g.no_predictive_until = 0.0;
            g.landing_recovery_until = 0.0;
            g.airtime_state = "GROUND".to_string();
            g.reverse_lock_until = 0.0;
            g.launch_armed = false;
            g.slip_streak = 0;
            g.pending_upshift_from = None;
            g.pending_upshift_until = 0.0;
            Self::reset_rpm_rise_rate_locked(g);
            g.last_hard_brake_time = 0.0;
            g.brake_history.clear();
            g.throttle_history.clear();
            g.speed_history.clear();
            g.brake_raw_history.clear();
            g.throttle_raw_history.clear();
            g.tcu_state = "RESUMING".to_string();
            g.tcu_state_sub = "from menu/pause".to_string();
        }

        g.last_packet_time = now;
        Self::resolve_pending_upshift_locked(g, td, now);

        if td.is_shifting {
            g.tcu_state = "SHIFTING".to_string();
            g.tcu_state_sub = "Forza mid-shift".to_string();
            return;
        }

        let gear_i32 = td.gear as i32;
        if gear_i32 != g.prev_gear && gear_i32 > 0 && g.prev_gear > 0 {
            if gear_i32 > g.prev_gear {
                g.upshift_cap_by_key.insert(ck, 10);
                g.cap_confirm.remove(&ck);
                g.pending_upshift_from = None;
                g.pending_upshift_until = 0.0;
            }
            if !g.we_shifted {
                let airborne =
                    self.config.get_bool("feat_airtime_lock", true) && g.airtime.is_airborne();
                if td.brake() < 0.30 && !airborne {
                    g.no_downshift_until = g.no_downshift_until.max(now + 0.8);
                }
                if !airborne {
                    g.no_upshift_until = g.no_upshift_until.max(now + 0.5);
                }
                if self.config.get_bool("feat_fusion_logger", false) {
                    self.fusion_logger.trigger_snapshot("manual_shift", None);
                }
            }
        }
        g.prev_gear = gear_i32;
        g.we_shifted = false;

        push_bounded(&mut g.brake_history, 10, td.brake());
        push_bounded(&mut g.throttle_history, 6, td.throttle());
        push_bounded(&mut g.speed_history, 20, td.speed_kmh());
        push_bounded(&mut g.brake_raw_history, 10, td.brake());
        push_bounded(&mut g.throttle_raw_history, 10, td.throttle());

        Self::update_learn_tracking_locked(g, td, dt);

        let thr_avg =
            g.throttle_history.iter().sum::<f64>() / g.throttle_history.len().max(1) as f64;
        let brk_avg = g.brake_history.iter().sum::<f64>() / g.brake_history.len().max(1) as f64;
        td.accel_raw = (thr_avg * 255.0) as u8;
        td.brake_raw = (brk_avg * 255.0) as u8;

        if td.brake() > 0.15 {
            g.last_brake_time = now;
        }
        if td.brake() > 0.50 {
            g.last_hard_brake_time = now;
        }
        if (td.current_rpm as f64) > g.peak_rpm {
            g.peak_rpm = td.current_rpm as f64;
        }

        if td.rpm_pct() > 0.98 && td.gear > 0 {
            if g.redline_time == 0.0 {
                g.redline_time = now;
            } else if (now - g.redline_time) > 1.5 {
                if self.config.get_bool("feat_fusion_logger", false) {
                    self.fusion_logger.trigger_snapshot("anomaly_redline", None);
                }
                g.redline_time = now;
            }
        } else {
            g.redline_time = 0.0;
        }

        g.g_lat = td.accel_x as f64 / 9.81;
        g.g_lon = td.accel_z as f64 / 9.81;
        let g_total = (g.g_lat * g.g_lat + g.g_lon * g.g_lon).sqrt();
        if g_total > g.peak_g {
            g.peak_g = g_total;
        }

        Self::update_turbo_locked(g, td, dt);
        Self::update_attitude_locked(g, td);
        g.calibrator.observe(td);

        g.rev_limiter.observe(td, g.last_downshift_time, now);
        if let Some(real_redline) = g.rev_limiter.effective_redline(td) {
            let emax = td.engine_max_rpm as f64;
            if real_redline > emax * 0.5 && real_redline <= emax {
                td.engine_max_rpm = real_redline as f32;
            }
        }

        if self.config.get_bool("feat_power_curve", true) {
            g.power_curve.observe(td);
        }
        if self.config.get_bool("feat_airtime_lock", true) {
            let air = g.airtime.update(td, now);
            if air.airborne_started {
                g.airtime_state = "AIRBORNE".to_string();
            }
            if air.just_landed && self.config.get_bool("feat_landing_recovery", true) {
                g.airtime_state = "LANDING".to_string();
                g.landing_recovery_until = now + 0.90;
                g.no_downshift_until = 0.0;
                g.no_predictive_until = 0.0;
                g.no_upshift_until = g.no_upshift_until.max(now + 0.80);
            } else if !air.airborne && g.landing_recovery_until <= now {
                g.airtime_state = "GROUND".to_string();
            }
        }
        if self.config.get_bool("feat_transient_lock", true) {
            g.yaw_transient.update(td, now);
        }
        self.update_rpm_rise_rate_locked(g, td, dt);
        if self.config.get_bool("feat_drive_style", true) {
            g.drive_style.update(td, g.g_lat, now);
        }

        self.session_stats
            .update_peaks(td, g.g_lat, g.g_lon, td.power_w as f64 / 1000.0);
        self.graph_buffer.push(td);
        self.watchdog.heartbeat();

        let current_mode = self.mode();
        if self.config.get_bool("feat_discord_rpc", false) {
            if let Some(ref tx) = *self.discord_tx.lock().expect("discord_tx poisoned") {
                let _ = tx.send((
                    current_mode.as_str().to_string(),
                    g.shift_count,
                    td.speed_kmh(),
                ));
            }
        }

        if self.config.get_bool("feat_reverse_hold", true) {
            let q_held = self.down_held.load(Ordering::Acquire);
            let e_held = self.up_held.load(Ordering::Acquire);
            let kb_ref = Arc::clone(&self.kb);
            if let Some(ReverseHoldEvent::EngagedReverse) =
                g.reverse_hold
                    .update(td, q_held, e_held, now, |from, to| kb_ref.shift_to(from, to))
            {
                g.tcu_state = "REVERSE (held)".to_string();
                g.tcu_state_sub = "user engaged R".to_string();
            }
        }

        let is_reverse_now = td.gear == 0 || (td.vel_z < -1.5 && td.gear <= 1);
        if is_reverse_now {
            g.tcu_state = "REVERSE".to_string();
            g.tcu_state_sub = "TCU passive".to_string();
            g.reverse_lock_until = now + Cfg::REVERSE_EXIT_LOCK_S;
            return;
        }

        if now < g.reverse_lock_until && !Self::reverse_exit_allows_shifts(td) {
            g.tcu_state = "REVERSE".to_string();
            g.tcu_state_sub = "exiting R...".to_string();
            return;
        }

        self.check_tune_ratio_drift_locked(g, td);
        if (self.clock.now_monotonic() - g.last_profile_save) >= PROFILE_AUTOSAVE_S {
            self.save_profiles_locked(g);
        }

        if current_mode != g.last_processed_mode {
            g.last_processed_mode = current_mode;
            g.launch_armed = false;
            g.no_upshift_until = 0.0;
        }

        if current_mode == Mode::Manual {
            g.tcu_state = "MANUAL".to_string();
            g.tcu_state_sub = "TCU off".to_string();
            if self.config.get_bool("feat_shift_advisor", true) {
                self.compute_shift_advisor_locked(g, td);
            }
            return;
        }

        g.shift_hint.clear();
        g.shift_advice.clear();

        if self.config.get_bool("feat_launch_control", true)
            && Self::launch_control_locked(g, td, now)
        {
            return;
        }

        if now < g.lock_until {
            if Self::just_impacted_locked(g) {
                g.lock_until = now;
                g.no_downshift_until = 0.0;
            } else if td.brake() > 0.45 && (g.lock_until - now) > 0.20 {
                g.lock_until = now + 0.20;
            } else {
                g.tcu_state = "POST-SHIFT".to_string();
                g.tcu_state_sub = "stabilizing".to_string();
                return;
            }
        }

        if self.config.get_bool("feat_airtime_lock", true) && g.airtime.is_airborne() {
            g.tcu_state = "AIRBORNE".to_string();
            g.tcu_state_sub = "holding decisions".to_string();
            return;
        }

        let min_sensible_speed = Self::min_sensible_speed_for_gear_locked(g, td);
        if td.gear >= 2 && td.speed_kmh() < min_sensible_speed && td.rpm_pct() < 0.40 {
            g.tcu_state = "GEAR MISMATCH".to_string();
            g.tcu_state_sub = format!("too high for {:.0} km/h", td.speed_kmh());
            g.no_downshift_until = g.no_downshift_until.min(now + 0.20);
            let sub = format!("{}→{}", td.gear, td.gear - 1);
            self.shift_down_locked(g, td, 350, "MISMATCH", &sub, None);
            return;
        }

        if td.speed_kmh() < Cfg::MIN_SPEED_KMH {
            g.tcu_state = "STANDSTILL".to_string();
            g.tcu_state_sub.clear();
            if td.gear >= 2 && td.speed_kmh() < 10.0 {
                let sub = format!("{}→{}", td.gear, td.gear - 1);
                self.shift_down_locked(g, td, 600, "STANDSTILL", &sub, None);
            }
            return;
        }

        g.cornering_locked = false;
        let cornering_thr = self.config.get_i64("cornering_yaw", 22) as f64 / 100.0;
        if self.config.get_bool("feat_cornering_lock", true)
            && (td.ang_vel_z.abs() as f64) > cornering_thr
        {
            g.cornering_locked = true;
            g.tcu_state = "CORNERING".to_string();
            g.tcu_state_sub = "upshift locked".to_string();
        }

        Self::maybe_retry_upshift_cap_locked(g, td, now);

        match current_mode {
            Mode::Comfort => self.mode_comfort_locked(g, td, now),
            Mode::Race => self.mode_race_locked(g, td, now),
            Mode::Drift => self.mode_drift_locked(g, td, now),
            Mode::Offroad => self.mode_offroad_locked(g, td, now),
            Mode::Manual => {}
        }
    }

    fn shift_up_locked(
        &self,
        g: &mut TcuInner,
        td: &Telemetry,
        mut lock_ms: i64,
        state: &str,
        sub: &str,
        downshift_lock_s: f64,
    ) -> bool {
        if td.gear >= 10 || g.cornering_locked {
            return false;
        }
        let now = self.clock.now_unix();
        if g.pending_upshift_from == Some(td.gear) && now < g.pending_upshift_until {
            return false;
        }
        let ck = td.car_key();
        if ck.0 > 0 && td.gear >= g.upshift_cap_by_key.get(&ck).copied().unwrap_or(10) {
            return false;
        }
        if td.gear <= 2 {
            lock_ms = lock_ms.max(Cfg::LOW_GEAR_LOCK_MS);
        }

        g.tcu_state = state.to_string();
        g.tcu_state_sub = sub.to_string();
        g.lock_until = now + (lock_ms as f64 / 1000.0);
        g.pending_upshift_from = Some(td.gear);
        g.pending_upshift_until = now + Cfg::UPSHIFT_PENDING_TIMEOUT_S;
        g.no_upshift_until = g.no_upshift_until.max(g.lock_until);
        if downshift_lock_s > 0.0 {
            g.no_downshift_until = g.no_downshift_until.max(now + downshift_lock_s);
        }
        g.we_shifted = true;
        g.shift_count += 1;
        self.shift_to_locked(g, td.gear, td.gear + 1);
        self.logger.mark_event();
        self.shift_history
            .record("UP", td, state, self.mode().as_str(), None, Some(now));
        self.session_stats.record_shift("UP", state);
        if self.config.get_bool("feat_fusion_logger", false) {
            self.fusion_logger.trigger_snapshot("auto_up", None);
        }
        if self.config.get_bool("feat_sound_beep", false) {
            if let Some(ref tx) = *self.audio_tx.lock().expect("audio_tx poisoned") {
                let _ = tx.send((3000, 40));
            }
        }
        true
    }

    fn shift_down_locked(
        &self,
        g: &mut TcuInner,
        td: &Telemetry,
        lock_ms: i64,
        state: &str,
        sub: &str,
        cascade_lock_s: Option<f64>,
    ) -> bool {
        if td.gear <= 1 {
            return false;
        }
        let now = self.clock.now_unix();
        if now < g.no_downshift_until {
            return false;
        }
        let projected = g
            .calibrator
            .project_rpm_after_shift(td, td.gear - 1)
            .unwrap_or_else(|| {
                td.current_rpm as f64 * (td.gear as f64 / (td.gear - 1).max(1) as f64)
            });
        if projected > td.engine_max_rpm as f64 * Cfg::OVER_REV_LIMIT {
            g.tcu_state = "OVER-REV BLOCKED".to_string();
            return false;
        }

        g.tcu_state = state.to_string();
        g.tcu_state_sub = sub.to_string();
        g.lock_until = now + (lock_ms as f64 / 1000.0);

        let cascade_lock = if let Some(cl) = cascade_lock_s {
            cl
        } else if matches!(state, "BRAKE DOWN" | "MISMATCH" | "ENGINE BRAKE") || td.brake() > 0.45 {
            0.30
        } else if matches!(state, "KICKDOWN" | "PREDICTIVE" | "TORQUE DOWN" | "BAND DOWN") {
            0.70
        } else if matches!(state, "ANTI-STALL" | "STANDSTILL" | "COAST DOWN" | "DRIFT HOLD") {
            0.60
        } else {
            0.90
        };

        g.no_downshift_until = now + cascade_lock;
        g.we_shifted = true;
        g.shift_count += 1;
        g.last_downshift_time = now;
        self.shift_to_locked(g, td.gear, td.gear - 1);
        self.logger.mark_event();
        self.shift_history
            .record("DOWN", td, state, self.mode().as_str(), None, Some(now));
        self.session_stats.record_shift("DOWN", state);
        if self.config.get_bool("feat_fusion_logger", false) {
            self.fusion_logger.trigger_snapshot("auto_down", None);
        }
        if self.config.get_bool("feat_sound_beep", false) {
            if let Some(ref tx) = *self.audio_tx.lock().expect("audio_tx poisoned") {
                let _ = tx.send((1500, 50));
            }
        }
        true
    }

    fn shift_down_double_locked(
        &self,
        g: &mut TcuInner,
        td: &Telemetry,
        lock_ms: i64,
        target: u8,
    ) -> bool {
        if td.gear <= 2 {
            return false;
        }
        let now = self.clock.now_unix();
        if now < g.no_downshift_until {
            return false;
        }
        let projected = g
            .calibrator
            .project_rpm_after_shift(td, td.gear - 2)
            .unwrap_or_else(|| {
                td.current_rpm as f64 * (td.gear as f64 / (td.gear - 2).max(1) as f64)
            });
        if projected > td.engine_max_rpm as f64 * Cfg::OVER_REV_LIMIT {
            return false;
        }

        g.tcu_state = "BRAKE DOWN".to_string();
        g.tcu_state_sub = format!("skip →{target}");
        g.lock_until = now + (lock_ms as f64 / 1000.0);
        g.no_downshift_until = now + 0.30;
        g.we_shifted = true;
        g.shift_count += 2;
        g.last_downshift_time = now;
        self.shift_to_locked(g, td.gear, target);
        self.logger.mark_event();
        self.shift_history.record(
            "DOWN",
            td,
            "SKIP DOWN",
            self.mode().as_str(),
            None,
            Some(now),
        );
        self.session_stats.record_shift("DOWN", "BRAKE DOWN");
        self.session_stats.record_shift("DOWN", "BRAKE DOWN");
        if self.config.get_bool("feat_fusion_logger", false) {
            self.fusion_logger
                .trigger_snapshot("auto_double_down", None);
        }
        if self.config.get_bool("feat_sound_beep", false) {
            if let Some(ref tx) = *self.audio_tx.lock().expect("audio_tx poisoned") {
                let _ = tx.send((1500, 50));
            }
        }
        true
    }

    #[inline]
    fn curve(throttle: f64, low: f64, mid: f64, high: f64) -> f64 {
        let throttle = throttle.clamp(0.0, 1.0);
        if throttle <= 0.50 {
            let t = throttle / 0.50;
            low + (mid - low) * t
        } else {
            let t = (throttle - 0.50) / 0.50;
            mid + (high - mid) * t
        }
    }

    fn speed_stable_locked(g: &TcuInner, delta_kmh: f64) -> bool {
        if g.speed_history.len() < 15 {
            return false;
        }
        let max = g
            .speed_history
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        let min = g.speed_history.iter().copied().fold(f64::INFINITY, f64::min);
        (max - min) < delta_kmh
    }

    fn kickdown_pedal_threshold(&self, td: &Telemetry, base: f64) -> f64 {
        if !self.config.get_bool("feat_drivetrain_aware", true) {
            return base;
        }
        match td.drivetrain {
            0 => (base + 0.08).min(0.95),
            2 => (base - 0.05).max(0.40),
            _ => base,
        }
    }

    fn brake_is_spike_locked(g: &TcuInner) -> bool {
        let len = g.brake_raw_history.len();
        if len < 8 {
            return false;
        }
        let old = g.brake_raw_history.iter().take(4).sum::<f64>() / 4.0;
        let new = g.brake_raw_history.iter().skip(len - 4).sum::<f64>() / 4.0;
        (new - old) > Cfg::BRAKE_SPIKE_DELTA
    }

    fn throttle_ramp_up_locked(g: &TcuInner) -> f64 {
        let len = g.throttle_raw_history.len();
        if len < 9 {
            return 0.0;
        }
        let old = g.throttle_raw_history.iter().take(3).sum::<f64>() / 3.0;
        let new = g.throttle_raw_history.iter().skip(len - 3).sum::<f64>() / 3.0;
        (new - old).max(0.0)
    }

    fn should_brake_downshift_locked(&self, g: &TcuInner, td: &Telemetry, base_thr: f64) -> bool {
        if td.brake() < base_thr {
            return false;
        }
        if !self.config.get_bool("feat_brake_curve", true) {
            return true;
        }
        if Self::brake_is_spike_locked(g) {
            return true;
        }
        let len = g.brake_raw_history.len();
        if len >= 6 && td.brake() > 0.55 {
            let min_recent = g
                .brake_raw_history
                .iter()
                .skip(len - 6)
                .copied()
                .fold(f64::INFINITY, f64::min);
            if min_recent > 0.45 {
                return true;
            }
        }
        false
    }

    fn speed_decreasing_locked(g: &TcuInner, delta: f64) -> bool {
        let len = g.speed_history.len();
        if len < 10 {
            return false;
        }
        let start = len - 10;
        let old = g.speed_history.iter().skip(start).take(3).sum::<f64>() / 3.0;
        let new = g.speed_history.iter().skip(len - 3).sum::<f64>() / 3.0;
        (old - new) > delta
    }

    fn just_impacted_locked(g: &TcuInner) -> bool {
        let len = g.speed_history.len();
        if len < 2 {
            return false;
        }
        (g.speed_history[len - 2] - g.speed_history[len - 1]) > Cfg::IMPACT_DECEL_KMH
    }

    fn should_track_brake_downshift_locked(
        &self,
        g: &TcuInner,
        td: &Telemetry,
        base_thr: f64,
    ) -> bool {
        if td.brake() < base_thr {
            return false;
        }
        if !self.config.get_bool("feat_brake_curve", true) {
            return true;
        }
        if Self::brake_is_spike_locked(g) {
            return true;
        }
        if td.brake() > 0.30 && Self::speed_decreasing_locked(g, 0.8) {
            return true;
        }
        if td.brake() > 0.45 {
            return true;
        }
        false
    }

    fn wheelspin_upshift_now_locked(&self, g: &mut TcuInner, td: &Telemetry) -> bool {
        if !self.config.get_bool("feat_drivetrain_aware", true) {
            return false;
        }
        if self.config.get_bool("feat_power_curve", true)
            && g.power_curve.confidence(td.car_key()) < 0.25
        {
            g.slip_streak = 0;
            return false;
        }
        if td.gear < 1 || td.gear > 3 || td.throttle() < 0.40 {
            g.slip_streak = 0;
            return false;
        }

        let slip = match td.drivetrain {
            0 => td.slip_fl.max(td.slip_fr),
            1 => td.slip_rl.max(td.slip_rr),
            _ => td
                .slip_fl
                .max(td.slip_fr)
                .max(td.slip_rl)
                .max(td.slip_rr),
        };
        if slip > 1.2 {
            g.slip_streak += 1;
            g.slip_streak >= 3
        } else {
            g.slip_streak = 0;
            false
        }
    }

    fn track_brake_down_locked(
        &self,
        g: &mut TcuInner,
        td: &Telemetry,
        now: f64,
        brake_thr: f64,
        lock_ms: i64,
    ) -> bool {
        if !self.should_track_brake_downshift_locked(g, td, brake_thr) {
            return false;
        }
        if td.gear <= 1 || td.speed_kmh() <= 25.0 {
            return false;
        }
        let brake_margin = 0.20 * (td.brake() / 0.80).min(1.0);
        let projected_speed = td.speed_kmh() * (1.0 - brake_margin);
        let target = Self::target_gear_for_braking_locked(g, td, Some(projected_speed));

        if let Some(tgt) = target {
            if tgt >= td.gear && !(td.rpm_pct() < 0.50 && td.brake() > 0.70) {
                return false;
            }
            if tgt <= td.gear.saturating_sub(3)
                && td.brake() > 0.80
                && td.gear >= 4
                && self.shift_down_double_locked(g, td, lock_ms, tgt)
            {
                g.no_upshift_until = now + 0.5;
                return true;
            }
        }

        let sub = match target {
            Some(tgt) if tgt < td.gear - 1 => format!("→{tgt}"),
            None => "no ratio data".to_string(),
            Some(_) => "panic brake".to_string(),
        };

        if !self.shift_down_locked(g, td, lock_ms, "BRAKE DOWN", &sub, None) {
            return false;
        }
        g.no_upshift_until = now + 0.5;
        true
    }

    fn track_out_of_band_kickdown_locked(
        &self,
        g: &mut TcuInner,
        td: &Telemetry,
        now: f64,
        climb_only: bool,
    ) -> bool {
        let climbing = Self::on_climb_locked(g, td);
        if climb_only && !climbing {
            return false;
        }
        let had_hard_brake = (now - g.last_hard_brake_time) < 2.0;
        let throttle_threshold = if had_hard_brake { 0.50 } else { 0.60 };
        if td.throttle() < throttle_threshold || td.gear <= 2 {
            return false;
        }

        let peak_torque = g.power_curve.peak_torque_rpm(td.car_key());
        let mut threshold = peak_torque.map(|pt| pt - 0.10).unwrap_or(0.55);
        if climbing {
            threshold += 0.08;
        }
        if td.rpm_pct() >= threshold {
            return false;
        }

        let down_gear = td.gear - 1;
        if let Some(r_down) = g
            .calibrator
            .get_ratios(td.car_key())
            .and_then(|m| m.get(&down_gear).copied())
        {
            if td.engine_max_rpm > 0.0 {
                let pct_in_target = r_down * td.speed_kmh() / td.engine_max_rpm as f64;
                let up_fallback = self.config.get_i64("race_up_wot", 94) as f64 / 100.0;
                let up_pct = g.power_curve.optimal_upshift_rpm(td, up_fallback, 0.03);
                if pct_in_target >= up_pct - 0.08 {
                    return false;
                }
            }
        }

        let sub = if climbing { "climb" } else { "out of band" };
        if !self.shift_down_locked(g, td, 400, "BAND DOWN", sub, None) {
            return false;
        }
        g.no_upshift_until = now + 0.8;
        true
    }

    fn track_upshift_in_band_locked(
        &self,
        g: &mut TcuInner,
        td: &Telemetry,
        now: f64,
        offset: f64,
        min_throttle: f64,
        downshift_lock_s: f64,
    ) -> bool {
        if td.throttle() < min_throttle
            || td.brake() > 0.05
            || now < g.no_upshift_until
            || self.turbo_lag_block_upshift_locked(g, td)
            || td.speed_kmh() <= Cfg::MIN_SPEED_KMH
        {
            return false;
        }

        let fallback = self.config.get_i64("race_up_wot", 94) as f64 / 100.0;
        let mut target_pct = fallback.max(g.power_curve.optimal_upshift_rpm(td, fallback, offset));
        let pre_limiter_pct = Self::pre_limiter_ceiling_pct_locked(g, td);

        let mut sub = "in band";
        let use_crossover = self.config.get_bool("feat_crossover_upshift", true);
        if use_crossover {
            let ratios = g
                .calibrator
                .get_ratios(td.car_key())
                .cloned()
                .unwrap_or_default();
            if let Some(decision) = g.power_curve.crossover_upshift_ok(td, &ratios, 0.30, 0.02) {
                if td.rpm_pct() >= pre_limiter_pct {
                    sub = if pre_limiter_pct < Cfg::UPSHIFT_LIMITER_CEIL {
                        "pre-limiter"
                    } else {
                        "limiter"
                    };
                } else if td.rpm_pct() < target_pct - Cfg::CROSSOVER_EARLY_BAND {
                    return false;
                } else if !decision {
                    return false;
                } else {
                    sub = "crossover";
                }
                return self.shift_up_locked(g, td, 300, "UPSHIFT", sub, downshift_lock_s);
            }
        }

        if use_crossover && !g.power_curve.is_crossover_mature(td.car_key()) {
            target_pct = target_pct.max(Cfg::CROSSOVER_MATURE_MAX_R);
        }
        let mut capped_by_pre_limiter = false;
        if use_crossover {
            capped_by_pre_limiter = pre_limiter_pct < target_pct;
            target_pct = target_pct.min(pre_limiter_pct);
        }
        if td.rpm_pct() < target_pct {
            return false;
        }
        if capped_by_pre_limiter {
            sub = "pre-limiter";
        }
        self.shift_up_locked(g, td, 300, "UPSHIFT", sub, downshift_lock_s)
    }

    fn should_engine_brake_locked(&self, g: &TcuInner, td: &Telemetry) -> bool {
        if !self.config.get_bool("feat_engine_brake", true)
            || td.throttle() > 0.05
            || td.brake() > 0.05
            || td.gear <= 2
            || td.speed_kmh() < 40.0
            || g.speed_history.len() < 15
        {
            return false;
        }
        let old_speed = g.speed_history.iter().take(5).sum::<f64>() / 5.0;
        let len = g.speed_history.len();
        let new_speed = g.speed_history.iter().skip(len - 5).sum::<f64>() / 5.0;
        (new_speed - old_speed) > 2.0
    }

    fn on_climb_locked(g: &TcuInner, td: &Telemetry) -> bool {
        if td.throttle() < 0.30 || td.brake() > 0.05 || td.gear <= 1 || g.speed_history.len() < 15
        {
            return false;
        }
        let old_speed = g.speed_history.iter().take(5).sum::<f64>() / 5.0;
        let len = g.speed_history.len();
        let new_speed = g.speed_history.iter().skip(len - 5).sum::<f64>() / 5.0;
        (new_speed - old_speed) < -0.5
    }

    fn min_sensible_speed_for_gear_locked(g: &TcuInner, td: &Telemetry) -> f64 {
        if let Some(ratio) = g
            .calibrator
            .get_ratios(td.car_key())
            .and_then(|m| m.get(&td.gear).copied())
        {
            if ratio > 0.0 {
                return (td.engine_max_rpm as f64 * 0.25) / ratio;
            }
        }
        if td.gear <= 1 {
            0.0
        } else {
            ((td.gear as i32 - 2) * 20 + 15).max(0) as f64
        }
    }

    fn turbo_lag_block_upshift_locked(&self, g: &TcuInner, td: &Telemetry) -> bool {
        if !self.config.get_bool("feat_turbo_compensate", true) {
            return false;
        }
        if td.boost_raw < 0.3 || td.throttle() < 0.50 || td.rpm_pct() > 0.85 {
            return false;
        }
        g.turbo_bar < (td.boost_raw as f64 * 0.7)
    }

    fn update_turbo_locked(g: &mut TcuInner, td: &Telemetry, dt: f64) {
        let target = if td.boost_raw > 0.01 && td.boost_raw < 5.0 {
            (td.boost_raw as f64).min(1.8)
        } else {
            td.throttle() * td.rpm_pct() * 1.8
        };
        if target > g.turbo_bar {
            g.turbo_bar += 3.5 * dt * (target - g.turbo_bar);
        } else {
            g.turbo_bar -= 4.2 * dt * (g.turbo_bar - target);
        }
        g.turbo_bar = g.turbo_bar.clamp(0.0, 1.8);
    }

    fn update_attitude_locked(g: &mut TcuInner, td: &Telemetry) {
        let speed = td.speed_effective_ms();
        if speed < 5.0 {
            g.attitude = "NEUTRAL".to_string();
            g.attitude_sub = "low speed".to_string();
            g.grip_usage = 0.0;
            return;
        }
        let lat_g = g.g_lat.abs();
        g.grip_usage = (lat_g / 1.2).min(1.0);
        let yaw_abs = td.ang_vel_z.abs() as f64;
        if lat_g < 0.3 && yaw_abs < 0.1 {
            g.attitude = "NEUTRAL".to_string();
            g.attitude_sub = "straight or gentle".to_string();
        } else if lat_g > 1.0 && yaw_abs > 0.5 {
            g.attitude = "OVER".to_string();
            g.attitude_sub = "oversteering".to_string();
        } else if lat_g > 0.6 && yaw_abs < 0.2 {
            g.attitude = "UNDER".to_string();
            g.attitude_sub = "understeering".to_string();
        } else {
            g.attitude = "NEUTRAL".to_string();
            g.attitude_sub = "grip ok".to_string();
        }
    }

    fn compute_shift_advisor_locked(&self, g: &mut TcuInner, td: &Telemetry) {
        let thr = td.throttle();
        let base_mode = self
            .mode_state
            .lock()
            .expect("mode_state poisoned")
            .last_auto_mode;
        let up_pct = match base_mode {
            Mode::Race => g.power_curve.optimal_upshift_rpm(
                td,
                self.config.get_i64("race_up_wot", 94) as f64 / 100.0,
                0.03,
            ),
            Mode::Offroad => g.power_curve.optimal_upshift_rpm(
                td,
                self.config.get_i64("offroad_up_wot", 90) as f64 / 100.0,
                0.07,
            ),
            Mode::Drift => self.config.get_i64("drift_up", 92) as f64 / 100.0,
            _ => Self::curve(
                thr,
                self.config.get_i64("comfort_up_idle", 40) as f64 / 100.0,
                self.config.get_i64("comfort_up_mid", 58) as f64 / 100.0,
                self.config.get_i64("comfort_up_wot", 82) as f64 / 100.0,
            ),
        };

        if td.rpm_pct() >= up_pct && td.speed_kmh() > Cfg::MIN_SPEED_KMH {
            g.shift_hint = format!("↑ UP to {}", td.gear + 1);
            g.shift_advice = "up".to_string();
        } else if td.rpm_pct() < 0.30 && td.gear > 2 && thr > 0.30 {
            g.shift_hint = format!("↓ DOWN to {}", td.gear - 1);
            g.shift_advice = "down".to_string();
        } else if td.brake() > 0.50 && td.rpm_pct() < 0.40 && td.gear > 1 {
            g.shift_hint = format!("↓ DOWN to {} (brake)", td.gear - 1);
            g.shift_advice = "down".to_string();
        } else {
            g.shift_hint.clear();
            g.shift_advice.clear();
        }
    }

    fn launch_control_locked(g: &mut TcuInner, td: &Telemetry, now: f64) -> bool {
        let is_stationary = td.speed_effective_ms() < 3.0;
        if is_stationary && td.gear == 1 && td.brake() > 0.30 && td.throttle() > 0.70 {
            if !g.launch_armed {
                g.launch_armed = true;
                g.no_upshift_until = now + 999.0;
            }
            g.tcu_state = "LAUNCH ARMED".to_string();
            g.tcu_state_sub = "release brake — hold throttle".to_string();
            return true;
        }
        if g.launch_armed && is_stationary && td.brake() < 0.10 && td.throttle() > 0.70 {
            g.launch_armed = false;
            g.no_upshift_until = 0.0;
            g.tcu_state = "LAUNCHING !".to_string();
            g.tcu_state_sub = "full send".to_string();
            g.lock_until = now + 0.3;
            return true;
        }
        if g.launch_armed && (td.throttle() < 0.40 || td.speed_kmh() > 5.0) {
            g.launch_armed = false;
            g.no_upshift_until = 0.0;
        }
        false
    }

    fn blocked_by_transient_locked(&self, g: &TcuInner) -> Option<&'static str> {
        if self.config.get_bool("feat_airtime_lock", true) && g.airtime.is_airborne() {
            return Some("AIRBORNE");
        }
        if self.config.get_bool("feat_transient_lock", true) && g.yaw_transient.is_blocking() {
            return Some("CORRECTING");
        }
        None
    }

    fn target_gear_for_braking_locked(
        g: &mut TcuInner,
        td: &Telemetry,
        speed_override: Option<f64>,
    ) -> Option<u8> {
        let car_ratios = g.calibrator.get_ratios(td.car_key())?.clone();
        if car_ratios.is_empty() {
            return None;
        }
        let speed = speed_override.unwrap_or_else(|| td.speed_kmh());
        if speed < 10.0 {
            return Some(1);
        }
        let peak_torque = g.power_curve.peak_torque_rpm(td.car_key());
        let peak_power = g.power_curve.peak_power_rpm(td.car_key());
        let target_rpm = match (peak_torque, peak_power) {
            (Some(pt), Some(pp)) => {
                let pp = pp.max(pt);
                let target_pct = pt + (pp - pt) * 0.6;
                td.engine_max_rpm as f64 * target_pct
            }
            _ => td.engine_max_rpm as f64 * 0.70,
        };

        let mut best_gear = td.gear;
        let mut best_diff = f64::INFINITY;
        for (&gear, &ratio) in &car_ratios {
            if !(1..=10).contains(&gear) {
                continue;
            }
            let rpm_at_gear = ratio * speed;
            if rpm_at_gear > td.engine_max_rpm as f64 * 0.95 {
                continue;
            }
            let diff = (rpm_at_gear - target_rpm).abs();
            if diff < best_diff {
                best_diff = diff;
                best_gear = gear;
            }
        }
        Some(best_gear.min(td.gear))
    }

    fn target_gear_for_power_locked(g: &mut TcuInner, td: &Telemetry) -> Option<u8> {
        let car_ratios = g.calibrator.get_ratios(td.car_key())?.clone();
        if car_ratios.is_empty() {
            return None;
        }
        let speed = td.speed_kmh();
        if speed < 10.0 {
            return None;
        }
        let peak_torque = g.power_curve.peak_torque_rpm(td.car_key());
        let peak_power = g.power_curve.peak_power_rpm(td.car_key());
        let target_pct = match (peak_torque, peak_power) {
            (Some(pt), Some(pp)) => {
                let pp = pp.max(pt);
                pt + (pp - pt) * 0.45
            }
            _ => 0.72,
        };
        let target_rpm = td.engine_max_rpm as f64 * target_pct;
        let rev_ceiling = td.engine_max_rpm as f64 * Cfg::OVER_REV_LIMIT.min(0.98);

        let mut best_gear = td.gear;
        let mut best_diff = f64::INFINITY;
        for (&gear, &ratio) in &car_ratios {
            if gear < 1 || gear >= td.gear {
                continue;
            }
            let rpm_at_gear = ratio * speed;
            if rpm_at_gear > rev_ceiling {
                continue;
            }
            let diff = (rpm_at_gear - target_rpm).abs();
            if diff < best_diff {
                best_diff = diff;
                best_gear = gear;
            }
        }
        if best_gear < td.gear {
            Some(best_gear)
        } else {
            None
        }
    }

    fn track_power_demand_downshift_locked(
        &self,
        g: &mut TcuInner,
        td: &Telemetry,
        now: f64,
        min_throttle: f64,
        target_floor: f64,
    ) -> bool {
        if td.gear <= 2 || td.brake() >= 0.08 || td.speed_kmh() <= 25.0 {
            return false;
        }
        let mut thr_gate = min_throttle;
        if (now - g.last_hard_brake_time) < 2.0 {
            thr_gate = thr_gate.min(0.45);
        }
        if td.throttle() < thr_gate {
            return false;
        }
        let threshold = match g.power_curve.peak_torque_rpm(td.car_key()) {
            Some(pt) => (pt - 0.05).max(0.58),
            None => target_floor,
        };
        if td.rpm_pct() >= threshold {
            return false;
        }
        let Some(target) = Self::target_gear_for_power_locked(g, td) else {
            return false;
        };

        if let Some(r_tgt) = g
            .calibrator
            .get_ratios(td.car_key())
            .and_then(|m| m.get(&target).copied())
        {
            if td.engine_max_rpm > 0.0 {
                let pct_in_target = (r_tgt * td.speed_kmh()) / td.engine_max_rpm as f64;
                let up_fallback = self.config.get_i64("race_up_wot", 94) as f64 / 100.0;
                let up_pct = g.power_curve.optimal_upshift_rpm(td, up_fallback, 0.03);
                if pct_in_target >= up_pct - 0.08 {
                    return false;
                }
            }
        }

        if target <= td.gear.saturating_sub(2) && td.gear >= 4 {
            if self.shift_down_double_locked(g, td, 320, target.max(td.gear - 2)) {
                g.no_upshift_until = now + 0.5;
                return true;
            }
            return false;
        }

        let sub = if target < td.gear - 1 {
            format!("→{target}")
        } else {
            "demand power".to_string()
        };
        if !self.shift_down_locked(g, td, 320, "RACE POWER DOWN", &sub, Some(0.32)) {
            return false;
        }
        g.no_upshift_until = now + 0.4;
        true
    }

    fn landing_recovery_downshift_locked(
        &self,
        g: &mut TcuInner,
        td: &Telemetry,
        now: f64,
    ) -> bool {
        if td.gear <= 1 || td.speed_kmh() <= 20.0 {
            return false;
        }
        let ramping = Self::throttle_ramp_up_locked(g) > 0.30;
        if td.throttle() <= 0.35 && !ramping {
            return false;
        }
        let target_floor = match g.power_curve.peak_torque_rpm(td.car_key()) {
            Some(pt) => (pt - 0.03).max(0.55),
            None => 0.62,
        };
        if td.rpm_pct() >= target_floor {
            return false;
        }
        if td.brake() > 0.25 {
            return self.track_brake_down_locked(g, td, now, 0.20, 260);
        }
        let target = Self::target_gear_for_power_locked(g, td);
        let sub = match target {
            Some(t) if t < td.gear => format!("→{t}"),
            _ => "recover".to_string(),
        };
        self.shift_down_locked(g, td, 280, "LANDING DOWN", &sub, Some(0.30))
    }

    fn track_coast_downshift_locked(
        &self,
        g: &mut TcuInner,
        td: &Telemetry,
        now: f64,
        coast_rpm: f64,
    ) -> bool {
        if td.gear <= 1
            || td.speed_kmh() <= Cfg::MIN_SPEED_KMH
            || td.throttle() > 0.05
            || td.brake() > 0.05
            || td.rpm_pct() >= coast_rpm
        {
            return false;
        }
        if !self.shift_down_locked(g, td, 400, "COAST DOWN", "engine brake", None) {
            return false;
        }
        g.no_upshift_until = now + 0.3;
        true
    }

    fn is_spinning_not_traction_locked(g: &TcuInner, td: &Telemetry) -> bool {
        if td.rear_slip() < 1.2 || td.rpm_pct() < 0.65 || g.speed_history.len() < 10 {
            return false;
        }
        let len = g.speed_history.len();
        let start = len - 10;
        let old = g.speed_history.iter().skip(start).take(3).sum::<f64>() / 3.0;
        let new = g.speed_history.iter().skip(len - 3).sum::<f64>() / 3.0;
        (new - old) < 0.5
    }

    fn mode_comfort_locked(&self, g: &mut TcuInner, td: &Telemetry, now: f64) {
        let thr = td.throttle();
        let sporty = self.config.get_bool("feat_drive_style", true)
            && matches!(g.drive_style.regime(), "ADAPTIVE" | "SPORT");
        let brake_thr =
            (self.config.get_i64("brake_thr", 35) as f64 / 100.0) * if sporty { 0.9 } else { 1.0 };
        let kd_pedal = self.config.get_i64("kickdown_pedal", 78) as f64 / 100.0;
        let kd_rpm = self.config.get_i64("kickdown_rpm", 50) as f64 / 100.0;
        let coast_rpm = self.config.get_i64("coast_down_rpm", 28) as f64 / 100.0;

        if (td.current_rpm as f64) < Cfg::ANTI_STALL_RPM
            && td.gear > 1
            && thr < 0.10
            && td.speed_kmh() < 20.0
        {
            self.shift_down_locked(g, td, 350, "ANTI-STALL", "engine save", None);
            return;
        }

        if sporty {
            if let Some(blocker) = self.blocked_by_transient_locked(g) {
                g.tcu_state = blocker.to_string();
                g.tcu_state_sub = "adaptive — hold".to_string();
                return;
            }
        }

        let brake_spd = if sporty { 30.0 } else { 35.0 };
        if self.should_brake_downshift_locked(g, td, brake_thr)
            && td.gear > 1
            && td.speed_kmh() > brake_spd
        {
            let sub = if sporty {
                ""
            } else if self.config.get_bool("feat_brake_curve", true) {
                "panic brake"
            } else {
                ""
            };
            self.shift_down_locked(
                g,
                td,
                if sporty { 280 } else { 300 },
                "BRAKE DOWN",
                sub,
                None,
            );
            g.no_upshift_until = now + if sporty { 0.8 } else { 1.0 };
            return;
        }

        let ramp = Self::throttle_ramp_up_locked(g);
        if ramp > (if sporty { 0.40 } else { 0.50 })
            && thr > (if sporty { 0.70 } else { 0.80 })
            && td.rpm_pct() < (if sporty { 0.70 } else { 0.65 })
            && td.gear > (if sporty { 1 } else { 2 })
            && td.speed_kmh() > (if sporty { 30.0 } else { 40.0 })
            && now >= g.no_predictive_until
        {
            self.shift_down_locked(
                g,
                td,
                if sporty { 400 } else { 450 },
                "PREDICTIVE",
                if sporty { "stomp" } else { "hard accel" },
                None,
            );
            g.no_upshift_until = now + if sporty { 1.0 } else { 1.2 };
            return;
        }

        let kd_thr = self.kickdown_pedal_threshold(td, kd_pedal);
        if thr >= kd_thr && td.rpm_pct() < kd_rpm && td.gear > 2 {
            self.shift_down_locked(
                g,
                td,
                500,
                "KICKDOWN",
                if sporty { "" } else { "demand power" },
                None,
            );
            g.no_upshift_until = now + 1.5;
            return;
        }

        if self.wheelspin_upshift_now_locked(g, td) && td.speed_kmh() > 15.0 {
            self.shift_up_locked(g, td, 400, "WHEELSPIN", "traction save", 1.0);
            return;
        }

        if self.should_engine_brake_locked(g, td) {
            self.shift_down_locked(
                g,
                td,
                if sporty { 500 } else { 600 },
                "ENGINE BRAKE",
                "descent",
                None,
            );
            g.no_upshift_until = now + if sporty { 1.5 } else { 2.0 };
            return;
        }

        if thr > 0.20
            && td.brake() < 0.05
            && now >= g.no_upshift_until
            && !self.turbo_lag_block_upshift_locked(g, td)
        {
            let up_pct = if sporty {
                Self::curve(
                    thr,
                    self.config.get_i64("dynamic_up_idle", 42) as f64 / 100.0,
                    self.config.get_i64("dynamic_up_mid", 58) as f64 / 100.0,
                    self.config.get_i64("dynamic_up_wot", 82) as f64 / 100.0,
                )
            } else {
                Self::curve(
                    thr,
                    self.config.get_i64("comfort_up_idle", 40) as f64 / 100.0,
                    self.config.get_i64("comfort_up_mid", 58) as f64 / 100.0,
                    self.config.get_i64("comfort_up_wot", 82) as f64 / 100.0,
                )
            };
            if td.rpm_pct() >= up_pct {
                self.shift_up_locked(
                    g,
                    td,
                    350,
                    "UPSHIFT",
                    if sporty { "cruise" } else { "accelerating" },
                    1.0,
                );
                return;
            }
        }

        if !sporty
            && thr > 0.05
            && thr < 0.55
            && td.brake() < 0.05
            && td.gear >= 3
            && Self::speed_stable_locked(g, 3.0)
            && td.rpm_pct() > 0.30
            && td.ang_vel_z.abs() < 0.15
        {
            self.shift_up_locked(g, td, 2500, "CRUISE EFF", "saving fuel", 1.0);
            return;
        }

        if !sporty
            && thr < 0.05
            && td.brake() < 0.05
            && td.rpm_pct() < coast_rpm
            && td.gear > 1
            && td.speed_kmh() > 50.0
            && td.ang_vel_z.abs() < 0.20
        {
            self.shift_down_locked(g, td, 400, "COAST DOWN", "engine brake", None);
            return;
        }

        g.tcu_state = "CRUISING".to_string();
        g.tcu_state_sub = if sporty { "adaptive" } else { "" }.to_string();
    }

    fn mode_race_locked(&self, g: &mut TcuInner, td: &Telemetry, now: f64) {
        let thr = td.throttle();
        let brake_thr = (self.config.get_i64("brake_thr", 35) as f64 / 100.0) * 0.6;

        if (td.current_rpm as f64) < Cfg::ANTI_STALL_RPM
            && td.gear > 1
            && thr < 0.10
            && td.speed_kmh() < 20.0
        {
            self.shift_down_locked(g, td, 350, "ANTI-STALL", "engine save", None);
            return;
        }

        if let Some(blocker) = self.blocked_by_transient_locked(g) {
            g.tcu_state = blocker.to_string();
            g.tcu_state_sub = "holding decisions".to_string();
            return;
        }

        if g.landing_recovery_until > now {
            g.tcu_state = "LANDING".to_string();
            g.tcu_state_sub = "recovering power".to_string();
            if self.landing_recovery_downshift_locked(g, td, now) {
                return;
            }
        }

        if self.track_brake_down_locked(g, td, now, brake_thr, 250) {
            return;
        }

        let power_thr = self.config.get_i64("race_power_thr", 68) as f64 / 100.0;
        let power_floor = self.config.get_i64("race_power_floor", 60) as f64 / 100.0;
        if self.track_power_demand_downshift_locked(g, td, now, power_thr, power_floor) {
            return;
        }

        let coast_rpm = self.config.get_i64("race_coast_rpm", 30) as f64 / 100.0;
        if self.track_coast_downshift_locked(g, td, now, coast_rpm) {
            return;
        }

        if self.wheelspin_upshift_now_locked(g, td) && td.speed_kmh() > 15.0 {
            self.shift_up_locked(g, td, 400, "WHEELSPIN", "traction save", 0.5);
            return;
        }

        if self.track_out_of_band_kickdown_locked(g, td, now, true) {
            return;
        }

        let cruise_quiet = self.config.get_bool("feat_drive_style", true)
            && g.drive_style.regime() == "CRUISE";
        let up_offset = if cruise_quiet { 0.0 } else { 0.03 };
        if self.track_upshift_in_band_locked(g, td, now, up_offset, 0.05, 0.5) {
            return;
        }

        g.tcu_state = "RACE".to_string();
        g.tcu_state_sub = if cruise_quiet { "cruise" } else { "in band" }.to_string();
    }

    fn mode_drift_locked(&self, g: &mut TcuInner, td: &Telemetry, _now: f64) {
        if td.speed_kmh() < 30.0 {
            g.tcu_state = "DRIFT".to_string();
            g.tcu_state_sub = "low speed".to_string();
            return;
        }
        if td.rpm_pct() < 0.20 && td.gear > 1 {
            self.shift_down_locked(g, td, 350, "DRIFT HOLD", "save engine", None);
            return;
        }
        let drift_down = self.config.get_i64("drift_down", 65) as f64 / 100.0;
        if td.rpm_pct() < drift_down && td.gear > 1 {
            self.shift_down_locked(g, td, 300, "DRIFT HOLD", "rpm low", None);
            return;
        }
        let drift_up = self.config.get_i64("drift_up", 92) as f64 / 100.0;
        if td.rpm_pct() >= drift_up {
            self.shift_up_locked(g, td, 300, "DRIFT HOLD", "limiter", 1.0);
            return;
        }
        g.tcu_state = "DRIFT HOLD".to_string();
        g.tcu_state_sub = "in power band".to_string();
    }

    fn mode_offroad_locked(&self, g: &mut TcuInner, td: &Telemetry, now: f64) {
        let thr = td.throttle();
        let brake_thr = self.config.get_i64("brake_thr", 35) as f64 / 100.0;

        if (td.current_rpm as f64) < Cfg::ANTI_STALL_RPM * 1.2
            && td.gear > 1
            && thr < 0.10
            && td.speed_kmh() < 25.0
        {
            self.shift_down_locked(g, td, 400, "ANTI-STALL", "save engine", None);
            return;
        }

        if let Some(blocker) = self.blocked_by_transient_locked(g) {
            g.tcu_state = blocker.to_string();
            g.tcu_state_sub = "offroad — hold".to_string();
            return;
        }

        if g.landing_recovery_until > now {
            g.tcu_state = "LANDING".to_string();
            g.tcu_state_sub = "recovering power".to_string();
            if self.landing_recovery_downshift_locked(g, td, now) {
                return;
            }
        }

        if self.track_brake_down_locked(g, td, now, brake_thr, 300) {
            return;
        }

        if self.wheelspin_upshift_now_locked(g, td)
            && td.speed_kmh() > 15.0
            && !Self::is_spinning_not_traction_locked(g, td)
        {
            self.shift_up_locked(g, td, 400, "WHEELSPIN", "lose grip", 1.0);
            return;
        }

        let down_rpm = self.config.get_i64("offroad_down_rpm", 55) as f64 / 100.0;
        if thr >= 0.40 && td.rpm_pct() < down_rpm && td.gear > 1 && td.speed_kmh() > 8.0 {
            self.shift_down_locked(g, td, 450, "TORQUE DOWN", "climbing", None);
            g.no_upshift_until = now + 1.5;
            return;
        }

        let coast_rpm = self.config.get_i64("offroad_coast_rpm", 32) as f64 / 100.0;
        if self.track_coast_downshift_locked(g, td, now, coast_rpm) {
            return;
        }

        if self.track_out_of_band_kickdown_locked(g, td, now, false) {
            return;
        }

        if self.track_upshift_in_band_locked(g, td, now, 0.07, 0.20, 1.0) {
            return;
        }

        g.tcu_state = "OFFROAD".to_string();
        g.tcu_state_sub = "torque ready".to_string();
    }

    pub fn trigger_fusion_snapshot(&self, reason: &str) {
        if self.config.get_bool("feat_fusion_logger", false) {
            self.fusion_logger.trigger_snapshot(reason, None);
        }
    }

    pub fn dump_fusion_snapshot(&self, reason: &str) -> Option<String> {
        self.fusion_logger.dump_snapshot(reason)
    }

    // -- Inspection & deterministic testing APIs --------------------------------

    pub fn set_current_car_key(&self, ck: CarKey) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.current_car_key = Some(ck);
    }

    pub fn current_car_key(&self) -> Option<CarKey> {
        self.inner.lock().expect("TCU inner poisoned").current_car_key
    }

    pub fn tcu_state(&self) -> String {
        self.inner.lock().expect("TCU inner poisoned").tcu_state.clone()
    }

    pub fn tcu_state_sub(&self) -> String {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .tcu_state_sub
            .clone()
    }

    pub fn seed_ratios(&self, ck: CarKey, ratios: &[(u8, f64)], counts: &[(u8, usize)]) {
        let mut r_map = Map::new();
        for &(gear, val) in ratios {
            r_map.insert(gear.to_string(), json!(val));
        }
        let mut c_map = Map::new();
        for &(gear, cnt) in counts {
            c_map.insert(gear.to_string(), json!(cnt));
        }
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.calibrator.load(ck, &r_map, &c_map);
    }

    pub fn seed_power_curve_sample(&self, td: &Telemetry) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.power_curve.observe(td);
    }

    pub fn seed_rev_limiter(&self, ck: CarKey, redline: f64) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.rev_limiter.load(ck, redline);
    }

    pub fn observe_rev_limiter(&self, td: &Telemetry, last_downshift_time: f64, now: f64) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.rev_limiter.observe(td, last_downshift_time, now);
    }

    pub fn rev_limiter_dump(&self, ck: CarKey) -> Option<f64> {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .rev_limiter
            .dump(ck)
    }

    pub fn set_rpm_rate(&self, gear: i32, last: f64, ema: f64) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.rpm_rate_gear = gear;
        g.rpm_rate_last = last;
        g.rpm_rate_ema = ema;
    }

    pub fn rpm_rate_state(&self) -> (i32, f64) {
        let g = self.inner.lock().expect("TCU inner poisoned");
        (g.rpm_rate_gear, g.rpm_rate_ema)
    }

    pub fn update_rpm_rise_rate(&self, td: &Telemetry, dt: f64) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        self.update_rpm_rise_rate_locked(&mut g, td, dt);
    }

    pub fn pre_limiter_ceiling_pct(&self, td: &Telemetry) -> f64 {
        let g = self.inner.lock().expect("TCU inner poisoned");
        Self::pre_limiter_ceiling_pct_locked(&g, td)
    }

    pub fn learn_status(&self, td: &Telemetry) -> (usize, usize, f64, bool) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        Self::learn_status_locked(&mut g, td)
    }

    pub fn set_max_gear_seen(&self, ck: CarKey, gear: u8) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.max_gear_seen.insert(ck, gear);
    }

    pub fn max_gear_seen(&self, ck: CarKey) -> u8 {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .max_gear_seen
            .get(&ck)
            .copied()
            .unwrap_or(0)
    }

    pub fn set_gear_plateau_s(&self, ck: CarKey, secs: f64) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.gear_plateau_s.insert(ck, secs);
    }

    pub fn gear_plateau_s(&self, ck: CarKey) -> f64 {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .gear_plateau_s
            .get(&ck)
            .copied()
            .unwrap_or(0.0)
    }

    pub fn set_upshift_cap(&self, ck: CarKey, cap: u8) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.upshift_cap_by_key.insert(ck, cap);
    }

    pub fn upshift_cap(&self, ck: CarKey) -> u8 {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .upshift_cap_by_key
            .get(&ck)
            .copied()
            .unwrap_or(10)
    }

    pub fn cap_confirm(&self, ck: CarKey) -> usize {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .cap_confirm
            .get(&ck)
            .copied()
            .unwrap_or(0)
    }

    pub fn set_pending_upshift(&self, from: Option<u8>, until: f64) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.pending_upshift_from = from;
        g.pending_upshift_until = until;
    }

    pub fn pending_upshift(&self) -> (Option<u8>, f64) {
        let g = self.inner.lock().expect("TCU inner poisoned");
        (g.pending_upshift_from, g.pending_upshift_until)
    }

    pub fn no_upshift_until(&self) -> f64 {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .no_upshift_until
    }

    pub fn set_prev_gear(&self, gear: i32) {
        self.inner.lock().expect("TCU inner poisoned").prev_gear = gear;
    }

    pub fn set_locks(&self, lock_until: f64, no_downshift_until: f64) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.lock_until = lock_until;
        g.no_downshift_until = no_downshift_until;
    }

    pub fn resolve_pending_upshift(&self, td: &Telemetry, now: f64) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        Self::resolve_pending_upshift_locked(&mut g, td, now);
    }

    pub fn maybe_retry_upshift_cap(&self, td: &Telemetry, now: f64) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        Self::maybe_retry_upshift_cap_locked(&mut g, td, now);
    }

    pub fn shift_up(&self, td: &Telemetry, lock_ms: i64, state: &str) -> bool {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        self.shift_up_locked(&mut g, td, lock_ms, state, "", 1.0)
    }

    pub fn shift_down(&self, td: &Telemetry, lock_ms: i64, state: &str) -> bool {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        self.shift_down_locked(&mut g, td, lock_ms, state, "", None)
    }

    pub fn track_upshift_in_band(&self, td: &Telemetry, now: f64, offset: f64) -> bool {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        self.track_upshift_in_band_locked(&mut g, td, now, offset, 0.05, 1.0)
    }

    pub fn shift_to(&self, from_gear: u8, target_gear: u8) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        self.shift_to_locked(&mut g, from_gear, target_gear);
    }

    pub fn detect_transmission_frame(&self, td: &Telemetry) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        self.detect_transmission_frame_locked(&mut g, td);
    }

    pub fn set_detect_deadline(&self, deadline: f64) {
        self.inner.lock().expect("TCU inner poisoned").detect_deadline = deadline;
    }

    pub fn detect_active(&self) -> Option<CarKey> {
        self.inner.lock().expect("TCU inner poisoned").detect_active
    }

    pub fn set_racing_transmission(&self, ck: CarKey, val: bool) {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .racing_transmission
            .insert(ck, val);
    }

    pub fn racing_transmission(&self, ck: CarKey) -> Option<bool> {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .racing_transmission
            .get(&ck)
            .copied()
    }

    pub fn set_profile_entry(&self, ck: CarKey, entry: Map<String, Value>) {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .profiles
            .set(ck, entry);
    }

    pub fn get_profile_entry(&self, ck: CarKey) -> Option<Map<String, Value>> {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .profiles
            .get(ck)
            .cloned()
    }

    pub fn set_baseline_ratios(&self, ck: CarKey, ratios: HashMap<u8, f64>) {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .profile_baseline_ratios
            .insert(ck, ratios);
    }

    pub fn has_baseline_ratios(&self, ck: CarKey) -> bool {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .profile_baseline_ratios
            .contains_key(&ck)
    }

    pub fn set_tune_id_for_base(&self, base: CarKeyBase, tune_id: i64) {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .tune_id_by_base
            .insert(base, tune_id);
    }

    pub fn tune_id_for_base(&self, base: CarKeyBase) -> Option<i64> {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .tune_id_by_base
            .get(&base)
            .copied()
    }

    pub fn set_signature_for_key(&self, ck: CarKey, sig: i64) {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .signature_by_key
            .insert(ck, sig);
    }

    pub fn check_tune_ratio_drift(&self, td: &mut Telemetry) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        self.check_tune_ratio_drift_locked(&mut g, td);
    }

    pub fn push_speed_history(&self, speeds: &[f64]) {
        let mut g = self.inner.lock().expect("TCU inner poisoned");
        g.speed_history.clear();
        for &s in speeds {
            push_bounded(&mut g.speed_history, 20, s);
        }
    }

    pub fn just_impacted(&self) -> bool {
        let g = self.inner.lock().expect("TCU inner poisoned");
        Self::just_impacted_locked(&g)
    }

    pub fn is_airborne(&self) -> bool {
        self.inner
            .lock()
            .expect("TCU inner poisoned")
            .airtime
            .is_airborne()
    }

    pub fn set_paddle_held(&self, down: bool, up: bool) {
        self.down_held.store(down, Ordering::Release);
        self.up_held.store(up, Ordering::Release);
    }
}
