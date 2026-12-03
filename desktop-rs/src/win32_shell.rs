use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::SetProcessWorkingSetSizeEx;
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentProcess};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    FindWindowW, GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowRect, IsIconic,
    LoadIconW, PostMessageW, PostQuitMessage, RegisterClassW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu,
    TranslateMessage,
    UpdateLayeredWindow, GWL_EXSTYLE, HICON, HWND_TOPMOST, IDI_APPLICATION, MA_NOACTIVATE,
    MF_SEPARATOR, MF_STRING, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_RESTORE, SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, ULW_ALPHA, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NULL, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::hud_render::{render_hud_pill, RectI};
use crate::hud_state::{HudViewData, HudWindowPrefs};
use crate::runtime::TcuRuntime;

const MSG_WIN_CLASS: &str = "VirtualTCU_TrayShell_MsgWin";
const HUD_WIN_CLASS: &str = "VirtualTCU_CompactHud_Win";

const WM_TRAY_ICON: u32 = WM_APP + 10;
const WM_APP_SHOW_MAIN: u32 = WM_APP + 11;
const WM_APP_TOGGLE_HUD: u32 = WM_APP + 12;
const WM_APP_SHUTDOWN: u32 = WM_APP + 13;

const CMD_OPEN_SETTINGS: usize = 1001;
const CMD_TOGGLE_HUD: usize = 1002;
const CMD_QUIT: usize = 1003;

const HUD_TIMER_ID: usize = 1;
const HUD_TIMER_MS: u32 = 30;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub struct SingleInstanceGuard {
    _handle: HANDLE,
}

pub enum SingleInstanceResult {
    Primary(SingleInstanceGuard),
    SecondarySignaled,
}

pub fn acquire_single_instance() -> SingleInstanceResult {
    let name = to_wide("Local\\VirtualTCU_NativeDesktop_SingleInstance");
    let handle = unsafe { CreateMutexW(null(), 1, name.as_ptr()) };
    if !handle.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        let cls = to_wide(MSG_WIN_CLASS);
        let hwnd = unsafe { FindWindowW(cls.as_ptr(), null()) };
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_APP_SHOW_MAIN, 0, 0);
            }
        }
        return SingleInstanceResult::SecondarySignaled;
    }
    SingleInstanceResult::Primary(SingleInstanceGuard { _handle: handle })
}

pub fn trim_working_set() {
    unsafe {
        SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, 0);
    }
}

pub fn hide_to_tray(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        ShowWindow(hwnd_raw as HWND, SW_HIDE);
    }
    trim_working_set();
}

pub fn restore_from_tray(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = hwnd_raw as HWND;
    unsafe {
        ShowWindow(hwnd, SW_RESTORE);
        SetForegroundWindow(hwnd);
    }
}

pub fn is_minimized(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    unsafe { IsIconic(hwnd_raw as HWND) != 0 }
}

#[derive(Clone)]
pub struct ShellBridge {
    main_hwnd: Arc<AtomicIsize>,
    msg_hwnd: Arc<AtomicIsize>,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
    hud_visible: Arc<AtomicBool>,
    quit_requested: Arc<AtomicBool>,
    hidden_to_tray: Arc<AtomicBool>,
}

