use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use libloading::Library;

use crate::config::store::ConfigStore;
use crate::input::interface::OutputInterface;
use crate::input::win_keyboard::{KeyInjector, WinKeyInjector};

/// Matches `pyvjoy/_sdk.py` `_JOYSTICK_POSITION_V2`.
#[repr(C)]
#[derive(Debug, Clone)]
pub struct JoystickPositionV2 {
    pub b_device: u8,
    pub w_throttle: i32,
    pub w_rudder: i32,
    pub w_aileron: i32,
    pub w_axis_x: i32,
    pub w_axis_y: i32,
    pub w_axis_z: i32,
    pub w_axis_x_rot: i32,
    pub w_axis_y_rot: i32,
    pub w_axis_z_rot: i32,
    pub w_slider: i32,
    pub w_dial: i32,
    pub w_wheel: i32,
    pub w_axis_vx: i32,
    pub w_axis_vy: i32,
    pub w_axis_vz: i32,
    pub w_axis_vbrx: i32,
    pub w_axis_vrby: i32,
    pub w_axis_vrbz: i32,
    pub l_buttons: i32,
    pub b_hats: u32,
    pub b_hats_ex1: u32,
    pub b_hats_ex2: u32,
    pub b_hats_ex3: u32,
    pub l_buttons_ex1: i32,
    pub l_buttons_ex2: i32,
    pub l_buttons_ex3: i32,
}

impl JoystickPositionV2 {
    pub fn new(rid: u32) -> Self {
        Self {
            b_device: rid as u8,
            w_throttle: 0,
            w_rudder: 0,
            w_aileron: 0,
            w_axis_x: 0,
            w_axis_y: 0,
            w_axis_z: 0,
            w_axis_x_rot: 0,
            w_axis_y_rot: 0,
            w_axis_z_rot: 0,
            w_slider: 0,
            w_dial: 0,
            w_wheel: 0,
            w_axis_vx: 0,
            w_axis_vy: 0,
            w_axis_vz: 0,
            w_axis_vbrx: 0,
            w_axis_vrby: 0,
            w_axis_vrbz: 0,
            l_buttons: 0,
            b_hats: u32::MAX, // -1 in DWORD
            b_hats_ex1: 0,
            b_hats_ex2: 0,
            b_hats_ex3: 0,
            l_buttons_ex1: 0,
            l_buttons_ex2: 0,
            l_buttons_ex3: 0,
        }
    }
}

pub trait VJoyBackend: Send + Sync {
    fn reset(&self) -> Result<(), String>;
    fn reset_buttons(&self) -> Result<(), String>;
    fn set_button(&self, button_id: u32, pressed: bool) -> Result<(), String>;
    fn update(&self) -> Result<(), String>;
    fn relinquish(&self);
}

type FnVJoyEnabled = unsafe extern "C" fn() -> i32;
type FnAcquireVJD = unsafe extern "C" fn(u32) -> i32;
type FnRelinquishVJD = unsafe extern "C" fn(u32) -> i32;
type FnResetVJD = unsafe extern "C" fn(u32) -> i32;
type FnResetButtons = unsafe extern "C" fn(u32) -> i32;
type FnSetBtn = unsafe extern "C" fn(i32, u32, u8) -> i32;
type FnUpdateVJD = unsafe extern "C" fn(u32, *const JoystickPositionV2) -> i32;

pub struct DllVJoyDevice {
    rid: u32,
    lib: Library,
    data: Mutex<JoystickPositionV2>,
}

