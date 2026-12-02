use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::clock::{Clock, SystemClock};
use crate::config::constants::Cfg;
use crate::config::store::ConfigStore;
use crate::input::interface::OutputInterface;
use crate::input::win_keyboard::{KeyInjector, WinKeyInjector};

enum KbTask {
    MultiShift {
        shifts_needed: usize,
        shift_key: String,
        is_downshift: bool,
        use_clutch: bool,
    },
}

pub struct KeyboardOutput {
    config: Arc<ConfigStore>,
    injector: Arc<dyn KeyInjector>,
    clock: Arc<dyn Clock>,
    self_press_until: Arc<Mutex<HashMap<String, f64>>>,
    blip_keys: Mutex<Option<(String, String)>>,
    closed: Arc<AtomicBool>,
    tx: Mutex<Option<Sender<KbTask>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl KeyboardOutput {
    pub const SELF_PRESS_WINDOW_S: f64 = 0.15;

    pub fn new(config: Arc<ConfigStore>) -> Self {
        Self::with_injector(
            config,
            Arc::new(WinKeyInjector),
            Arc::new(SystemClock::new()),
        )
    }

    pub fn with_injector(
        config: Arc<ConfigStore>,
        injector: Arc<dyn KeyInjector>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<KbTask>();
        let cfg_ref = Arc::clone(&config);
        let inj_ref = Arc::clone(&injector);
        let clk_ref = Arc::clone(&clock);
        let self_press_ref = Arc::new(Mutex::new(HashMap::new()));
        let sp_worker = Arc::clone(&self_press_ref);
        let closed = Arc::new(AtomicBool::new(false));
        let closed_worker = Arc::clone(&closed);

        let worker = thread::Builder::new()
            .name("KB_Worker".to_string())
            .spawn(move || {
                while let Ok(task) = rx.recv() {
                    if closed_worker.load(Ordering::Acquire) {
                        break;
                    }
                    match task {
                        KbTask::MultiShift {
                            shifts_needed,
                            shift_key,
                            is_downshift,
                            use_clutch,
                        } => {
                            for i in 0..shifts_needed {
                                if use_clutch {
                                    Self::press_release_with_clutch(
                                        &cfg_ref,
                                        &*inj_ref,
                                        &*clk_ref,
                                        &sp_worker,
                                        &shift_key,
                                        is_downshift,
                                    );
                                } else if is_downshift && cfg_ref.get_bool("feat_rev_blip", false) {
                                    Self::press_release_with_blip(
                                        &cfg_ref,
                                        &*inj_ref,
                                        &*clk_ref,
                                        &sp_worker,
                                        &shift_key,
                                    );
                                } else {
                                    Self::press_release(
                                        &*inj_ref,
                                        &*clk_ref,
                                        &sp_worker,
                                        &shift_key,
                                    );
                                }
                                if i + 1 < shifts_needed {
                                    thread::sleep(Duration::from_millis(60));
                                }
                            }
                        }
                    }
                }
            })
            .ok();

        Self {
            config,
            injector,
            clock,
            self_press_until: self_press_ref,
            blip_keys: Mutex::new(None),
            closed,
            tx: Mutex::new(Some(tx)),
            worker: Mutex::new(worker),
        }
    }

    fn clutch_key(&self) -> String {
        self.config.get_str("clutch_key", "shift").to_ascii_lowercase()
    }

    fn use_clutch(&self) -> bool {
        self.config.get_bool("feat_clutch_assist", false)
    }

    fn set_self_press(map: &Mutex<HashMap<String, f64>>, key: &str, deadline: f64) {
        let mut g = map.lock().expect("self_press lock poisoned");
        g.insert(key.to_ascii_lowercase(), deadline);
    }

    fn press_release(
        inj: &dyn KeyInjector,
        clock: &dyn Clock,
        sp: &Mutex<HashMap<String, f64>>,
        key: &str,
    ) {
        let k = key.to_ascii_lowercase();
        let mut pressed = false;
        Self::set_self_press(sp, &k, clock.now_unix() + Self::SELF_PRESS_WINDOW_S);
        if let Err(e) = inj.press(&k) {
            println!("[KB] Input simulation failed: {e}");
        } else {
            pressed = true;
            thread::sleep(Duration::from_secs_f64(Cfg::KEY_HOLD_S));
            if let Err(e) = inj.release(&k) {
                println!("[KB] Input simulation failed: {e}");
            } else {
                pressed = false;
            }
        }
        if pressed {
            let _ = inj.release(&k);
        }
    }

    fn press_release_with_blip(
        cfg: &ConfigStore,
        inj: &dyn KeyInjector,
        clock: &dyn Clock,
        sp: &Mutex<HashMap<String, f64>>,
        key: &str,
    ) {
        let blip_key = cfg.get_str("blip_key", "w").to_ascii_lowercase();
        let blip_ms = cfg.get_i64("blip_ms", 70);
        let blip_s = (blip_ms as f64 / 1000.0).max(0.02);
        let hold_s = Cfg::KEY_HOLD_S.max(blip_s);
        let k = key.to_ascii_lowercase();

        let deadline = clock.now_unix() + hold_s + 0.05 + Self::SELF_PRESS_WINDOW_S;
        Self::set_self_press(sp, &k, deadline);
        Self::set_self_press(sp, &blip_key, deadline);

        let mut pressed_k = false;
        let mut pressed_blip = false;
        let res = (|| -> Result<(), String> {
            inj.press(&k)?;
            pressed_k = true;
            inj.press(&blip_key)?;
            pressed_blip = true;
            thread::sleep(Duration::from_secs_f64(blip_s));
            inj.release(&blip_key)?;
            pressed_blip = false;
            let rem = (hold_s - blip_s).max(0.0);
            if rem > 0.0 {
                thread::sleep(Duration::from_secs_f64(rem));
            }
            inj.release(&k)?;
            pressed_k = false;
            Ok(())
        })();
        if let Err(e) = res {
            println!("[KB] Blip shift failed: {e}");
        }
        if pressed_blip {
            let _ = inj.release(&blip_key);
        }
        if pressed_k {
            let _ = inj.release(&k);
        }
    }

    fn press_release_with_clutch(
        cfg: &ConfigStore,
        inj: &dyn KeyInjector,
        clock: &dyn Clock,
        sp: &Mutex<HashMap<String, f64>>,
        key: &str,
        is_downshift: bool,
    ) {
        let ck = cfg.get_str("clutch_key", "shift").to_ascii_lowercase();
        let k = key.to_ascii_lowercase();
        let do_blip = is_downshift && cfg.get_bool("feat_rev_blip", false);
        let blip_key = cfg.get_str("blip_key", "w").to_ascii_lowercase();
        let blip_s = (cfg.get_i64("blip_ms", 70) as f64 / 1000.0).max(0.02);
        let pre_s = cfg.get_i64("clutch_pre_ms", 20).max(0) as f64 / 1000.0;
        let overlap_s = cfg.get_i64("clutch_overlap_ms", 55).max(0) as f64 / 1000.0;
        let release_s = cfg.get_i64("clutch_release_ms", 25).max(0) as f64 / 1000.0;

        let shift_hold_s = if do_blip {
            overlap_s.max(blip_s)
        } else {
            overlap_s
        };
        let total_s = pre_s + shift_hold_s + release_s + 0.05;
        let deadline = clock.now_unix() + total_s + Self::SELF_PRESS_WINDOW_S;
        Self::set_self_press(sp, &k, deadline);
        Self::set_self_press(sp, &ck, deadline);
        if do_blip {
            Self::set_self_press(sp, &blip_key, deadline);
        }

        let mut pressed_ck = false;
        let mut pressed_k = false;
        let mut pressed_blip = false;
        let res = (|| -> Result<(), String> {
            inj.press(&ck)?;
            pressed_ck = true;
            thread::sleep(Duration::from_secs_f64(pre_s));

            inj.press(&k)?;
            pressed_k = true;
            if do_blip {
                inj.press(&blip_key)?;
                pressed_blip = true;
                thread::sleep(Duration::from_secs_f64(blip_s));
                inj.release(&blip_key)?;
                pressed_blip = false;
                let rem = (shift_hold_s - blip_s).max(0.0);
                if rem > 0.0 {
                    thread::sleep(Duration::from_secs_f64(rem));
                }
            } else {
                thread::sleep(Duration::from_secs_f64(shift_hold_s));
            }

            inj.release(&k)?;
            pressed_k = false;
            thread::sleep(Duration::from_secs_f64(release_s));

            inj.release(&ck)?;
            pressed_ck = false;
            Ok(())
        })();

        if let Err(e) = res {
            println!("[KB] Clutch-assisted shift failed: {e}");
        }
        if pressed_blip {
            let _ = inj.release(&blip_key);
        }
        if pressed_k {
            let _ = inj.release(&k);
        }
        if pressed_ck {
            let _ = inj.release(&ck);
        }
    }

    fn queue_shift(&self, from_gear: u8, target_gear: u8, use_clutch: bool) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        if from_gear > 10 || target_gear > 10 {
            println!("[Keyboard] invalid gear numbers: from {from_gear} to {target_gear}");
            return;
        }
        if from_gear == target_gear {
            return;
        }
        let shifts_needed = from_gear.abs_diff(target_gear) as usize;
        let is_downshift = target_gear < from_gear;
        let shift_key = if target_gear > from_gear {
            self.key_up()
        } else {
            self.key_down()
        };
        if let Some(tx) = self.tx.lock().expect("tx lock poisoned").as_ref() {
            let _ = tx.send(KbTask::MultiShift {
                shifts_needed,
                shift_key,
                is_downshift,
                use_clutch,
            });
        }
    }

