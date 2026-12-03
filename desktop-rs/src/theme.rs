use std::fs;
use std::ptr::{null, null_mut};
use std::sync::Arc;

use eframe::egui;
use eframe::egui::epaint::Shadow;
use eframe::egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke, TextStyle, Visuals};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileSizeEx, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, FILE_MAP_READ, PAGE_READONLY,
};

pub const BG_CANVAS: Color32 = Color32::from_rgb(0xF4, 0xF6, 0xF9);
pub const BG_CARD: Color32 = Color32::WHITE;
pub const BG_SUBTLE: Color32 = Color32::from_rgb(0xF8, 0xFA, 0xFC);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0xE2, 0xE8, 0xF0);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0x0F, 0x17, 0x2A);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x64, 0x74, 0x8B);
pub const ACCENT_GREEN: Color32 = Color32::from_rgb(0x16, 0xA3, 0x4A);
pub const ACCENT_GREEN_SOFT: Color32 = Color32::from_rgb(0xDC, 0xFC, 0xE7);
pub const ACCENT_GREEN_TEXT: Color32 = Color32::from_rgb(0x15, 0x80, 0x3D);
pub const WARN_AMBER_BG: Color32 = Color32::from_rgb(0xFE, 0xF3, 0xC7);
pub const WARN_AMBER_TEXT: Color32 = Color32::from_rgb(0xB4, 0x53, 0x09);
pub const DANGER_RED: Color32 = Color32::from_rgb(0xDC, 0x26, 0x26);
pub const DANGER_RED_BG: Color32 = Color32::from_rgb(0xFE, 0xE2, 0xE2);

const GENERIC_READ_ACCESS: u32 = 0x8000_0000;

/// Maps a system font file read-only into the process address space so it resides
/// in shared file-backed pages rather than Private Working Set heap memory.
pub fn map_system_font(candidates: &[&str]) -> Option<&'static [u8]> {
    for &path in candidates {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let file = CreateFileW(
                wide.as_ptr(),
                GENERIC_READ_ACCESS,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            );
            if file == INVALID_HANDLE_VALUE || file.is_null() {
                continue;
            }
            let mut size: i64 = 0;
            if GetFileSizeEx(file, &mut size) == 0 || size <= 0 {
                CloseHandle(file);
                continue;
            }
            let mapping = CreateFileMappingW(file, null(), PAGE_READONLY, 0, 0, null());
            CloseHandle(file);
            if mapping.is_null() {
                continue;
            }
            let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
            CloseHandle(mapping);
            if view.Value.is_null() {
                continue;
            }
            return Some(std::slice::from_raw_parts(
                view.Value as *const u8,
                size as usize,
            ));
        }
    }
    None
}

pub fn install_fonts_and_theme(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        ("msyh", r"C:\Windows\Fonts\msyh.ttc"),
        ("simhei", r"C:\Windows\Fonts\simhei.ttf"),
        ("simsun", r"C:\Windows\Fonts\simsun.ttc"),
    ];
    for (name, path) in candidates {
        let font_data = if let Some(bytes) = map_system_font(&[path]) {
            Some(FontData::from_static(bytes))
        } else if let Ok(bytes) = fs::read(path) {
            Some(FontData::from_owned(bytes))
        } else {
            None
        };
        if let Some(data) = font_data {
            fonts.font_data.insert(name.to_string(), Arc::new(data));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, name.to_string());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push(name.to_string());
            break;
        }
    }
    ctx.set_fonts(fonts);

    let mut visuals = Visuals::light();
    visuals.window_fill = BG_CANVAS;
    visuals.panel_fill = BG_CANVAS;
    visuals.faint_bg_color = BG_SUBTLE;
    visuals.extreme_bg_color = Color32::WHITE;
    visuals.code_bg_color = Color32::from_rgb(0xF1, 0xF5, 0xF9);
    visuals.selection.bg_fill = ACCENT_GREEN_SOFT;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_GREEN);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.window_shadow = Shadow::NONE;
    visuals.popup_shadow = Shadow {
        offset: [0, 2],
        blur: 8,
        spread: 0,
        color: Color32::from_black_alpha(18),
    };

    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.weak_bg_fill = BG_SUBTLE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(0xF1, 0xF5, 0xF9);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(0xF1, 0xF5, 0xF9);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(7);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0xE2, 0xE8, 0xF0);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0xE2, 0xE8, 0xF0);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x94, 0xA3, 0xB8));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(7);

    visuals.widgets.active.bg_fill = ACCENT_GREEN_SOFT;
    visuals.widgets.active.weak_bg_fill = ACCENT_GREEN_SOFT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_GREEN);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, ACCENT_GREEN_TEXT);
    visuals.widgets.active.corner_radius = CornerRadius::same(7);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.slider_width = 220.0;
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(17.0, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(14.0, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(13.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(12.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(12.5, FontFamily::Monospace),
    );
    ctx.set_style(style);
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(16))
}

pub fn card_title(ui: &mut egui::Ui, title: &str) {
    ui.label(
        egui::RichText::new(title)
            .size(15.5)
            .strong()
            .color(TEXT_PRIMARY),
    );
}

pub fn pill_badge(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(12.0).strong().color(fg));
        });
}

pub fn toggle_switch(ui: &mut egui::Ui, checked: &mut bool) -> egui::Response {
    let desired_size = ui.spacing().interact_size.y * egui::vec2(1.85, 0.95);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, egui::Sense::click());
    if response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(response.id, *checked);
        let radius = 0.5 * rect.height();
        let bg = if *checked {
            ACCENT_GREEN
        } else {
            Color32::from_rgb(0xCB, 0xD5, 0xE1)
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius as u8), bg);
        let circle_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
        let center = egui::pos2(circle_x, rect.center().y);
        ui.painter()
            .circle_filled(center, 0.72 * radius, Color32::WHITE);
    }
    response
}

pub fn info_icon_tooltip(ui: &mut egui::Ui, hint: &str) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(15.0, 15.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let color = if response.hovered() {
            ACCENT_GREEN_TEXT
        } else {
            TEXT_MUTED
        };
        ui.painter()
            .circle_stroke(rect.center(), 6.2, Stroke::new(1.0_f32, color));
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "i",
            FontId::new(10.0, FontFamily::Proportional),
            color,
        );
    }
    response.on_hover_text(hint);
}

#[cfg(test)]
mod tests {
    use super::map_system_font;

    #[test]
    fn maps_windows_system_font_read_only() {
        let slice = map_system_font(&[
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\segoeui.ttf",
        ]);
        assert!(slice.is_some_and(|b| !b.is_empty()));
    }
}
