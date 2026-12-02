use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostThreadMessageW, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

/// Abstraction over OS key press/release so KeyboardOutput/VJoyOutput can be tested offline.
pub trait KeyInjector: Send + Sync {
    fn press(&self, key: &str) -> Result<(), String>;
    fn release(&self, key: &str) -> Result<(), String>;
}

/// Map a key name (matching Python `keyboard` library conventions) to `(VK_CODE, is_extended)`.
pub fn key_name_to_vk(name: &str) -> Option<(u16, bool)> {
    let k = name.trim().to_ascii_lowercase();
    if k.len() == 1 {
        let ch = k.as_bytes()[0];
        if ch.is_ascii_lowercase() {
            return Some(((ch - b'a' + 0x41) as u16, false));
        }
        if ch.is_ascii_digit() {
            return Some((ch as u16, false));
        }
    }
    if let Some(num) = k.strip_prefix('f') {
        if let Ok(n) = num.parse::<u16>() {
            if (1..=24).contains(&n) {
                return Some((0x70 + (n - 1), false));
            }
        }
    }
    if let Some(num) = k.strip_prefix("num ").or_else(|| k.strip_prefix("numpad")) {
        let num = num.trim();
        if let Ok(n) = num.parse::<u16>() {
            if n <= 9 {
                return Some((0x60 + n, false));
            }
        }
    }
    match k.as_str() {
        "shift" | "left shift" | "lshift" => Some((0xA0, false)),
        "right shift" | "rshift" => Some((0xA1, true)),
        "ctrl" | "control" | "left ctrl" | "left control" | "lctrl" => Some((0xA2, false)),
        "right ctrl" | "right control" | "rctrl" => Some((0xA3, true)),
        "alt" | "left alt" | "lalt" => Some((0xA4, false)),
        "right alt" | "ralt" => Some((0xA5, true)),
        "space" | "spacebar" => Some((0x20, false)),
        "enter" | "return" => Some((0x0D, false)),
        "tab" => Some((0x09, false)),
        "esc" | "escape" => Some((0x1B, false)),
        "backspace" | "back" => Some((0x08, false)),
        "caps lock" | "capslock" => Some((0x14, false)),
        "up" => Some((0x26, true)),
        "down" => Some((0x28, true)),
        "left" => Some((0x25, true)),
        "right" => Some((0x27, true)),
        "insert" | "ins" => Some((0x2D, true)),
        "delete" | "del" => Some((0x2E, true)),
        "home" => Some((0x24, true)),
        "end" => Some((0x23, true)),
        "page up" | "pageup" | "pgup" => Some((0x21, true)),
        "page down" | "pagedown" | "pgdn" => Some((0x22, true)),
        ";" | "semicolon" => Some((0xBA, false)),
        "=" | "equal" | "plus" => Some((0xBB, false)),
        "," | "comma" => Some((0xBC, false)),
        "-" | "minus" => Some((0xBD, false)),
        "." | "period" => Some((0xBE, false)),
        "/" | "slash" => Some((0xBF, false)),
        "`" | "grave" => Some((0xC0, false)),
        "[" | "left bracket" => Some((0xDB, false)),
        "\\" | "backslash" => Some((0xDC, false)),
        "]" | "right bracket" => Some((0xDD, false)),
        "'" | "quote" => Some((0xDE, false)),
        _ => None,
    }
}

/// Real Win32 `SendInput` key injector.
#[derive(Debug, Default)]
pub struct WinKeyInjector;

impl WinKeyInjector {
    fn send_vk(vk: u16, extended: bool, key_up: bool) -> Result<(), String> {
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 };
        let mut flags = 0u32;
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if key_up {
            flags |= KEYEVENTF_KEYUP;
        }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let sent = unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) };
        if sent == 0 {
            Err(format!("SendInput failed for vk=0x{vk:02X}"))
        } else {
            Ok(())
        }
    }
}

impl KeyInjector for WinKeyInjector {
    fn press(&self, key: &str) -> Result<(), String> {
        let (vk, ext) = key_name_to_vk(key).ok_or_else(|| format!("unknown key: {key}"))?;
        Self::send_vk(vk, ext, false)
    }

