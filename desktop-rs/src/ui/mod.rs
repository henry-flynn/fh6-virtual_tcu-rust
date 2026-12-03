pub mod about_tab;
pub mod advanced_tab;
pub mod config_tab;
pub mod logs_tab;
pub mod overview;
pub mod web_tab;

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::hud_state::mode_display;
use crate::runtime::{HotkeyAction, TcuRuntime};
use crate::theme::{
    install_fonts_and_theme, pill_badge, ACCENT_GREEN, ACCENT_GREEN_SOFT, ACCENT_GREEN_TEXT,
    BG_CANVAS, BG_CARD, BG_SUBTLE, BORDER_SUBTLE, DANGER_RED, DANGER_RED_BG, TEXT_MUTED,
    TEXT_PRIMARY, WARN_AMBER_BG, WARN_AMBER_TEXT,
};
use crate::win32_shell::{self, ShellBridge};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Config,
    Advanced,
    WebTelemetry,
    Logs,
    About,
}

const TABS: [(Tab, &str); 6] = [
    (Tab::Overview, "概览"),
    (Tab::Config, "配置"),
    (Tab::Advanced, "高级"),
    (Tab::WebTelemetry, "WEB 遥测"),
    (Tab::Logs, "日志"),
    (Tab::About, "关于"),
];

const REPO_URL: &str = "https://github.com/henry-flynn/fh6-virtual_tcu-rust";

pub struct VirtualTcuApp {
    runtime: Arc<TcuRuntime>,
    bridge: ShellBridge,
    hwnd: isize,
    active_tab: Tab,
    config_state: config_tab::ConfigTabState,
    advanced_state: advanced_tab::AdvancedTabState,
    web_state: web_tab::WebTabState,
    logs_state: logs_tab::LogsTabState,
    about_state: about_tab::AboutTabState,
    started_at: Instant,
    startup_trimmed: bool,
}

impl VirtualTcuApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        runtime: Arc<TcuRuntime>,
        bridge: ShellBridge,
    ) -> Self {
        install_fonts_and_theme(&cc.egui_ctx);
        let config_state = config_tab::ConfigTabState::new();
        let advanced_state = advanced_tab::AdvancedTabState::from_runtime(&runtime);
        let web_state = web_tab::WebTabState::from_runtime(&runtime);
        let logs_state = logs_tab::LogsTabState::from_runtime(&runtime);
        let about_state = about_tab::AboutTabState::new();
        Self {
            runtime,
            bridge,
            hwnd: 0,
            active_tab: Tab::Overview,
            config_state,
            advanced_state,
            web_state,
            logs_state,
            about_state,
            started_at: Instant::now(),
            startup_trimmed: false,
        }
    }

    fn capture_hwnd(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.hwnd != 0 {
            return;
        }
        if let Ok(wh) = frame.window_handle() {
            if let RawWindowHandle::Win32(win32) = wh.as_raw() {
                let raw = win32.hwnd.get();
                self.hwnd = raw;
                self.bridge.bind_main_window(raw, ctx.clone());
            }
        }
    }

    fn handle_window_hotkeys(&self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let hk = self.runtime.active_hotkeys();
        let mappings = [
            (key_name_to_egui_key(&hk.cycle_mode), HotkeyAction::CycleMode),
            (key_name_to_egui_key(&hk.snapshot), HotkeyAction::Snapshot),
            (key_name_to_egui_key(&hk.relearn), HotkeyAction::Relearn),
            (
                key_name_to_egui_key(&hk.toggle_clutch),
                HotkeyAction::ToggleClutch,
            ),
        ];

        let mut triggered = Vec::new();
        ctx.input(|i| {
            if i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command {
                return;
            }
            for (opt_key, action) in mappings {
                if let Some(key) = opt_key {
                    if i.key_pressed(key) {
                        triggered.push(action);
                    }
                }
            }
        });

        if !triggered.is_empty() {
            for action in triggered {
                self.runtime.trigger_hotkey(action);
            }
            ctx.request_repaint();
        }
    }
}

