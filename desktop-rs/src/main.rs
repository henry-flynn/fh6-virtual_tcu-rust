#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod hud_render;
mod hud_state;
mod runtime;
mod theme;
mod ui;
mod win32_shell;

use std::sync::Arc;

use eframe::egui;
use virtual_tcu::bootstrap;

use crate::hud_state::HudWindowPrefs;
use crate::runtime::TcuRuntime;
use crate::ui::VirtualTcuApp;
use crate::win32_shell::{
    acquire_single_instance, spawn_tray_and_hud_thread, ShellBridge, SingleInstanceResult,
};

fn extract_ico_png(ico: &[u8]) -> Option<&[u8]> {
    if ico.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut best_64: Option<&[u8]> = None;
    let mut best_le_128: Option<(u32, &[u8])> = None;
    let mut first_png: Option<&[u8]> = None;

    for i in 0..count {
        let dir = 6 + i * 16;
        if dir + 16 > ico.len() {
            break;
        }
        let w = if ico[dir] == 0 { 256 } else { ico[dir] as u32 };
        let h = if ico[dir + 1] == 0 { 256 } else { ico[dir + 1] as u32 };
        let size = u32::from_le_bytes([ico[dir + 8], ico[dir + 9], ico[dir + 10], ico[dir + 11]])
            as usize;
        let offset =
            u32::from_le_bytes([ico[dir + 12], ico[dir + 13], ico[dir + 14], ico[dir + 15]])
                as usize;
        let Some(end) = offset.checked_add(size) else {
            continue;
        };
        if end > ico.len() || size < 8 {
            continue;
        }
        let slice = &ico[offset..end];
        if !slice.starts_with(b"\x89PNG\r\n\x1a\n") {
            continue;
        }
        if first_png.is_none() {
            first_png = Some(slice);
        }
        if w == 64 && h == 64 {
            best_64 = Some(slice);
        } else if w <= 128 && best_le_128.is_none_or(|(bw, _)| w > bw) {
            best_le_128 = Some((w, slice));
        }
    }

    best_64.or_else(|| best_le_128.map(|(_, s)| s)).or(first_png)
}

fn load_window_icon() -> Option<egui::IconData> {
    let png = extract_ico_png(include_bytes!("../assets/icon.ico"))?;
    eframe::icon_data::from_png_bytes(png).ok()
}

fn main() {
    bootstrap::configure_stdio_utf8();

    let _single_instance = match acquire_single_instance() {
        SingleInstanceResult::Primary(guard) => guard,
        SingleInstanceResult::SecondarySignaled => return,
    };

    let runtime = Arc::new(TcuRuntime::new());
    let hud_prefs = HudWindowPrefs::load();
    let bridge = ShellBridge::new(hud_prefs.visible);
    let tray_thread = spawn_tray_and_hud_thread(Arc::clone(&runtime), bridge.clone(), hud_prefs);

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Virtual TCU Rust")
        .with_inner_size([960.0, 680.0])
        .with_min_inner_size([820.0, 540.0])
        .with_resizable(true);
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let rt_clone = Arc::clone(&runtime);
    let br_clone = bridge.clone();
    let res = eframe::run_native(
        "Virtual TCU Rust",
        native_options,
        Box::new(move |cc| Ok(Box::new(VirtualTcuApp::new(cc, rt_clone, br_clone)))),
    );
    if let Err(e) = res {
        eprintln!("[ERROR] GUI runtime exited with error: {e}");
    }

    bridge.shutdown_thread();
    let _ = tray_thread.join();
    runtime.shutdown();
}

#[cfg(test)]
mod tests {
    use super::load_window_icon;

    #[test]
    fn loads_embedded_window_icon_from_ico() {
        let icon = load_window_icon().expect("embedded assets/icon.ico should decode");
        assert_eq!(icon.width, 64);
        assert_eq!(icon.height, 64);
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
    }
}