    pub fn clutch_key_name(&self) -> String {
        self.clutch_key()
    }
}

impl OutputInterface for KeyboardOutput {
    fn key_up(&self) -> String {
        self.config.get_str("shift_key_up", "e").to_ascii_lowercase()
    }

    fn key_down(&self) -> String {
        self.config.get_str("shift_key_down", "q").to_ascii_lowercase()
    }

    fn is_self_press(&self, key: &str) -> bool {
        let k = key.to_ascii_lowercase();
        let until = self
            .self_press_until
            .lock()
            .expect("self_press lock poisoned")
            .get(&k)
            .copied()
            .unwrap_or(0.0);
        self.clock.now_unix() < until
    }

    fn shift_to(&self, from_gear: u8, target_gear: u8) {
        self.queue_shift(from_gear, target_gear, self.use_clutch());
    }

    fn shift_no_clutch(&self, from_gear: u8, target_gear: u8) {
        self.queue_shift(from_gear, target_gear, false);
    }

    fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        self.end_relearn_blip();
        drop(self.tx.lock().expect("tx lock poisoned").take());
        if let Some(handle) = self.worker.lock().expect("worker lock poisoned").take() {
            let _ = handle.join();
        }
    }

    fn relearn_blip_supported(&self) -> bool {
        true
    }

    fn begin_relearn_blip(&self, throttle_key: &str, clutch_key: &str) {
        let ck = if clutch_key.is_empty() {
            "shift".to_string()
        } else {
            clutch_key.to_ascii_lowercase()
        };
        let tk = if throttle_key.is_empty() {
            "w".to_string()
        } else {
            throttle_key.to_ascii_lowercase()
        };
        *self.blip_keys.lock().expect("blip_keys lock poisoned") = Some((ck.clone(), tk.clone()));
        let deadline = self.clock.now_unix() + 5.0;
        Self::set_self_press(&self.self_press_until, &ck, deadline);
        Self::set_self_press(&self.self_press_until, &tk, deadline);

        if let Err(e) = self.injector.press(&ck) {
            println!("[KB] relearn blip press failed: {e}");
            return;
        }
        thread::sleep(Duration::from_millis(30));
        if let Err(e) = self.injector.press(&tk) {
            println!("[KB] relearn blip press failed: {e}");
        }
    }

    fn end_relearn_blip(&self) {
        let keys = self
            .blip_keys
            .lock()
            .expect("blip_keys lock poisoned")
            .take()
            .unwrap_or_else(|| ("shift".to_string(), "w".to_string()));
        if let Err(e) = self.injector.release(&keys.1) {
            println!("[KB] relearn blip release failed: {e}");
        }
        if let Err(e) = self.injector.release(&keys.0) {
            println!("[KB] relearn blip release failed: {e}");
        }
    }
}

impl Drop for KeyboardOutput {
    fn drop(&mut self) {
        self.shutdown();
    }
}