fn key_name_to_egui_key(name: &str) -> Option<egui::Key> {
    let k = name.trim().to_ascii_lowercase();
    if k.len() == 1 {
        let ch = k.as_bytes()[0];
        if ch.is_ascii_lowercase() {
            return Some(match ch {
                b'a' => egui::Key::A,
                b'b' => egui::Key::B,
                b'c' => egui::Key::C,
                b'd' => egui::Key::D,
                b'e' => egui::Key::E,
                b'f' => egui::Key::F,
                b'g' => egui::Key::G,
                b'h' => egui::Key::H,
                b'i' => egui::Key::I,
                b'j' => egui::Key::J,
                b'k' => egui::Key::K,
                b'l' => egui::Key::L,
                b'm' => egui::Key::M,
                b'n' => egui::Key::N,
                b'o' => egui::Key::O,
                b'p' => egui::Key::P,
                b'q' => egui::Key::Q,
                b'r' => egui::Key::R,
                b's' => egui::Key::S,
                b't' => egui::Key::T,
                b'u' => egui::Key::U,
                b'v' => egui::Key::V,
                b'w' => egui::Key::W,
                b'x' => egui::Key::X,
                b'y' => egui::Key::Y,
                _ => egui::Key::Z,
            });
        }
        if ch.is_ascii_digit() {
            return Some(match ch {
                b'0' => egui::Key::Num0,
                b'1' => egui::Key::Num1,
                b'2' => egui::Key::Num2,
                b'3' => egui::Key::Num3,
                b'4' => egui::Key::Num4,
                b'5' => egui::Key::Num5,
                b'6' => egui::Key::Num6,
                b'7' => egui::Key::Num7,
                b'8' => egui::Key::Num8,
                _ => egui::Key::Num9,
            });
        }
    }

    match k.as_str() {
        "f1" => Some(egui::Key::F1),
        "f2" => Some(egui::Key::F2),
        "f3" => Some(egui::Key::F3),
        "f4" => Some(egui::Key::F4),
        "f5" => Some(egui::Key::F5),
        "f6" => Some(egui::Key::F6),
        "f7" => Some(egui::Key::F7),
        "f8" => Some(egui::Key::F8),
        "f9" => Some(egui::Key::F9),
        "f10" => Some(egui::Key::F10),
        "f11" => Some(egui::Key::F11),
        "f12" => Some(egui::Key::F12),
        "f13" => Some(egui::Key::F13),
        "f14" => Some(egui::Key::F14),
        "f15" => Some(egui::Key::F15),
        "f16" => Some(egui::Key::F16),
        "f17" => Some(egui::Key::F17),
        "f18" => Some(egui::Key::F18),
        "f19" => Some(egui::Key::F19),
        "f20" => Some(egui::Key::F20),
        "f21" => Some(egui::Key::F21),
        "f22" => Some(egui::Key::F22),
        "f23" => Some(egui::Key::F23),
        "f24" => Some(egui::Key::F24),
        "space" | "spacebar" => Some(egui::Key::Space),
        "enter" | "return" => Some(egui::Key::Enter),
        "tab" => Some(egui::Key::Tab),
        "esc" | "escape" => Some(egui::Key::Escape),
        "backspace" | "back" => Some(egui::Key::Backspace),
        "insert" | "ins" => Some(egui::Key::Insert),
        "delete" | "del" => Some(egui::Key::Delete),
        "home" => Some(egui::Key::Home),
        "end" => Some(egui::Key::End),
        "page up" | "pageup" | "pgup" => Some(egui::Key::PageUp),
        "page down" | "pagedown" | "pgdn" => Some(egui::Key::PageDown),
        "up" => Some(egui::Key::ArrowUp),
        "down" => Some(egui::Key::ArrowDown),
        "left" => Some(egui::Key::ArrowLeft),
        "right" => Some(egui::Key::ArrowRight),
        ";" | "semicolon" => Some(egui::Key::Semicolon),
        "=" | "equal" => Some(egui::Key::Equals),
        "plus" => Some(egui::Key::Plus),
        "," | "comma" => Some(egui::Key::Comma),
        "-" | "minus" => Some(egui::Key::Minus),
        "." | "period" => Some(egui::Key::Period),
        "/" | "slash" => Some(egui::Key::Slash),
        "`" | "grave" => Some(egui::Key::Backtick),
        "[" | "left bracket" => Some(egui::Key::OpenBracket),
        "\\" | "backslash" => Some(egui::Key::Backslash),
        "]" | "right bracket" => Some(egui::Key::CloseBracket),
        "'" | "quote" => Some(egui::Key::Quote),
        _ => None,
    }
}