impl DllVJoyDevice {
    fn candidate_dll_paths() -> Vec<PathBuf> {
        let sys_drive = std::env::var("SYSTEMROOT")
            .unwrap_or_else(|_| "C:\\Windows".to_string())
            .chars()
            .take(2)
            .collect::<String>();
        let dll = "vJoyInterface.dll";
        let mut paths = vec![
            PathBuf::from(format!("{sys_drive}\\Program Files\\vJoy\\x64\\{dll}")),
            PathBuf::from(format!("{sys_drive}\\Program Files (x86)\\vJoy\\x64\\{dll}")),
            PathBuf::from(format!("{sys_drive}\\Program Files\\vJoy\\{dll}")),
            PathBuf::from(format!("{sys_drive}\\Program Files (x86)\\vJoy\\{dll}")),
            PathBuf::from(format!("C:\\Program Files\\vJoy\\x64\\{dll}")),
        ];
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                paths.push(dir.join(dll));
            }
        }
        paths
    }

    pub fn open(rid: u32) -> Result<Self, String> {
        let mut loaded_lib: Option<Library> = None;
        for path in Self::candidate_dll_paths() {
            if path.is_file() {
                if let Ok(lib) = unsafe { Library::new(&path) } {
                    loaded_lib = Some(lib);
                    break;
                }
            }
        }
        let lib = loaded_lib.ok_or_else(|| {
            "Unable to load vJoy SDK DLL. Ensure that vJoyInterface.dll is present".to_string()
        })?;

        unsafe {
            let enabled: libloading::Symbol<FnVJoyEnabled> =
                lib.get(b"vJoyEnabled").map_err(|e| e.to_string())?;
            if enabled() == 0 {
                return Err("vJoy driver is not enabled".to_string());
            }
            let acquire: libloading::Symbol<FnAcquireVJD> =
                lib.get(b"AcquireVJD").map_err(|e| e.to_string())?;
            if acquire(rid) == 0 {
                return Err(format!("Failed to acquire vJoy device {rid}"));
            }
        }

        Ok(Self {
            rid,
            lib,
            data: Mutex::new(JoystickPositionV2::new(rid)),
        })
    }
}

impl VJoyBackend for DllVJoyDevice {
    fn reset(&self) -> Result<(), String> {
        let mut d = self.data.lock().expect("vJoy data lock poisoned");
        *d = JoystickPositionV2::new(self.rid);
        unsafe {
            let f: libloading::Symbol<FnResetVJD> =
                self.lib.get(b"ResetVJD").map_err(|e| e.to_string())?;
            f(self.rid);
        }
        Ok(())
    }

    fn reset_buttons(&self) -> Result<(), String> {
        let mut d = self.data.lock().expect("vJoy data lock poisoned");
        d.l_buttons = 0;
        d.l_buttons_ex1 = 0;
        d.l_buttons_ex2 = 0;
        d.l_buttons_ex3 = 0;
        unsafe {
            let f: libloading::Symbol<FnResetButtons> =
                self.lib.get(b"ResetButtons").map_err(|e| e.to_string())?;
            f(self.rid);
        }
        Ok(())
    }

    fn set_button(&self, button_id: u32, pressed: bool) -> Result<(), String> {
        if !(1..=128).contains(&button_id) {
            return Err(format!("invalid vJoy button id: {button_id}"));
        }
        unsafe {
            let f: libloading::Symbol<FnSetBtn> =
                self.lib.get(b"SetBtn").map_err(|e| e.to_string())?;
            let res = f(if pressed { 1 } else { 0 }, self.rid, button_id as u8);
            if res == 0 {
                return Err(format!("SetBtn failed for button {button_id}"));
            }
        }
        Ok(())
    }

    fn update(&self) -> Result<(), String> {
        let d = self.data.lock().expect("vJoy data lock poisoned");
        unsafe {
            let f: libloading::Symbol<FnUpdateVJD> =
                self.lib.get(b"UpdateVJD").map_err(|e| e.to_string())?;
            f(self.rid, &*d as *const JoystickPositionV2);
        }
        Ok(())
    }

    fn relinquish(&self) {
        unsafe {
            if let Ok(f) = self.lib.get::<FnRelinquishVJD>(b"RelinquishVJD") {
                f(self.rid);
            }
        }
    }
}

pub fn parse_button_id(name: &str) -> Option<u32> {
    let upper = name.trim().to_ascii_uppercase();
    let num = upper.strip_prefix('B')?.parse::<u32>().ok()?;
    if (1..=14).contains(&num) {
        Some(num)
    } else {
        None
    }
}

enum VJoyTask {
    Sequential {
        shifts_needed: usize,
        btn_name: String,
        use_clutch: bool,
    },
    Direct {
        btn_name: String,
        use_clutch: bool,
    },
}

struct RelearnBlipState {
    tk: String,
    ck: Option<String>,
    vjoy_clutch: Option<u32>,
}

