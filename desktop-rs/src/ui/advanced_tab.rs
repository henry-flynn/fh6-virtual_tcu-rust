use eframe::egui;
use serde_json::json;

use crate::runtime::TcuRuntime;
use crate::theme::{
    card_frame, card_title, pill_badge, toggle_switch, ACCENT_GREEN, ACCENT_GREEN_SOFT,
    ACCENT_GREEN_TEXT, DANGER_RED, DANGER_RED_BG, TEXT_MUTED, TEXT_PRIMARY,
};
use crate::ui::config_tab::{render_slider_row, SliderSpec};

const ADVANCED_SLIDERS: [SliderSpec; 11] = [
    SliderSpec {
        key: "comfort_up_idle",
        label: "日常怠速升档",
        min: 20,
        max: 70,
        step: 1,
        default: 40,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "comfort_up_mid",
        label: "日常中负荷升档",
        min: 30,
        max: 85,
        step: 1,
        default: 58,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "dynamic_up_idle",
        label: "运动怠速升档",
        min: 30,
        max: 80,
        step: 1,
        default: 42,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "dynamic_up_mid",
        label: "运动中负荷升档",
        min: 40,
        max: 90,
        step: 1,
        default: 58,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "race_up_idle",
        label: "赛道怠速（回退）",
        min: 40,
        max: 90,
        step: 1,
        default: 70,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "race_up_mid",
        label: "赛道中负荷（回退）",
        min: 50,
        max: 95,
        step: 1,
        default: 80,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "kickdown_pedal",
        label: "Kickdown 油门",
        min: 50,
        max: 100,
        step: 1,
        default: 78,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "kickdown_rpm",
        label: "Kickdown 转速",
        min: 30,
        max: 80,
        step: 1,
        default: 50,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "coast_down_rpm",
        label: "滑行降档转速",
        min: 10,
        max: 50,
        step: 1,
        default: 28,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "drift_up",
        label: "漂移升档",
        min: 70,
        max: 99,
        step: 1,
        default: 92,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "drift_down",
        label: "漂移降档",
        min: 40,
        max: 85,
        step: 1,
        default: 65,
        suffix: "%",
        hint: None,
    },
];

const CLUTCH_SLIDERS: [SliderSpec; 3] = [
    SliderSpec {
        key: "clutch_pre_ms",
        label: "预压 ms",
        min: 0,
        max: 100,
        step: 1,
        default: 20,
        suffix: " ms",
        hint: None,
    },
    SliderSpec {
        key: "clutch_overlap_ms",
        label: "重叠 ms",
        min: 20,
        max: 100,
        step: 1,
        default: 55,
        suffix: " ms",
        hint: None,
    },
    SliderSpec {
        key: "clutch_release_ms",
        label: "松开 ms",
        min: 0,
        max: 100,
        step: 1,
        default: 25,
        suffix: " ms",
        hint: None,
    },
];

const BLIP_SLIDERS: [SliderSpec; 1] = [SliderSpec {
    key: "blip_ms",
    label: "补油时长 ms",
    min: 0,
    max: 150,
    step: 1,
    default: 70,
    suffix: " ms",
    hint: None,
}];

pub struct AdvancedTabState {
    pub udp_port_draft: String,
    pub udp_hub_enabled_draft: bool,
    pub udp_hub_targets_draft: String,
    pub network_msg: Option<(bool, String)>,

    pub shift_up_draft: String,
    pub shift_down_draft: String,
    pub throttle_key_draft: String,
    pub clutch_key_draft: String,
    pub blip_key_draft: String,
    pub hk_mode_draft: String,
    pub hk_snap_draft: String,
    pub hk_relearn_draft: String,
    pub hk_clutch_draft: String,
}

impl AdvancedTabState {
    pub fn from_runtime(runtime: &TcuRuntime) -> Self {
        let cfg = runtime.config();
        Self {
            udp_port_draft: cfg.get_i64("udp_port", 5555).to_string(),
            udp_hub_enabled_draft: cfg.get_bool("udp_hub_enabled", false),
            udp_hub_targets_draft: cfg.get_str("udp_hub_targets", ""),
            network_msg: None,
            shift_up_draft: cfg.get_str("shift_key_up", "e"),
            shift_down_draft: cfg.get_str("shift_key_down", "q"),
            throttle_key_draft: cfg.get_str("throttle_key", "w"),
            clutch_key_draft: cfg.get_str("clutch_key", "shift"),
            blip_key_draft: cfg.get_str("blip_key", "w"),
            hk_mode_draft: cfg.get_str("hotkey_cycle_mode", "f9"),
            hk_snap_draft: cfg.get_str("hotkey_snapshot", "f8"),
            hk_relearn_draft: cfg.get_str("hotkey_crossover_relearn", "f7"),
            hk_clutch_draft: cfg.get_str("hotkey_toggle_clutch", "f10"),
        }
    }