impl ShellBridge {
    pub fn new(initial_hud_visible: bool) -> Self {
        Self {
            main_hwnd: Arc::new(AtomicIsize::new(0)),
            msg_hwnd: Arc::new(AtomicIsize::new(0)),
            egui_ctx: Arc::new(Mutex::new(None)),
            hud_visible: Arc::new(AtomicBool::new(initial_hud_visible)),
            quit_requested: Arc::new(AtomicBool::new(false)),
            hidden_to_tray: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn bind_main_window(&self, hwnd: isize, ctx: egui::Context) {
        self.main_hwnd.store(hwnd, Ordering::Release);
        *self.egui_ctx.lock().expect("egui_ctx lock poisoned") = Some(ctx);
    }

    pub fn is_hud_visible(&self) -> bool {
        self.hud_visible.load(Ordering::Acquire)
    }

    pub fn toggle_hud(&self) {
        let msg = self.msg_hwnd.load(Ordering::Acquire);
        if msg != 0 {
            unsafe {
                PostMessageW(msg as HWND, WM_APP_TOGGLE_HUD, 0, 0);
            }
        }
    }

    pub fn quit_requested(&self) -> bool {
        self.quit_requested.load(Ordering::Acquire)
    }

    pub fn is_hidden_to_tray(&self) -> bool {
        self.hidden_to_tray.load(Ordering::Acquire)
    }

    pub fn mark_hidden_to_tray(&self, hidden: bool) {
        self.hidden_to_tray.store(hidden, Ordering::Release);
    }

    pub fn request_main_show(&self) {
        self.hidden_to_tray.store(false, Ordering::Release);
        let hwnd = self.main_hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            restore_from_tray(hwnd);
        }
        if let Some(ctx) = self
            .egui_ctx
            .lock()
            .expect("egui_ctx lock poisoned")
            .as_ref()
        {
            ctx.request_repaint();
        }
    }

    pub fn request_quit(&self) {
        self.quit_requested.store(true, Ordering::Release);
        self.hidden_to_tray.store(false, Ordering::Release);
        if let Some(ctx) = self
            .egui_ctx
            .lock()
            .expect("egui_ctx lock poisoned")
            .as_ref()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint();
        }
        let hwnd = self.main_hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            unsafe {
                PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
            }
        }
    }

    pub fn shutdown_thread(&self) {
        let msg = self.msg_hwnd.load(Ordering::Acquire);
        if msg != 0 {
            unsafe {
                PostMessageW(msg as HWND, WM_APP_SHUTDOWN, 0, 0);
            }
        }
    }
}

struct HudRuntimeState {
    runtime: Arc<TcuRuntime>,
    bridge: ShellBridge,
    msg_hwnd: HWND,
    hud_hwnd: HWND,
    prefs: HudWindowPrefs,
    last_view: Option<HudViewData>,
    last_poll: Instant,
    width: i32,
    height: i32,
    toggle_rect: RectI,
    close_rect: RectI,
    hover_toggle: bool,
    hover_close: bool,
    dragging: bool,
    drag_start_cursor: POINT,
    drag_start_win: (i32, i32),
    transparent_applied: bool,
    tray_added: bool,
}

impl HudRuntimeState {
    fn dpi_scale(&self) -> f32 {
        let dpi = unsafe { GetDpiForWindow(self.hud_hwnd) };
        if dpi == 0 {
            1.0
        } else {
            dpi as f32 / 96.0
        }
    }

    fn apply_click_through_style(&mut self, transparent_to_mouse: bool) {
        if self.transparent_applied == transparent_to_mouse {
            return;
        }
        self.transparent_applied = transparent_to_mouse;
        unsafe {
            let ex = GetWindowLongPtrW(self.hud_hwnd, GWL_EXSTYLE);
            let next = if transparent_to_mouse {
                ex | (WS_EX_TRANSPARENT as isize)
            } else {
                ex & !(WS_EX_TRANSPARENT as isize)
            };
            SetWindowLongPtrW(self.hud_hwnd, GWL_EXSTYLE, next);
        }
    }

    fn redraw(&mut self, force: bool) {
        let snap = self.runtime.snapshot();
        let view = HudViewData::from_snapshot(
            &snap,
            self.prefs.click_through,
            self.hover_toggle,
            self.hover_close,
        );
        if !force && self.last_view.as_ref() == Some(&view) {
            return;
        }
        self.last_view = Some(view.clone());

        let scale = self.dpi_scale();
        let rendered = render_hud_pill(&view, scale);
        self.width = rendered.width as i32;
        self.height = rendered.height as i32;
        self.toggle_rect = rendered.toggle_rect;
        self.close_rect = rendered.close_rect;

        upload_layered_bgra(
            self.hud_hwnd,
            self.prefs.x,
            self.prefs.y,
            self.width,
            self.height,
            &rendered.bgra,
        );
    }