impl eframe::App for VirtualTcuApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.capture_hwnd(ctx, frame);

        if self.bridge.quit_requested() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        if !self.startup_trimmed && self.started_at.elapsed() >= Duration::from_secs(2) {
            self.startup_trimmed = true;
            win32_shell::trim_working_set();
        }

        // Close button -> hide to tray unless user clicked "退出" in tray menu.
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.bridge.mark_hidden_to_tray(true);
            win32_shell::hide_to_tray(self.hwnd);
            return;
        }

        // Minimize button -> hide to tray instead of keeping taskbar item.
        if self.hwnd != 0
            && !self.bridge.is_hidden_to_tray()
            && win32_shell::is_minimized(self.hwnd)
        {
            self.bridge.mark_hidden_to_tray(true);
            win32_shell::hide_to_tray(self.hwnd);
            return;
        }

        if self.bridge.is_hidden_to_tray() {
            return;
        }

        self.handle_window_hotkeys(ctx);

        let is_live = self.runtime.is_live();
        let mode_str = self.runtime.mode().as_str().to_string();
        let (mode_cn, mode_rgb) = mode_display(&mode_str);
        let hud_visible = self.bridge.is_hud_visible();
        let udp_err = self.runtime.udp_error();

        egui::TopBottomPanel::top("header_and_tabs")
            .frame(
                egui::Frame::NONE
                    .fill(BG_CARD)
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .inner_margin(egui::Margin::symmetric(18, 12)),
            )
            .show(ctx, |ui| {
                let mut hud_btn_rect: Option<egui::Rect> = None;
                ui.horizontal(|ui| {
                    if is_live {
                        pill_badge(ui, "游戏中", ACCENT_GREEN_SOFT, ACCENT_GREEN_TEXT);
                    } else {
                        pill_badge(ui, "待机", WARN_AMBER_BG, WARN_AMBER_TEXT);
                    }

                    let mode_fg = egui::Color32::from_rgb(mode_rgb[0], mode_rgb[1], mode_rgb[2]);
                    pill_badge(ui, mode_cn, BG_SUBTLE, mode_fg);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let hud_btn = if hud_visible {
                            egui::Button::new(
                                egui::RichText::new("HUD：已显示")
                                    .color(ACCENT_GREEN_TEXT)
                                    .strong(),
                            )
                            .fill(ACCENT_GREEN_SOFT)
                            .stroke(egui::Stroke::new(1.0_f32, ACCENT_GREEN))
                        } else {
                            egui::Button::new(
                                egui::RichText::new("HUD：已关闭").color(TEXT_PRIMARY),
                            )
                            .fill(BG_SUBTLE)
                        };
                        let resp = ui.add(hud_btn);
                        hud_btn_rect = Some(resp.rect);
                        if resp.clicked() {
                            self.bridge.toggle_hud();
                        }
                    });
                });

                if let Some(btn_rect) = hud_btn_rect {
                    ui.add_space(2.0);
                    let (ver_row, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 16.0),
                        egui::Sense::hover(),
                    );
                    let link_rect = egui::Rect::from_min_max(
                        egui::pos2(btn_rect.left(), ver_row.top()),
                        egui::pos2(btn_rect.right(), ver_row.bottom()),
                    );
                    let link_resp = ui
                        .interact(
                            link_rect,
                            ui.id().with("header_version_link"),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(REPO_URL);
                    let ver_color = if link_resp.hovered() {
                        ACCENT_GREEN_TEXT
                    } else {
                        TEXT_MUTED
                    };
                    ui.painter().text(
                        link_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        concat!("v", env!("CARGO_PKG_VERSION")),
                        egui::FontId::new(11.0, egui::FontFamily::Monospace),
                        ver_color,
                    );
                    if link_resp.clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(REPO_URL));
                    }
                }

                if let Some(err) = udp_err {
                    ui.add_space(8.0);
                    pill_badge(ui, &err, DANGER_RED_BG, DANGER_RED);
                }

                ui.add_space(4.0);
                ui.separator();
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (tab, label) in TABS {
                        let selected = self.active_tab == tab;
                        let btn = if selected {
                            egui::Button::new(
                                egui::RichText::new(label)
                                    .color(ACCENT_GREEN_TEXT)
                                    .strong(),
                            )
                            .fill(ACCENT_GREEN_SOFT)
                            .stroke(egui::Stroke::new(1.0_f32, ACCENT_GREEN))
                        } else {
                            egui::Button::new(egui::RichText::new(label).color(TEXT_MUTED))
                                .fill(egui::Color32::TRANSPARENT)
                                .stroke(egui::Stroke::NONE)
                        };
                        if ui.add(btn).clicked() {
                            self.active_tab = tab;
                        }
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(BG_CANVAS)
                    .inner_margin(egui::Margin::symmetric(18, 16)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.active_tab {
                        Tab::Overview => overview::render_overview(ui, &self.runtime),
                        Tab::Config => {
                            if config_tab::render_config_tab(
                                ui,
                                &self.runtime,
                                &mut self.config_state,
                            ) {
                                self.runtime.sync_web_server_with_config();
                                self.advanced_state.sync_from_config(&self.runtime);
                                self.web_state.sync_from_config(&self.runtime);
                                self.logs_state.log_format =
                                    self.runtime.config().get_str("log_output_format", "bin.gz");
                            }
                        }
                        Tab::Advanced => advanced_tab::render_advanced_tab(
                            ui,
                            &self.runtime,
                            &mut self.advanced_state,
                        ),
                        Tab::WebTelemetry => web_tab::render_web_tab(
                            ui,
                            ctx,
                            &self.runtime,
                            &mut self.web_state,
                        ),
                        Tab::Logs => {
                            logs_tab::render_logs_tab(ui, &self.runtime, &mut self.logs_state)
                        }
                        Tab::About => {
                            if about_tab::render_about(ui, ctx, &self.runtime, &mut self.about_state)
                            {
                                self.advanced_state.sync_from_config(&self.runtime);
                                self.web_state.sync_from_config(&self.runtime);
                            }
                        }
                    });
            });

        ctx.request_repaint_after(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::key_name_to_egui_key;
    use eframe::egui;

    #[test]
    fn key_name_maps_to_egui_key() {
        assert_eq!(key_name_to_egui_key("f9"), Some(egui::Key::F9));
        assert_eq!(key_name_to_egui_key(" F10 "), Some(egui::Key::F10));
        assert_eq!(key_name_to_egui_key("f7"), Some(egui::Key::F7));
        assert_eq!(key_name_to_egui_key("f8"), Some(egui::Key::F8));
        assert_eq!(key_name_to_egui_key("a"), Some(egui::Key::A));
        assert_eq!(key_name_to_egui_key("space"), Some(egui::Key::Space));
        assert_eq!(key_name_to_egui_key("esc"), Some(egui::Key::Escape));
        assert_eq!(key_name_to_egui_key("unknown_key"), None);
    }
}