    pub fn sync_from_config(&mut self, runtime: &TcuRuntime) {
        let cfg = runtime.config();
        self.udp_port_draft = cfg.get_i64("udp_port", 5555).to_string();
        self.udp_hub_enabled_draft = cfg.get_bool("udp_hub_enabled", false);
        self.udp_hub_targets_draft = cfg.get_str("udp_hub_targets", "");
        self.shift_up_draft = cfg.get_str("shift_key_up", "e");
        self.shift_down_draft = cfg.get_str("shift_key_down", "q");
        self.throttle_key_draft = cfg.get_str("throttle_key", "w");
        self.clutch_key_draft = cfg.get_str("clutch_key", "shift");
        self.blip_key_draft = cfg.get_str("blip_key", "w");
        self.hk_mode_draft = cfg.get_str("hotkey_cycle_mode", "f9");
        self.hk_snap_draft = cfg.get_str("hotkey_snapshot", "f8");
        self.hk_relearn_draft = cfg.get_str("hotkey_crossover_relearn", "f7");
        self.hk_clutch_draft = cfg.get_str("hotkey_toggle_clutch", "f10");
    }
}

fn key_input_row(
    ui: &mut egui::Ui,
    label: &str,
    buf: &mut String,
    placeholder: &str,
    on_commit: impl FnOnce(&str),
) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).size(13.5).color(TEXT_PRIMARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(buf)
                    .desired_width(120.0)
                    .hint_text(placeholder),
            );
            if resp.lost_focus() || (resp.changed() && !buf.trim().is_empty()) {
                on_commit(buf);
            }
        });
    });
}