    fn set_visible(&mut self, visible: bool) {
        self.prefs.visible = visible;
        self.bridge.hud_visible.store(visible, Ordering::Release);
        self.prefs.save();
        if visible {
            self.redraw(true);
            unsafe {
                SetWindowPos(
                    self.hud_hwnd,
                    HWND_TOPMOST,
                    self.prefs.x,
                    self.prefs.y,
                    self.width,
                    self.height,
                    SWP_NOACTIVATE,
                );
                ShowWindow(self.hud_hwnd, SW_SHOWNOACTIVATE);
            }
            if self.prefs.click_through {
                self.apply_click_through_style(true);
            } else {
                self.apply_click_through_style(false);
            }
        } else {
            self.hover_toggle = false;
            self.hover_close = false;
            unsafe {
                ShowWindow(self.hud_hwnd, SW_HIDE);
            }
        }
    }

    fn toggle_visible(&mut self) {
        let next = !self.prefs.visible;
        self.set_visible(next);
    }

    fn initiate_quit(&mut self) {
        if self.tray_added {
            remove_tray_icon(self.msg_hwnd);
            self.tray_added = false;
        }
        unsafe {
            ShowWindow(self.hud_hwnd, SW_HIDE);
        }
        self.bridge.request_quit();

        let runtime = Arc::clone(&self.runtime);
        let _ = thread::Builder::new()
            .name("QuitWatchdog".to_string())
            .spawn(move || {
                thread::sleep(Duration::from_millis(500));
                runtime.shutdown();
                std::process::exit(0);
            });
    }

    fn toggle_click_through(&mut self) {
        self.prefs.click_through = !self.prefs.click_through;
        self.prefs.save();
        self.redraw(true);
        if !self.prefs.click_through {
            self.apply_click_through_style(false);
        }
    }

    fn local_cursor(&self) -> (i32, i32) {
        let mut pt = POINT { x: 0, y: 0 };
        let mut wr = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe {
            GetCursorPos(&mut pt);
            GetWindowRect(self.hud_hwnd, &mut wr);
        }
        (pt.x - wr.left, pt.y - wr.top)
    }

    fn on_timer(&mut self) {
        if !self.prefs.visible {
            return;
        }

        // Hit-test cursor in local coordinates so click-through mode allows clicking the two buttons
        // while letting everything else pass directly to Forza Horizon 6.
        let (lx, ly) = self.local_cursor();
        let over_toggle = self.toggle_rect.contains(lx, ly);
        let over_close = self.close_rect.contains(lx, ly);
        let hover_changed = over_toggle != self.hover_toggle || over_close != self.hover_close;
        self.hover_toggle = over_toggle;
        self.hover_close = over_close;

        if self.prefs.click_through {
            self.apply_click_through_style(!(over_toggle || over_close));
        } else {
            self.apply_click_through_style(false);
        }

        let due_poll = self.last_poll.elapsed() >= Duration::from_millis(100);
        if due_poll {
            self.last_poll = Instant::now();
            unsafe {
                SetWindowPos(
                    self.hud_hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }

        if due_poll || hover_changed {
            self.redraw(false);
        }
    }
}

fn upload_layered_bgra(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, bgra: &[u8]) {
    if w <= 0 || h <= 0 || bgra.len() < (w * h * 4) as usize {
        return;
    }
    unsafe {
        let screen_dc = GetDC(null_mut());
        let mem_dc: HDC = CreateCompatibleDC(screen_dc);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [Default::default(); 1],
        };
        let mut bits: *mut c_void = null_mut();
        let bmp: HBITMAP = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if !bmp.is_null() && !bits.is_null() {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, (w * h * 4) as usize);
            let old_obj = SelectObject(mem_dc, bmp as *mut c_void);
            let pt_src = POINT { x: 0, y: 0 };
            let pt_dst = POINT { x, y };
            let sz = SIZE { cx: w, cy: h };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                hwnd,
                screen_dc,
                &pt_dst,
                &sz,
                mem_dc,
                &pt_src,
                0,
                &blend,
                ULW_ALPHA,
            );
            SelectObject(mem_dc, old_obj);
            DeleteObject(bmp as *mut c_void);
        }
        DeleteDC(mem_dc);
        ReleaseDC(null_mut(), screen_dc);
    }
}

