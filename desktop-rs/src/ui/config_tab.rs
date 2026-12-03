use eframe::egui;
use serde_json::json;

use crate::runtime::TcuRuntime;
use crate::theme::{
    card_frame, card_title, info_icon_tooltip, toggle_switch, DANGER_RED, DANGER_RED_BG,
    TEXT_MUTED, TEXT_PRIMARY,
};

struct ToggleSpec {
    key: &'static str,
    title: &'static str,
    hint: &'static str,
    default: bool,
}

const TOGGLES: [ToggleSpec; 13] = [
    ToggleSpec {
        key: "feat_cornering_lock",
        title: "弯道锁定",
        hint: "转弯时禁止升档，避免弯道过早换挡。",
        default: true,
    },
    ToggleSpec {
        key: "feat_launch_control",
        title: "弹射控制",
        hint: "1 档静止踩刹车+大油门准备弹射，松刹车后全力起步。",
        default: true,
    },
    ToggleSpec {
        key: "feat_brake_curve",
        title: "制动曲线",
        hint: "区分急刹与轻拖刹车，减少无意义的制动降档。",
        default: true,
    },
    ToggleSpec {
        key: "feat_drivetrain_aware",
        title: "驱动形式感知",
        hint: "按前驱/后驱/四驱调整 Kickdown，后驱打滑时低档位自动升档救牵引。",
        default: true,
    },
    ToggleSpec {
        key: "feat_shift_advisor",
        title: "换挡建议（手动）",
        hint: "仅在手动模式下显示升/降档建议，不自动换挡。",
        default: true,
    },
    ToggleSpec {
        key: "feat_engine_brake",
        title: "发动机制动（下坡）",
        hint: "下坡收油滑行时自动降档，利用发动机制动。",
        default: true,
    },
    ToggleSpec {
        key: "feat_power_curve",
        title: "功率曲线学习",
        hint: "按车学习扭矩与功率曲线，赛道/越野模式用最佳升档点。",
        default: true,
    },
    ToggleSpec {
        key: "feat_crossover_upshift",
        title: "牵引力交叉升档",
        hint: "车辆学习成熟后，用牵引力交叉点决定升档时机（需开启功率曲线）；全油门升档滑块退为早换下限。",
        default: true,
    },
    ToggleSpec {
        key: "feat_rev_blip",
        title: "降档补油",
        hint: "降档时与换挡指令同时快速点按油门以匹配转速，开启离合辅助时也会同步执行。",
        default: false,
    },
    ToggleSpec {
        key: "feat_turbo_compensate",
        title: "涡轮迟滞补偿",
        hint: "涡轮未建立增压时暂缓升档，等增压跟上再换。",
        default: true,
    },
    ToggleSpec {
        key: "feat_airtime_lock",
        title: "腾空锁定",
        hint: "车轮离地时冻结换挡，避免跳跃中乱换档。",
        default: true,
    },
    ToggleSpec {
        key: "feat_transient_lock",
        title: "横摆瞬态锁定",
        hint: "短暂车身修正（非漂移）时暂停换挡，稳定后再决策。",
        default: true,
    },
    ToggleSpec {
        key: "feat_drive_style",
        title: "驾驶风格（自适应）",
        hint: "日常模式根据驾驶激烈程度在巡航/运动间自动切换。",
        default: true,
    },
];

pub struct SliderSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub min: i64,
    pub max: i64,
    pub step: i64,
    pub default: i64,
    pub suffix: &'static str,
    pub hint: Option<&'static str>,
}