    fn release(&self, key: &str) -> Result<(), String> {
        let (vk, ext) = key_name_to_vk(key).ok_or_else(|| format!("unknown key: {key}"))?;
        Self::send_vk(vk, ext, true)
    }
}

type HotkeyCallback = Arc<dyn Fn() + Send + Sync>;
type SelfPressCheck = Arc<dyn Fn(&str) -> bool + Send + Sync>;

struct HotkeyBinding {
    name: String,
    vk: u16,
    cb: HotkeyCallback,
    last_press: Option<Instant>,
}

struct PaddleBinding {
    down_key: String,
    down_vk: u16,
    up_key: String,
    up_vk: u16,
    down_held: Arc<AtomicBool>,
    up_held: Arc<AtomicBool>,
    is_self_press: SelfPressCheck,
}

struct HookSharedState {
    hotkeys: Vec<HotkeyBinding>,
    paddles: Option<PaddleBinding>,
    dispatch_tx: Option<Sender<String>>,
}

static GLOBAL_HOOK_STATE: OnceLock<Mutex<HookSharedState>> = OnceLock::new();

fn hook_state() -> &'static Mutex<HookSharedState> {
    GLOBAL_HOOK_STATE.get_or_init(|| {
        Mutex::new(HookSharedState {
            hotkeys: Vec::new(),
            paddles: None,
            dispatch_tx: None,
        })
    })
}

