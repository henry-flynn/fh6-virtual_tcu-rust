use eframe::egui;

use crate::runtime::TcuRuntime;
use crate::theme::{
    card_frame, card_title, pill_badge, ACCENT_GREEN, ACCENT_GREEN_SOFT, ACCENT_GREEN_TEXT,
    BG_SUBTLE, BORDER_SUBTLE, DANGER_RED, DANGER_RED_BG, TEXT_MUTED, TEXT_PRIMARY,
    WARN_AMBER_BG, WARN_AMBER_TEXT,
};

const FORMAT_OPTIONS: [(&str, &str); 6] = [
    ("bin.gz", "bin.gz（原始，最小）"),
    ("csv", "CSV（按比赛自动分段）"),
    ("csv_chart", "图表 HTML（.chart.html）"),
    ("json", "JSON（单数组）"),
    ("jsonl", "JSON Lines（逐行流式）"),
    ("summary", "Summary（统计摘要）"),
];

pub struct LogsTabState {
    pub record_mode: String,
    pub log_format: String,
    pub view: String,
    pub auto_scroll: bool,
    pub last_saved: Option<String>,
    pub conversion_msg: Option<(bool, String)>,
}

impl LogsTabState {
    pub fn from_runtime(runtime: &TcuRuntime) -> Self {
        let fmt = runtime.config().get_str("log_output_format", "bin.gz");
        Self {
            record_mode: "events".to_string(),
            log_format: fmt,
            view: "system".to_string(),
            auto_scroll: true,
            last_saved: None,
            conversion_msg: None,
        }
    }
}