pub fn render_advanced_tab(
    ui: &mut egui::Ui,
    runtime: &TcuRuntime,
    state: &mut AdvancedTabState,
) {
    let cfg = runtime.config();

    // 1. UDP Telemetry Port & Forwarding (NO WebHost / WebPort)
    card_frame().show(ui, |ui| {
        card_title(ui, "遥测端口与转发");
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("UDP 端口需与游戏内「Car Dash」遥测发送端口一致（默认 5555）。修改后点击「确定并应用」立即生效。")
                .size(12.0)
                .color(TEXT_MUTED),
        );
        ui.add_space(10.0);

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("遥测 UDP 端口").size(13.5).color(TEXT_PRIMARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut state.udp_port_draft)
                        .desired_width(120.0)
                        .hint_text("5555"),
                );
            });
        });
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("转发遥测给设备").size(13.5).color(TEXT_PRIMARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                toggle_switch(ui, &mut state.udp_hub_enabled_draft);
            });
        });
        if state.udp_hub_enabled_draft {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("转发目标（host:port）")
                        .size(13.5)
                        .color(TEXT_PRIMARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut state.udp_hub_targets_draft)
                            .desired_width(240.0)
                            .hint_text("127.0.0.1:5300"),
                    );
                });
            });
            ui.label(
                egui::RichText::new("多个目标可用英文逗号分隔；不能指向当前 UDP 输入端口。")
                    .size(11.5)
                    .color(TEXT_MUTED),
            );
        }

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new("确定并应用")
                            .color(egui::Color32::WHITE)
                            .strong(),
                    )
                    .fill(ACCENT_GREEN),
                )
                .clicked()
            {
                match runtime.apply_udp_settings(
                    &state.udp_port_draft,
                    state.udp_hub_enabled_draft,
                    &state.udp_hub_targets_draft,
                ) {
                    Ok(()) => {
                        state.network_msg = Some((true, "网络设置已生效".to_string()));
                    }
                    Err(err) => {
                        state.network_msg = Some((false, err));
                    }
                }
            }
            if let Some((ok, msg)) = &state.network_msg {
                pill_badge(
                    ui,
                    msg,
                    if *ok { ACCENT_GREEN_SOFT } else { DANGER_RED_BG },
                    if *ok { ACCENT_GREEN_TEXT } else { DANGER_RED },
                );
            }
        });
    });

    ui.add_space(12.0);

    // 2. Shift Keys & Throttle Key
    card_frame().show(ui, |ui| {
        card_title(ui, "换挡键位与油门键");
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("与游戏内按键一致；油门键用于 F7 停车重学时探测断油转速。")
                .size(12.0)
                .color(TEXT_MUTED),
        );
        ui.add_space(8.0);
        key_input_row(ui, "升挡", &mut state.shift_up_draft, "e", |v| {
            cfg.set("shift_key_up", json!(v));
            runtime.refresh_shift_keys();
        });
        key_input_row(ui, "降挡", &mut state.shift_down_draft, "q", |v| {
            cfg.set("shift_key_down", json!(v));
            runtime.refresh_shift_keys();
        });
        key_input_row(ui, "油门键", &mut state.throttle_key_draft, "w", |v| {
            cfg.set("throttle_key", json!(v));
        });
    });

    ui.add_space(12.0);

    // 4. Clutch Assist & Rev Blip
    card_frame().show(ui, |ui| {
        card_title(ui, "离合辅助与降档补油");
        ui.add_space(8.0);

        let mut clutch_assist = cfg.get_bool("feat_clutch_assist", false);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("离合辅助（实验性）")
                        .size(13.5)
                        .color(TEXT_PRIMARY),
                );
                ui.label(
                    egui::RichText::new("换挡前按下离合键，仅适用于「手动含离合」模式。")
                        .size(11.5)
                        .color(TEXT_MUTED),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if toggle_switch(ui, &mut clutch_assist).changed() {
                    cfg.set("feat_clutch_assist", json!(clutch_assist));
                }
            });
        });
        key_input_row(ui, "离合键", &mut state.clutch_key_draft, "shift", |v| {
            cfg.set("clutch_key", json!(v));
        });
        for s in &CLUTCH_SLIDERS {
            render_slider_row(ui, runtime, s);
        }

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(8.0);

        key_input_row(ui, "补油键", &mut state.blip_key_draft, "w", |v| {
            cfg.set("blip_key", json!(v));
        });
        for s in &BLIP_SLIDERS {
            render_slider_row(ui, runtime, s);
        }
    });

    ui.add_space(12.0);

    // 5. Hotkeys
    card_frame().show(ui, |ui| {
        card_title(ui, "全局热键");
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("修改热键后请点击「保存并重启后端」生效。")
                .size(12.0)
                .color(TEXT_MUTED),
        );
        ui.add_space(8.0);
        key_input_row(ui, "切换模式", &mut state.hk_mode_draft, "f9", |v| {
            cfg.set("hotkey_cycle_mode", json!(v));
        });
        key_input_row(ui, "手动快照", &mut state.hk_snap_draft, "f8", |v| {
            cfg.set("hotkey_snapshot", json!(v));
        });
        key_input_row(
            ui,
            "牵引力交叉升档重学",
            &mut state.hk_relearn_draft,
            "f7",
            |v| {
                cfg.set("hotkey_crossover_relearn", json!(v));
            },
        );
        key_input_row(ui, "切换离合辅助", &mut state.hk_clutch_draft, "f10", |v| {
            cfg.set("hotkey_toggle_clutch", json!(v));
        });
        ui.label(
            egui::RichText::new("停车时按 F7：清除当前车齿比、功率曲线和断油数据并自动重测断油转速；车辆移动时自动中止。")
                .size(11.5)
                .color(TEXT_MUTED),
        );
        ui.add_space(8.0);
        if ui.button("保存并重启后端").clicked() {
            runtime.restart();
        }
    });

    ui.add_space(12.0);

    // 5. Full Mode Tuning (always expanded)
    card_frame().show(ui, |ui| {
        card_title(ui, "驾驶模式 — 完整调校");
        ui.add_space(10.0);
        for (idx, s) in ADVANCED_SLIDERS.iter().enumerate() {
            render_slider_row(ui, runtime, s);
            if idx + 1 < ADVANCED_SLIDERS.len() {
                ui.add_space(6.0);
            }
        }
    });
}