fn vk_matches(vk_event: u16, target_vk: u16) -> bool {
    if vk_event == target_vk {
        return true;
    }
    match target_vk {
        0xA0 | 0xA1 => vk_event == 0x10 || vk_event == target_vk,
        0xA2 | 0xA3 => vk_event == 0x11 || vk_event == target_vk,
        0xA4 | 0xA5 => vk_event == 0x12 || vk_event == target_vk,
        _ => false,
    }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam != 0 {
        let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
        let msg = wparam as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        let injected = (kb.flags & LLKHF_INJECTED) != 0;
        let vk = kb.vkCode as u16;

        if let Ok(mut st) = hook_state().try_lock() {
            if is_down {
                let mut to_dispatch = Vec::new();
                let now = Instant::now();
                for hk in &mut st.hotkeys {
                    if vk_matches(vk, hk.vk) {
                        let debounced = hk
                            .last_press
                            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(400));
                        if !debounced {
                            hk.last_press = Some(now);
                            to_dispatch.push(hk.name.clone());
                        }
                    }
                }
                if let Some(tx) = st.dispatch_tx.as_ref() {
                    for name in to_dispatch {
                        let _ = tx.send(name);
                    }
                }
            }

            if !injected {
                if let Some(p) = st.paddles.as_ref() {
                    if vk_matches(vk, p.down_vk) && !(p.is_self_press)(&p.down_key) {
                        if is_down {
                            p.down_held.store(true, Ordering::Release);
                        } else if is_up {
                            p.down_held.store(false, Ordering::Release);
                        }
                    }
                    if vk_matches(vk, p.up_vk) && !(p.is_self_press)(&p.up_key) {
                        if is_down {
                            p.up_held.store(true, Ordering::Release);
                        } else if is_up {
                            p.up_held.store(false, Ordering::Release);
                        }
                    }
                }
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

/// Manages the Windows `WH_KEYBOARD_LL` message loop for hotkeys and reverse-hold paddle listeners.
pub struct GlobalKeyboardHook {
    thread_id: Arc<Mutex<Option<u32>>>,
    hook_thread: Mutex<Option<JoinHandle<()>>>,
    worker_thread: Mutex<Option<JoinHandle<()>>>,
}

impl GlobalKeyboardHook {
    pub fn new() -> Self {
        Self {
            thread_id: Arc::new(Mutex::new(None)),
            hook_thread: Mutex::new(None),
            worker_thread: Mutex::new(None),
        }
    }

    pub fn ensure_started(&self) {
        let mut guard = self.hook_thread.lock().expect("hook_thread lock poisoned");
        if guard.is_some() {
            return;
        }

        let (tx, rx) = mpsc::channel::<String>();
        {
            let mut st = hook_state().lock().expect("hook_state lock poisoned");
            st.dispatch_tx = Some(tx);
        }

        let worker = thread::Builder::new()
            .name("Hotkey_Worker".to_string())
            .spawn(move || {
                while let Ok(name) = rx.recv() {
                    let cb_opt: Option<HotkeyCallback> = {
                        let st = hook_state().lock().expect("hook_state lock poisoned");
                        st.hotkeys
                            .iter()
                            .find(|h| h.name == name)
                            .map(|h| Arc::clone(&h.cb))
                    };
                    if let Some(cb) = cb_opt {
                        cb();
                    }
                }
            })
            .ok();
        *self.worker_thread.lock().expect("worker_thread lock poisoned") = worker;

        let tid_slot = Arc::clone(&self.thread_id);
        let handle = thread::Builder::new()
            .name("Win32_LL_Keyboard_Hook".to_string())
            .spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                *tid_slot.lock().expect("tid lock poisoned") = Some(tid);
                let hook: HHOOK = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(ll_keyboard_proc),
                    0 as HMODULE,
                    0,
                );
                if hook.is_null() {
                    println!("  [!] Failed to install WH_KEYBOARD_LL hook");
                    return;
                }
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, 0 as HWND, 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                UnhookWindowsHookEx(hook);
            })
            .ok();
        *guard = handle;
    }

    pub fn register_hotkeys(&self, bindings: Vec<(String, String, HotkeyCallback)>) {
        self.ensure_started();
        let mut parsed = Vec::new();
        for (key, name, cb) in bindings {
            if key.trim().is_empty() {
                continue;
            }
            if let Some((vk, _)) = key_name_to_vk(&key) {
                parsed.push(HotkeyBinding {
                    name,
                    vk,
                    cb,
                    last_press: None,
                });
            } else {
                println!("  [!] hotkey {key} failed: unsupported key name");
            }
        }
        let mut st = hook_state().lock().expect("hook_state lock poisoned");
        st.hotkeys = parsed;
    }

    pub fn set_paddle_listeners(
        &self,
        down_key: &str,
        up_key: &str,
        down_held: Arc<AtomicBool>,
        up_held: Arc<AtomicBool>,
        is_self_press: SelfPressCheck,
    ) {
        let Some((down_vk, _)) = key_name_to_vk(down_key) else {
            return;
        };
        let Some((up_vk, _)) = key_name_to_vk(up_key) else {
            return;
        };
        self.ensure_started();
        down_held.store(false, Ordering::Release);
        up_held.store(false, Ordering::Release);
        let mut st = hook_state().lock().expect("hook_state lock poisoned");
        st.paddles = Some(PaddleBinding {
            down_key: down_key.to_string(),
            down_vk,
            up_key: up_key.to_string(),
            up_vk,
            down_held,
            up_held,
            is_self_press,
        });
    }

    pub fn clear_paddle_listeners(&self) {
        let mut st = hook_state().lock().expect("hook_state lock poisoned");
        st.paddles = None;
    }

    pub fn shutdown(&self) {
        {
            let mut st = hook_state().lock().expect("hook_state lock poisoned");
            st.hotkeys.clear();
            st.paddles = None;
            st.dispatch_tx = None;
        }
        if let Some(tid) = self.thread_id.lock().expect("tid lock poisoned").take() {
            unsafe {
                PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
        if let Some(h) = self.hook_thread.lock().expect("hook_thread lock poisoned").take() {
            let _ = h.join();
        }
        if let Some(w) = self.worker_thread.lock().expect("worker_thread lock poisoned").take() {
            let _ = w.join();
        }
    }
}

impl Default for GlobalKeyboardHook {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for GlobalKeyboardHook {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[allow(dead_code)]
fn _unused_map_check() -> HashMap<String, u16> {
    HashMap::new()
}