fn add_tray_icon(msg_hwnd: HWND) -> bool {
    let hinst = unsafe { GetModuleHandleW(null()) };
    let mut icon: HICON = unsafe { LoadIconW(hinst, 1usize as *const u16) };
    if icon.is_null() {
        icon = unsafe { LoadIconW(null_mut(), IDI_APPLICATION) };
    }
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = msg_hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY_ICON;
    nid.hIcon = icon;
    let tip = to_wide("Virtual TCU Rust");
    let copy_len = tip.len().min(nid.szTip.len());
    nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 }
}

fn remove_tray_icon(msg_hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = msg_hwnd;
    nid.uID = 1;
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn show_tray_menu(state: &mut HudRuntimeState) {
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }
    let open_lbl = to_wide("打开设置");
    let hud_lbl = to_wide(if state.prefs.visible {
        "隐藏 HUD"
    } else {
        "显示 HUD"
    });
    let quit_lbl = to_wide("退出");
    let mut pt = POINT { x: 0, y: 0 };
    let cmd = unsafe {
        AppendMenuW(menu, MF_STRING, CMD_OPEN_SETTINGS, open_lbl.as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_TOGGLE_HUD, hud_lbl.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, CMD_QUIT, quit_lbl.as_ptr());
        GetCursorPos(&mut pt);
        SetForegroundWindow(state.msg_hwnd);
        let selected = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            state.msg_hwnd,
            null(),
        );
        PostMessageW(state.msg_hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        selected as usize
    };
    match cmd {
        CMD_OPEN_SETTINGS => state.bridge.request_main_show(),
        CMD_TOGGLE_HUD => state.toggle_visible(),
        CMD_QUIT => state.initiate_quit(),
        _ => {}
    }
}