pub struct VJoyOutput {
    config: Arc<ConfigStore>,
    device: Arc<dyn VJoyBackend>,
    key_injector: Arc<dyn KeyInjector>,
    blip: Mutex<Option<RelearnBlipState>>,
    closed: Arc<AtomicBool>,
    tx: Mutex<Option<Sender<VJoyTask>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl VJoyOutput {
    pub const BUTTON_HOLD_S: f64 = 0.06;

    pub fn new(config: Arc<ConfigStore>) -> Result<Self, String> {
        let device = DllVJoyDevice::open(1).map_err(|e| {
            format!(
                "vJoy driver not found - vJoy output unavailable.\n\
                 \x20 Download the installer: https://github.com/BrunnerInnovation/vJoy/releases\n\
                 \x20 After installing, reboot Windows, then restart Virtual TCU.\n\
                 \x20 (Original error: {e})"
            )
        })?;
        Ok(Self::with_backends(
            config,
            Arc::new(device),
            Arc::new(WinKeyInjector),
        ))
    }

    pub fn with_backends(
        config: Arc<ConfigStore>,
        device: Arc<dyn VJoyBackend>,
        key_injector: Arc<dyn KeyInjector>,
    ) -> Self {
        let _ = device.reset();
        let _ = device.reset_buttons();
        let _ = device.update();

        let (tx, rx) = mpsc::channel::<VJoyTask>();
        let cfg_ref = Arc::clone(&config);
        let dev_ref = Arc::clone(&device);
        let closed = Arc::new(AtomicBool::new(false));
        let closed_worker = Arc::clone(&closed);

        let worker = thread::Builder::new()
            .name("VJoy_Worker".to_string())
            .spawn(move || {
                while let Ok(task) = rx.recv() {
                    if closed_worker.load(Ordering::Acquire) {
                        break;
                    }
                    match task {
                        VJoyTask::Sequential {
                            shifts_needed,
                            btn_name,
                            use_clutch,
                        } => {
                            for i in 0..shifts_needed {
                                Self::press_release(&cfg_ref, &*dev_ref, &btn_name, use_clutch);
                                if i + 1 < shifts_needed {
                                    thread::sleep(Duration::from_millis(60));
                                }
                            }
                        }
                        VJoyTask::Direct {
                            btn_name,
                            use_clutch,
                        } => {
                            Self::press_release(&cfg_ref, &*dev_ref, &btn_name, use_clutch);
                        }
                    }
                }
            })
            .ok();

        Self {
            config,
            device,
            key_injector,
            blip: Mutex::new(None),
            closed,
            tx: Mutex::new(Some(tx)),
            worker: Mutex::new(worker),
        }
    }

    fn key_clutch(&self) -> String {
        self.config
            .get_str("vjoy_clutch_key", "B12")
            .to_ascii_uppercase()
    }

    fn direct_shift(&self) -> bool {
        self.config.get_bool("vjoy_direct_shift", true)
    }

    fn use_clutch(&self) -> bool {
        self.config.get_bool("vjoy_use_clutch", false)
    }

    fn press_release(cfg: &ConfigStore, dev: &dyn VJoyBackend, name: &str, use_clutch_arg: bool) {
        let Some(btn) = parse_button_id(name) else {
            println!("[VJoy] unknown button '{name}' - check config");
            return;
        };
        let clutch_name = cfg.get_str("vjoy_clutch_key", "B12").to_ascii_uppercase();
        let clutch_btn = if use_clutch_arg {
            let b = parse_button_id(&clutch_name);
            if b.is_none() {
                println!("[VJoy] unknown clutch button '{clutch_name}' - shifting without clutch");
            }
            b
        } else {
            None
        };
        let use_clutch = clutch_btn.is_some();
        let direct = cfg.get_bool("vjoy_direct_shift", true);

        let res = (|| -> Result<(), String> {
            if direct {
                dev.reset_buttons()?;
            }
            if let Some(cb) = clutch_btn {
                dev.set_button(cb, true)?;
            }
            dev.set_button(btn, true)?;
            if use_clutch || !direct {
                thread::sleep(Duration::from_secs_f64(Self::BUTTON_HOLD_S));
            }
            if let Some(cb) = clutch_btn {
                dev.set_button(cb, false)?;
            }
            if direct {
                return Ok(());
            }
            dev.set_button(btn, false)?;
            Ok(())
        })();
        if let Err(e) = res {
            println!("[VJoy] input simulation failed: {e}");
        }
    }

    fn queue_shift(&self, from_gear: u8, target_gear: u8, use_clutch: bool) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        if from_gear > 10 || target_gear > 10 {
            println!("[VJoy] invalid gear numbers: from {from_gear} to {target_gear}");
            return;
        }
        if from_gear == target_gear {
            return;
        }
        let task = if !self.direct_shift() {
            let shifts_needed = from_gear.abs_diff(target_gear) as usize;
            let btn_name = if target_gear > from_gear {
                self.key_up()
            } else {
                self.key_down()
            };
            VJoyTask::Sequential {
                shifts_needed,
                btn_name,
                use_clutch,
            }
        } else {
            let btn_name = if target_gear > 0 {
                format!("B{target_gear}")
            } else {
                "B11".to_string()
            };
            VJoyTask::Direct {
                btn_name,
                use_clutch,
            }
        };

        if let Some(tx) = self.tx.lock().expect("tx lock poisoned").as_ref() {
            let _ = tx.send(task);
        }
    }
}

