use eframe::egui;
use virtual_tcu::config::web_bind::resolve_bind;

use crate::runtime::TcuRuntime;
use crate::theme::{
    card_frame, card_title, pill_badge, toggle_switch, ACCENT_GREEN, ACCENT_GREEN_SOFT,
    ACCENT_GREEN_TEXT, BG_SUBTLE, BORDER_SUBTLE, DANGER_RED, DANGER_RED_BG, TEXT_MUTED,
    TEXT_PRIMARY,
};

pub struct WebTabState {
    pub port_draft: String,
    pub status_msg: Option<(bool, String)>,
    pub copied_hint: Option<String>,
}

impl WebTabState {
    pub fn from_runtime(runtime: &TcuRuntime) -> Self {
        let (_, port) = resolve_bind(runtime.config());
        Self {
            port_draft: port.to_string(),
            status_msg: None,
            copied_hint: None,
        }
    }

    pub fn sync_from_config(&mut self, runtime: &TcuRuntime) {
        let (_, port) = resolve_bind(runtime.config());
        self.port_draft = port.to_string();
    }
}

fn render_endpoint_row(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    label: &str,
    url: &str,
    clickable_link: bool,
    copied_hint: &mut Option<String>,
) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).size(13.0).color(TEXT_MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("复制").clicked() {
                ctx.copy_text(url.to_string());
                *copied_hint = Some(format!("已复制 {url}"));
            }
            if clickable_link {
                ui.hyperlink_to(egui::RichText::new(url).monospace().size(12.5), url);
            } else {
                ui.label(
                    egui::RichText::new(url)
                        .monospace()
                        .size(12.5)
                        .color(TEXT_MUTED),
                );
            }
        });
    });
}

pub fn render_web_tab(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    runtime: &TcuRuntime,
    state: &mut WebTabState,
) {
    let running = runtime.web_running();
    let mut enabled = runtime.config().get_bool("web_enabled", false);

    // 1. Service Toggle Card
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            card_title(ui, "WEB 遥测服务");
            ui.add_space(6.0);
            if running {
                pill_badge(ui, "运行中", ACCENT_GREEN_SOFT, ACCENT_GREEN_TEXT);
            } else {
                pill_badge(ui, "已关闭", BG_SUBTLE, TEXT_MUTED);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if toggle_switch(ui, &mut enabled).changed() {
                    state.copied_hint = None;
                    match runtime.set_web_enabled(enabled) {
                        Ok(()) => {
                            state.sync_from_config(runtime);
                            state.status_msg = Some((
                                true,
                                if enabled {
                                    "WEB 遥测服务已开启".to_string()
                                } else {
                                    "WEB 遥测服务已关闭".to_string()
                                },
                            ));
                        }
                        Err(err) => {
                            state.status_msg = Some((false, err));
                        }
                    }
                }
            });
        });
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(
                "开启后可通过本机浏览器实时查看原版 Web 遥测仪表盘与调校界面（仅限本机 127.0.0.1 访问）；默认关闭，不占用端口与额外后台内存。",
            )
            .size(12.0)
            .color(TEXT_MUTED),
        );

        if let Some((ok, msg)) = &state.status_msg {
            ui.add_space(8.0);
            pill_badge(
                ui,
                msg,
                if *ok { ACCENT_GREEN_SOFT } else { DANGER_RED_BG },
                if *ok { ACCENT_GREEN_TEXT } else { DANGER_RED },
            );
        } else if let Some(err) = runtime.web_error() {
            ui.add_space(8.0);
            pill_badge(ui, &err, DANGER_RED_BG, DANGER_RED);
        }
    });

    ui.add_space(12.0);

    // 2. Output Address & Port Card
    let (_, active_port) = runtime
        .web_bound_addr()
        .unwrap_or_else(|| resolve_bind(runtime.config()));
    let local_url = format!("http://127.0.0.1:{active_port}");
    let ws_url = format!("ws://127.0.0.1:{active_port}/ws");

    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            card_title(ui, "输出地址与端口");
            if !running {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    pill_badge(ui, "服务未启动", BG_SUBTLE, TEXT_MUTED);
                });
            }
        });
        ui.add_space(10.0);

        egui::Frame::NONE
            .fill(BG_SUBTLE)
            .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());

                render_endpoint_row(
                    ui,
                    ctx,
                    "本机访问地址",
                    &local_url,
                    running,
                    &mut state.copied_hint,
                );
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("监听地址").size(13.0).color(TEXT_MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new("127.0.0.1（仅本机）")
                                .monospace()
                                .size(12.5)
                                .color(TEXT_PRIMARY),
                        );
                    });
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("输出端口").size(13.0).color(TEXT_MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(active_port.to_string())
                                .monospace()
                                .strong()
                                .size(13.0)
                                .color(TEXT_PRIMARY),
                        );
                    });
                });

                ui.add_space(4.0);
                render_endpoint_row(
                    ui,
                    ctx,
                    "WebSocket 路径",
                    &ws_url,
                    false,
                    &mut state.copied_hint,
                );
            });

        if let Some(hint) = &state.copied_hint {
            ui.add_space(8.0);
            pill_badge(ui, hint, ACCENT_GREEN_SOFT, ACCENT_GREEN_TEXT);
        }
    });

    ui.add_space(12.0);

    // 3. Port Settings Card
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        card_title(ui, "端口设置");
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                "端口范围 1024–65535（默认 8765）；修改后点击「保存并应用」写入配置，服务开启时会自动平滑重新绑定。",
            )
            .size(12.0)
            .color(TEXT_MUTED),
        );
        ui.add_space(10.0);

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("WEB 输出端口").size(13.5).color(TEXT_PRIMARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut state.port_draft)
                        .desired_width(140.0)
                        .hint_text("8765"),
                );
            });
        });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new("保存并应用")
                            .color(egui::Color32::WHITE)
                            .strong(),
                    )
                    .fill(ACCENT_GREEN),
                )
                .clicked()
            {
                state.copied_hint = None;
                match runtime.apply_web_settings(&state.port_draft) {
                    Ok(()) => {
                        state.sync_from_config(runtime);
                        state.status_msg = Some((
                            true,
                            if runtime.web_running() {
                                "WEB 端口已更新并生效".to_string()
                            } else {
                                "WEB 端口已保存（开启服务后生效）".to_string()
                            },
                        ));
                    }
                    Err(err) => {
                        state.status_msg = Some((false, err));
                    }
                }
            }
        });
    });
}