unsafe extern "system" fn msg_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, -21) as *mut HudRuntimeState; // GWLP_USERDATA = -21
    match msg {
        WM_TRAY_ICON => {
            let ev = (lparam & 0xFFFF) as u32;
            if let Some(state) = ptr.as_mut() {
                if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                    state.bridge.request_main_show();
                } else if ev == WM_RBUTTONUP {
                    show_tray_menu(state);
                }
            }
            0
        }
        WM_COMMAND => {
            if let Some(state) = ptr.as_mut() {
                match wparam & 0xFFFF {
                    CMD_OPEN_SETTINGS => state.bridge.request_main_show(),
                    CMD_TOGGLE_HUD => state.toggle_visible(),
                    CMD_QUIT => state.initiate_quit(),
                    _ => {}
                }
            }
            0
        }
        WM_APP_SHOW_MAIN => {
            if let Some(state) = ptr.as_mut() {
                state.bridge.request_main_show();
            }
            0
        }
        WM_APP_TOGGLE_HUD => {
            if let Some(state) = ptr.as_mut() {
                state.toggle_visible();
            }
            0
        }
        WM_APP_SHUTDOWN => {
            if let Some(state) = ptr.as_mut() {
                if state.tray_added {
                    remove_tray_icon(state.msg_hwnd);
                    state.tray_added = false;
                }
            }
            PostQuitMessage(0);
            0
        }
        WM_DESTROY => {
            if let Some(state) = ptr.as_mut() {
                if state.tray_added {
                    remove_tray_icon(state.msg_hwnd);
                    state.tray_added = false;
                }
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn hud_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, -21) as *mut HudRuntimeState; // GWLP_USERDATA = -21
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_TIMER => {
            if wparam == HUD_TIMER_ID {
                if let Some(state) = ptr.as_mut() {
                    state.on_timer();
                }
            }
            0
        }
        WM_LBUTTONDOWN => {
            if let Some(state) = ptr.as_mut() {
                let lx = (lparam as i32) as i16 as i32;
                let ly = ((lparam as i32) >> 16) as i16 as i32;
                if state.toggle_rect.contains(lx, ly) {
                    state.toggle_click_through();
                    return 0;
                }
                if state.close_rect.contains(lx, ly) {
                    state.set_visible(false);
                    return 0;
                }
                if !state.prefs.click_through {
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    state.dragging = true;
                    state.drag_start_cursor = pt;
                    state.drag_start_win = (state.prefs.x, state.prefs.y);
                    SetCapture(hwnd);
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            if let Some(state) = ptr.as_mut() {
                if state.dragging {
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    let nx = state.drag_start_win.0 + (pt.x - state.drag_start_cursor.x);
                    let ny = state.drag_start_win.1 + (pt.y - state.drag_start_cursor.y);
                    state.prefs.x = nx;
                    state.prefs.y = ny;
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        nx,
                        ny,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                    );
                }
            }
            0
        }
        WM_LBUTTONUP => {
            if let Some(state) = ptr.as_mut() {
                if state.dragging {
                    state.dragging = false;
                    ReleaseCapture();
                    state.prefs.save();
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn spawn_tray_and_hud_thread(
    runtime: Arc<TcuRuntime>,
    bridge: ShellBridge,
    initial_prefs: HudWindowPrefs,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("Win32TrayHud".to_string())
        .spawn(move || unsafe {
            let hinst = GetModuleHandleW(null());

            let msg_cls = to_wide(MSG_WIN_CLASS);
            let wc_msg = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(msg_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: msg_cls.as_ptr(),
            };
            RegisterClassW(&wc_msg);

            let hud_cls = to_wide(HUD_WIN_CLASS);
            let wc_hud = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(hud_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: hud_cls.as_ptr(),
            };
            RegisterClassW(&wc_hud);

            let msg_title = to_wide("VirtualTCU_TrayMsg");
            let msg_hwnd = CreateWindowExW(
                0,
                msg_cls.as_ptr(),
                msg_title.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            bridge.msg_hwnd.store(msg_hwnd as isize, Ordering::Release);

            let hud_title = to_wide("VirtualTCU_HUD");
            let hud_ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let hud_hwnd = CreateWindowExW(
                hud_ex,
                hud_cls.as_ptr(),
                hud_title.as_ptr(),
                WS_POPUP,
                initial_prefs.x,
                initial_prefs.y,
                280,
                32,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );

            let tray_added = add_tray_icon(msg_hwnd);
            let state = Box::new(HudRuntimeState {
                runtime,
                bridge: bridge.clone(),
                msg_hwnd,
                hud_hwnd,
                prefs: initial_prefs.clone(),
                last_view: None,
                last_poll: Instant::now() - Duration::from_secs(1),
                width: 280,
                height: 32,
                toggle_rect: RectI {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                },
                close_rect: RectI {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                },
                hover_toggle: false,
                hover_close: false,
                dragging: false,
                drag_start_cursor: POINT { x: 0, y: 0 },
                drag_start_win: (initial_prefs.x, initial_prefs.y),
                transparent_applied: false,
                tray_added,
            });
            let state_ptr = Box::into_raw(state);
            SetWindowLongPtrW(msg_hwnd, -21, state_ptr as isize);
            SetWindowLongPtrW(hud_hwnd, -21, state_ptr as isize);

            (*state_ptr).set_visible(initial_prefs.visible);
            SetTimer(hud_hwnd, HUD_TIMER_ID, HUD_TIMER_MS, None);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            SetWindowLongPtrW(msg_hwnd, -21, 0);
            SetWindowLongPtrW(hud_hwnd, -21, 0);
            drop(Box::from_raw(state_ptr));
        })
        .expect("spawn Win32TrayHud thread")
}
