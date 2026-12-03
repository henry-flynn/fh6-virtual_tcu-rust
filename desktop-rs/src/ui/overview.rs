use eframe::egui;

use crate::hud_state::mode_display;
use crate::runtime::TcuRuntime;
use crate::theme::{
    card_frame, card_title, pill_badge, ACCENT_GREEN, ACCENT_GREEN_SOFT, ACCENT_GREEN_TEXT,
    BG_SUBTLE, BORDER_SUBTLE, TEXT_MUTED, TEXT_PRIMARY,
};

struct ModeItem {
    id: &'static str,
    title: &'static str,
    tag: &'static str,
}

const MODES: [ModeItem; 5] = [
    ModeItem {
        id: "COMFORT",
        title: "日常",
        tag: "动态",
    },
    ModeItem {
        id: "RACE",
        title: "赛道",
        tag: "竞技",
    },
    ModeItem {
        id: "DRIFT",
        title: "漂移",
        tag: "甩尾",
    },
    ModeItem {
        id: "OFFROAD",
        title: "越野",
        tag: "拉力",
    },
    ModeItem {
        id: "MANUAL",
        title: "手动",
        tag: "关闭",
    },
];

pub fn render_overview(ui: &mut egui::Ui, runtime: &TcuRuntime) {
    let active_mode = runtime.mode().as_str().to_string();
    let hotkey = runtime
        .config()
        .get_str("hotkey_cycle_mode", "f9")
        .to_ascii_uppercase();

    card_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            card_title(ui, "驾驶模式");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                pill_badge(ui, &hotkey, BG_SUBTLE, TEXT_PRIMARY);
                ui.label(
                    egui::RichText::new("任意界面按")
                        .size(12.5)
                        .color(TEXT_MUTED),
                );
            });
        });

        ui.add_space(12.0);

        let available_w = ui.available_width();
        let col_gap = 12.0;
        let btn_w = ((available_w - col_gap) * 0.5).max(160.0);
        let btn_h = 54.0;

        for chunk in MODES.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = col_gap;
                for item in chunk {
                    let is_active = active_mode == item.id;
                    let (_, rgb) = mode_display(item.id);
                    let dot_color = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);

                    let (fill, stroke, title_color, tag_color) = if is_active {
                        (
                            ACCENT_GREEN,
                            egui::Stroke::new(1.5_f32, ACCENT_GREEN_TEXT),
                            egui::Color32::WHITE,
                            ACCENT_GREEN_SOFT,
                        )
                    } else {
                        (
                            BG_SUBTLE,
                            egui::Stroke::new(1.0_f32, BORDER_SUBTLE),
                            TEXT_PRIMARY,
                            TEXT_MUTED,
                        )
                    };

                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(btn_w, btn_h), egui::Sense::click());
                    if ui.is_rect_visible(rect) {
                        let actual_fill = if !is_active && resp.hovered() {
                            egui::Color32::from_rgb(0xE2, 0xE8, 0xF0)
                        } else {
                            fill
                        };
                        ui.painter()
                            .rect_filled(rect, egui::CornerRadius::same(9), actual_fill);
                        ui.painter().rect_stroke(
                            rect,
                            egui::CornerRadius::same(9),
                            stroke,
                            egui::StrokeKind::Inside,
                        );

                        let center_y = rect.center().y;
                        let dot_x = rect.left() + 20.0;
                        ui.painter().circle_filled(
                            egui::pos2(dot_x, center_y),
                            5.0,
                            if is_active { egui::Color32::WHITE } else { dot_color },
                        );

                        let text = format!("{} · {}", item.title, item.tag);
                        ui.painter().text(
                            egui::pos2(dot_x + 14.0, center_y),
                            egui::Align2::LEFT_CENTER,
                            text,
                            egui::FontId::new(15.0, egui::FontFamily::Proportional),
                            title_color,
                        );

                        if is_active {
                            ui.painter().text(
                                egui::pos2(rect.right() - 16.0, center_y),
                                egui::Align2::RIGHT_CENTER,
                                "当前",
                                egui::FontId::new(12.0, egui::FontFamily::Proportional),
                                tag_color,
                            );
                        }
                    }

                    if resp.clicked() {
                        runtime.set_mode(item.id);
                    }
                }
            });
            ui.add_space(10.0);
        }
    });
}