impl OutputInterface for VJoyOutput {
    fn key_up(&self) -> String {
        self.config
            .get_str("vjoy_shift_key_up", "B13")
            .to_ascii_uppercase()
    }

    fn key_down(&self) -> String {
        self.config
            .get_str("vjoy_shift_key_down", "B14")
            .to_ascii_uppercase()
    }

    fn is_self_press(&self, _key: &str) -> bool {
        false
    }

    fn shift_to(&self, from_gear: u8, target_gear: u8) {
        self.queue_shift(from_gear, target_gear, self.use_clutch());
    }

    fn shift_no_clutch(&self, from_gear: u8, target_gear: u8) {
        self.queue_shift(from_gear, target_gear, false);
    }

    fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        drop(self.tx.lock().expect("tx lock poisoned").take());
        if let Some(handle) = self.worker.lock().expect("worker lock poisoned").take() {
            let _ = handle.join();
        }
        self.end_relearn_blip();
        let _ = self.device.reset();
        let _ = self.device.reset_buttons();
        let _ = self.device.update();
        self.device.relinquish();
    }

    fn relearn_blip_supported(&self) -> bool {
        true
    }

    fn begin_relearn_blip(&self, throttle_key: &str, clutch_key: &str) {
        let tk = if throttle_key.is_empty() {
            "w".to_string()
        } else {
            throttle_key.to_ascii_lowercase()
        };
        let mut state = RelearnBlipState {
            tk: tk.clone(),
            ck: None,
            vjoy_clutch: None,
        };
        if self.use_clutch() {
            if let Some(cb) = parse_button_id(&self.key_clutch()) {
                if let Err(e) = self.device.set_button(cb, true) {
                    println!("[VJoy] relearn blip press failed: {e}");
                } else {
                    state.vjoy_clutch = Some(cb);
                }
            }
        } else {
            let ck = if clutch_key.is_empty() {
                "shift".to_string()
            } else {
                clutch_key.to_ascii_lowercase()
            };
            if let Err(e) = self.key_injector.press(&ck) {
                println!("[VJoy] relearn blip press failed: {e}");
            } else {
                state.ck = Some(ck);
            }
        }
        thread::sleep(Duration::from_millis(30));
        if let Err(e) = self.key_injector.press(&tk) {
            println!("[VJoy] relearn blip press failed: {e}");
        }
        *self.blip.lock().expect("blip lock poisoned") = Some(state);
    }

    fn end_relearn_blip(&self) {
        let state = self.blip.lock().expect("blip lock poisoned").take();
        if let Some(b) = state {
            if let Err(e) = self.key_injector.release(&b.tk) {
                println!("[VJoy] relearn blip release failed: {e}");
            }
            if let Some(ck) = b.ck {
                if let Err(e) = self.key_injector.release(&ck) {
                    println!("[VJoy] relearn blip release failed: {e}");
                }
            }
            if let Some(cb) = b.vjoy_clutch {
                if let Err(e) = self.device.set_button(cb, false) {
                    println!("[VJoy] relearn blip release failed: {e}");
                }
            }
        }
    }

    fn effective_mode_name(&self) -> &'static str {
        "vjoy"
    }
}

impl Drop for VJoyOutput {
    fn drop(&mut self) {
        self.shutdown();
    }
}
