use eframe::egui;
use virtual_tcu::paths;

use crate::runtime::TcuRuntime;
use crate::theme::{
    card_frame, card_title, pill_badge, ACCENT_GREEN, ACCENT_GREEN_SOFT, ACCENT_GREEN_TEXT,
    BG_SUBTLE, BORDER_SUBTLE, DANGER_RED, DANGER_RED_BG, TEXT_MUTED, TEXT_PRIMARY,
};

pub struct AboutTabState {
    pub show_export_modal: bool,
    pub export_json: String,
    pub export_copied: bool,
    pub show_import_modal: bool,
    pub import_json: String,
    pub import_msg: Option<(bool, String)>,
}

impl AboutTabState {
    pub fn new() -> Self {
        Self {
            show_export_modal: false,
            export_json: String::new(),
            export_copied: false,
            show_import_modal: false,
            import_json: String::new(),
            import_msg: None,
        }
    }
}

pub fn render_about(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    runtime: &TcuRuntime,
    state: &mut AboutTabState,
) -> bool {
    let data_dir = paths::user_data_dir();
    let mut imported = false;

    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(
            egui::RichText::new("Virtual TCU Rust")
                .size(20.0)
                .strong()
                .color(TEXT_PRIMARY),
        );

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(10.0);

        ui.label(
            egui::RichText::new("面向《极限竞速：地平线 6》的外部自适应变速箱控制器。配置、档案学习与回放日志均直接保存在本地。")
                .size(13.5)
                .color(TEXT_PRIMARY),
        );

        ui.add_space(14.0);
        card_title(ui, "本地存储路径");
        ui.add_space(6.0);
        egui::Frame::NONE
            .fill(BG_SUBTLE)
            .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(data_dir.display().to_string())
                        .monospace()
                        .size(12.5)
                        .color(TEXT_PRIMARY),
                );
            });
    });

    ui.add_space(12.0);

    // Export / Import Config
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        card_title(ui, "配置导出 / 导入");
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("将当前调校导出为 JSON 分享，或粘贴他人配置导入。")
                .size(12.0)
                .color(TEXT_MUTED),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("导出配置").clicked() {
                state.export_json = runtime.export_config_json();
                state.export_copied = false;
                state.show_export_modal = true;
            }
            if ui.button("导入配置").clicked() {
                state.import_json.clear();
                state.import_msg = None;
                state.show_import_modal = true;
            }
        });
    });

    ui.add_space(12.0);

    // Credits & License Statement
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        card_title(ui, "声明与致谢");
        ui.add_space(8.0);

        let authors = [
            ("原始项目作者：", "https://github.com/Quirrel-zh"),
            ("牵引力交叉升档算法作者：", "https://github.com/qq00qq00"),
            (
                "变速箱类型自动检测&降档补油更新作者：",
                "https://github.com/DistantSK",
            ),
            ("Rust 改写工程作者：", "https://github.com/henry-flynn"),
        ];
        for (idx, (label, url)) in authors.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(egui::RichText::new(*label).size(13.0).color(TEXT_PRIMARY));
                ui.hyperlink_to(egui::RichText::new(*url).size(13.0), *url);
            });
            if idx + 1 < authors.len() {
                ui.add_space(4.0);
            }
        }

        ui.add_space(8.0);
        ui.label(
            egui::RichText::new("本项目遵循 GNU AGPL-3.0 开源许可证。")
                .size(13.0)
                .color(TEXT_PRIMARY),
        );
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new("前/后端架构设计、代码实现、内存与交互优化由 Google Antigravity 贡献完成。")
                .size(13.0)
                .color(TEXT_MUTED),
        );
    });

    if state.show_export_modal {
        let mut open = true;
        egui::Window::new("导出配置 JSON")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(520.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut state.export_json)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY),
                        );
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("复制到剪贴板")
                                    .color(egui::Color32::WHITE)
                                    .strong(),
                            )
                            .fill(ACCENT_GREEN),
                        )
                        .clicked()
                    {
                        ctx.copy_text(state.export_json.clone());
                        state.export_copied = true;
                    }
                    if state.export_copied {
                        pill_badge(ui, "已复制到剪贴板", ACCENT_GREEN_SOFT, ACCENT_GREEN_TEXT);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("关闭").clicked() {
                            state.show_export_modal = false;
                        }
                    });
                });
            });
        if !open {
            state.show_export_modal = false;
        }
    }

    if state.show_import_modal {
        let mut open = true;
        egui::Window::new("导入配置 JSON")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.label(egui::RichText::new("请粘贴配置 JSON：").color(TEXT_MUTED));
                egui::ScrollArea::vertical()
                    .max_height(260.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut state.import_json)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY)
                                .desired_rows(10),
                        );
                    });
                if let Some((ok, msg)) = &state.import_msg {
                    ui.add_space(6.0);
                    pill_badge(
                        ui,
                        msg,
                        if *ok { ACCENT_GREEN_SOFT } else { DANGER_RED_BG },
                        if *ok { ACCENT_GREEN_TEXT } else { DANGER_RED },
                    );
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("确认导入")
                                    .color(egui::Color32::WHITE)
                                    .strong(),
                            )
                            .fill(ACCENT_GREEN),
                        )
                        .clicked()
                    {
                        match runtime.import_config_json(&state.import_json) {
                            Ok(()) => {
                                imported = true;
                                state.import_msg = Some((true, "配置已导入".to_string()));
                            }
                            Err(err) => {
                                state.import_msg = Some((false, err));
                            }
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("取消").clicked() {
                            state.show_import_modal = false;
                        }
                    });
                });
            });
        if !open {
            state.show_import_modal = false;
        }
    }

    imported
}