pub fn render_logs_tab(ui: &mut egui::Ui, runtime: &TcuRuntime, state: &mut LogsTabState) {
    if let Some(notice) = runtime.take_conversion_notice() {
        state.conversion_msg = Some(notice);
    }

    let status = runtime.logger().status();
    let is_recording = status
        .get("recording")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let rec_mode = status.get("mode").and_then(|v| v.as_str()).unwrap_or("off");
    let packets = status.get("packets").and_then(|v| v.as_u64()).unwrap_or(0);
    let size_kb = status
        .get("size_kb")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let current_file = status
        .get("file")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| state.last_saved.clone())
        .unwrap_or_else(|| "尚未创建".to_string());

    card_frame().show(ui, |ui| {
        card_title(ui, "日志录制与保存");
        ui.add_space(10.0);

        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("状态：").color(TEXT_MUTED));
            if is_recording {
                pill_badge(ui, "录制中", DANGER_RED_BG, DANGER_RED);
            } else {
                pill_badge(ui, "已停止", BG_SUBTLE, TEXT_MUTED);
            }
            ui.add_space(12.0);
            ui.label(egui::RichText::new(format!("模式：{rec_mode}")).color(TEXT_PRIMARY));
            ui.add_space(12.0);
            ui.label(egui::RichText::new(format!("包数：{packets}")).color(TEXT_PRIMARY));
            ui.add_space(12.0);
            ui.label(egui::RichText::new(format!("大小：{size_kb:.1} KB")).color(TEXT_PRIMARY));
        });

        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!is_recording, |ui| {
                ui.radio_value(&mut state.record_mode, "events".to_string(), "记录（事件）");
                ui.radio_value(&mut state.record_mode, "all".to_string(), "记录（全部）");

                let selected_label = FORMAT_OPTIONS
                    .iter()
                    .find(|(v, _)| *v == state.log_format)
                    .map(|(_, l)| *l)
                    .unwrap_or("bin.gz（原始，最小）");

                egui::ComboBox::from_id_salt("log_fmt")
                    .selected_text(selected_label)
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        for (val, label) in FORMAT_OPTIONS {
                            ui.selectable_value(&mut state.log_format, val.to_string(), label);
                        }
                    });
            });

            if ui
                .add_enabled(
                    !is_recording,
                    egui::Button::new(
                        egui::RichText::new("开始录制")
                            .color(egui::Color32::WHITE)
                            .strong(),
                    )
                    .fill(ACCENT_GREEN),
                )
                .clicked()
            {
                state.conversion_msg = None;
                runtime.start_recording(&state.record_mode, &state.log_format);
            }

            if ui
                .add_enabled(
                    is_recording,
                    egui::Button::new(egui::RichText::new("停止并保存文件").color(DANGER_RED))
                        .fill(DANGER_RED_BG),
                )
                .clicked()
            {
                state.last_saved = runtime.stop_recording_save_file();
            }

            if ui
                .add_enabled(
                    is_recording,
                    egui::Button::new(
                        egui::RichText::new("停止并保存融合快照").color(WARN_AMBER_TEXT),
                    )
                    .fill(WARN_AMBER_BG),
                )
                .clicked()
            {
                state.last_saved = runtime.stop_recording_fusion_snapshot();
            }
        });

        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(format!("当前文件：{current_file}"))
                .size(12.0)
                .color(TEXT_MUTED),
        );
        ui.label(
            egui::RichText::new("保存至 logs/，达 10 MB 自动停止。「事件」仅关键瞬间，「全部」记录完整过程。")
                .size(11.5)
                .color(TEXT_MUTED),
        );
        if let Some((ok, msg)) = &state.conversion_msg {
            ui.add_space(4.0);
            pill_badge(
                ui,
                msg,
                if *ok { ACCENT_GREEN_SOFT } else { DANGER_RED_BG },
                if *ok { ACCENT_GREEN_TEXT } else { DANGER_RED },
            );
        }
    });

    ui.add_space(12.0);

    card_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut state.view, "system".to_string(), "系统日志");
            ui.selectable_value(&mut state.view, "telemetry".to_string(), "遥测日志");

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let scroll_lbl = if state.auto_scroll {
                    "自动滚动"
                } else {
                    "锁定滚动"
                };
                if ui.button(scroll_lbl).clicked() {
                    state.auto_scroll = !state.auto_scroll;
                }
                if state.view == "telemetry" {
                    let streaming = runtime.telemetry_stream_enabled();
                    let btn_txt = if streaming {
                        "遥测日志：开启"
                    } else {
                        "遥测日志：关闭"
                    };
                    let btn = if streaming {
                        egui::Button::new(
                            egui::RichText::new(btn_txt).color(ACCENT_GREEN_TEXT),
                        )
                        .fill(ACCENT_GREEN_SOFT)
                    } else {
                        egui::Button::new(btn_txt)
                    };
                    if ui.add(btn).clicked() {
                        runtime.set_telemetry_stream(!streaming);
                    }
                }
            });
        });

        ui.add_space(8.0);
        egui::Frame::NONE
            .fill(BG_SUBTLE)
            .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                let scroll = egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .auto_shrink([false, false])
                    .stick_to_bottom(state.auto_scroll);
                scroll.show(ui, |ui| {
                    if state.view == "system" {
                        let logs = runtime.system_logs();
                        if logs.is_empty() {
                            ui.label(
                                egui::RichText::new("等待系统事件中...")
                                    .monospace()
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            for (level, msg) in logs {
                                let color = match level.as_str() {
                                    "ERROR" => DANGER_RED,
                                    "WARN" => WARN_AMBER_TEXT,
                                    _ => TEXT_PRIMARY,
                                };
                                ui.label(egui::RichText::new(msg).monospace().size(12.0).color(color));
                            }
                        }
                    } else if !runtime.telemetry_stream_enabled() {
                        ui.label(
                            egui::RichText::new("遥测日志默认关闭。点击右上角「遥测日志：关闭」开启后显示实时遥测包。")
                                .monospace()
                                .color(TEXT_MUTED),
                        );
                    } else {
                        let lines = runtime.telemetry_lines();
                        if lines.is_empty() {
                            ui.label(
                                egui::RichText::new("等待游戏遥测包...")
                                    .monospace()
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            for line in lines {
                                ui.label(
                                    egui::RichText::new(line)
                                        .monospace()
                                        .size(12.0)
                                        .color(TEXT_PRIMARY),
                                );
                            }
                        }
                    }
                });
            });
    });
}