const SLIDERS: [SliderSpec; 8] = [
    SliderSpec {
        key: "launch_rpm",
        label: "弹射目标转速",
        min: 2000,
        max: 8000,
        step: 100,
        default: 4500,
        suffix: " rpm",
        hint: None,
    },
    SliderSpec {
        key: "comfort_up_wot",
        label: "日常全油门升档",
        min: 50,
        max: 95,
        step: 1,
        default: 82,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "dynamic_up_wot",
        label: "运动曲线全油门升档",
        min: 60,
        max: 98,
        step: 1,
        default: 82,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "race_up_wot",
        label: "赛道全油门升档（回退）",
        min: 70,
        max: 99,
        step: 1,
        default: 94,
        suffix: "%",
        hint: Some("功率曲线未学完前使用；学完后由峰值功率 +3% 接管。"),
    },
    SliderSpec {
        key: "offroad_up_wot",
        label: "越野全油门升档（保持）",
        min: 75,
        max: 98,
        step: 1,
        default: 90,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "offroad_down_rpm",
        label: "越野扭矩降档转速",
        min: 35,
        max: 70,
        step: 1,
        default: 55,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "brake_thr",
        label: "刹车阈值",
        min: 20,
        max: 80,
        step: 1,
        default: 35,
        suffix: "%",
        hint: None,
    },
    SliderSpec {
        key: "cornering_yaw",
        label: "弯道横摆 (×0.01)",
        min: 10,
        max: 50,
        step: 1,
        default: 22,
        suffix: "",
        hint: None,
    },
];

pub struct ConfigTabState {
    pub confirm_reset: bool,
}

impl ConfigTabState {
    pub fn new() -> Self {
        Self {
            confirm_reset: false,
        }
    }
}

pub fn render_slider_row(ui: &mut egui::Ui, runtime: &TcuRuntime, s: &SliderSpec) {
    let cfg = runtime.config();
    let mut val = cfg.get_i64(s.key, s.default);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(s.label).size(13.5).color(TEXT_PRIMARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(format!("{val}{}", s.suffix))
                    .monospace()
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            let slider = egui::Slider::new(&mut val, s.min..=s.max)
                .step_by(s.step as f64)
                .show_value(false);
            if ui.add(slider).changed() {
                cfg.set(s.key, json!(val));
            }
        });
    });
    if let Some(hint) = s.hint {
        ui.label(egui::RichText::new(hint).size(11.5).color(TEXT_MUTED));
    }
}

pub fn render_config_tab(
    ui: &mut egui::Ui,
    runtime: &TcuRuntime,
    state: &mut ConfigTabState,
) -> bool {
    let cfg = runtime.config();
    let mut did_reset = false;

    card_frame().show(ui, |ui| {
        card_title(ui, "功能开关");
        ui.add_space(10.0);

        let col_gap = 28.0;
        let col_w = ((ui.available_width() - col_gap) * 0.5).max(220.0);
        let row_h = 30.0;

        for (row_idx, pair) in TOGGLES.chunks(2).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = col_gap;
                for item in pair {
                    let mut val = cfg.get_bool(item.key, item.default);
                    ui.allocate_ui_with_layout(
                        egui::vec2(col_w, row_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(egui::RichText::new(item.title).size(13.5).color(TEXT_PRIMARY))
                                .on_hover_text(item.hint);
                            info_icon_tooltip(ui, item.hint);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if toggle_switch(ui, &mut val).changed() {
                                        cfg.set(item.key, json!(val));
                                    }
                                },
                            );
                        },
                    );
                }
            });
            if row_idx + 1 < TOGGLES.chunks(2).len() {
                ui.add_space(4.0);
            }
        }
    });

    ui.add_space(12.0);

    card_frame().show(ui, |ui| {
        card_title(ui, "换挡点");
        ui.add_space(10.0);

        for (idx, s) in SLIDERS.iter().enumerate() {
            render_slider_row(ui, runtime, s);
            if idx + 1 < SLIDERS.len() {
                ui.add_space(8.0);
            }
        }
    });

    ui.add_space(12.0);

    card_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("自动保存至 tcu_config.json")
                    .size(12.5)
                    .color(TEXT_MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if state.confirm_reset {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("确认恢复默认")
                                    .color(egui::Color32::WHITE)
                                    .strong(),
                            )
                            .fill(DANGER_RED),
                        )
                        .clicked()
                    {
                        cfg.reset();
                        let mode = cfg.get_str("current_mode", "COMFORT");
                        runtime.set_mode(&mode);
                        runtime.refresh_shift_keys();
                        state.confirm_reset = false;
                        did_reset = true;
                    }
                    if ui.button("取消").clicked() {
                        state.confirm_reset = false;
                    }
                } else if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("恢复默认").color(DANGER_RED),
                        )
                        .fill(DANGER_RED_BG),
                    )
                    .clicked()
                {
                    state.confirm_reset = true;
                }
            });
        });
    });

    did_reset
}
