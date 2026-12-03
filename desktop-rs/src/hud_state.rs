use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use virtual_tcu::paths;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HudWindowPrefs {
    pub x: i32,
    pub y: i32,
    pub visible: bool,
    pub click_through: bool,
}

impl Default for HudWindowPrefs {
    fn default() -> Self {
        Self {
            x: 24,
            y: 24,
            visible: true,
            click_through: false,
        }
    }
}

impl HudWindowPrefs {
    pub fn file_path() -> PathBuf {
        paths::user_data_dir().join("hud_window.json")
    }

    pub fn load() -> Self {
        let path = Self::file_path();
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let cleaned = raw.trim_start_matches('\u{feff}');
        serde_json::from_str(cleaned).unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::file_path();
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = paths::atomic_write_str(&path, &json);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LearnKind {
    Learning,
    Learned,
    Relearning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransKind {
    Sequential,
    Clutch,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudViewData {
    pub mode_label: String,
    pub mode_color: [u8; 3],
    pub learn_label: String,
    pub learn_kind: LearnKind,
    pub trans_label: String,
    pub trans_kind: TransKind,
    pub clutch_on: bool,
    pub click_through: bool,
    pub hover_toggle: bool,
    pub hover_close: bool,
}

pub fn mode_display(mode: &str) -> (&'static str, [u8; 3]) {
    match mode.to_ascii_uppercase().as_str() {
        "RACE" => ("赛道", [0x22, 0xC5, 0x5E]),
        "DRIFT" => ("漂移", [0xF9, 0x73, 0x16]),
        "OFFROAD" => ("越野", [0xEA, 0xB3, 0x08]),
        "MANUAL" => ("手动", [0x94, 0xA3, 0xB8]),
        // COMFORT / DYNAMIC / fallback
        _ => ("日常", [0x3B, 0x82, 0xF6]),
    }
}

impl HudViewData {
    pub fn from_snapshot(
        snap: &Map<String, Value>,
        click_through: bool,
        hover_toggle: bool,
        hover_close: bool,
    ) -> Self {
        let mode_str = snap
            .get("mode")
            .and_then(|v| v.as_str())
            .unwrap_or("COMFORT");
        let (mode_label_s, mode_color) = mode_display(mode_str);

        let relearn_status = snap.get("relearn_status").and_then(|v| v.as_str());
        let relearn_rpm = snap.get("relearn_status_rpm").and_then(|v| v.as_f64());

        let (learn_label, learn_kind) = if let Some(status) = relearn_status {
            match status {
                "learned" => (
                    format!("断油 {:.0} 已标定", relearn_rpm.unwrap_or(0.0)),
                    LearnKind::Learned,
                ),
                "aborted_moved" => ("已中止 - 检测到移动".to_string(), LearnKind::Relearning),
                "timeout" => ("已中止 - 未摸到断油".to_string(), LearnKind::Relearning),
                _ => ("请停车后再按 F7".to_string(), LearnKind::Relearning),
            }
        } else if snap
            .get("crossover_relearning")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            ("开始重学".to_string(), LearnKind::Relearning)
        } else if snap
            .get("crossover_learned")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            ("已学会".to_string(), LearnKind::Learned)
        } else {
            let done = snap
                .get("learn_mature_gears")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let total = snap
                .get("learn_target_gears")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let label = if total > 0 {
                format!("学习中 {done}/{total}")
            } else {
                "学习中".to_string()
            };
            (label, LearnKind::Learning)
        };

        let (trans_label, trans_kind) = match snap.get("transmission_type").and_then(|v| v.as_str())
        {
            Some("sequential") => ("SEQ".to_string(), TransKind::Sequential),
            Some("clutch") => ("CLT".to_string(), TransKind::Clutch),
            _ => ("-".to_string(), TransKind::Unknown),
        };

        let clutch_on = snap
            .get("clutch_assist_enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        Self {
            mode_label: mode_label_s.to_string(),
            mode_color,
            learn_label,
            learn_kind,
            trans_label,
            trans_kind,
            clutch_on,
            click_through,
            hover_toggle,
            hover_close,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hud_view_data_maps_all_states_correctly() {
        let mut snap = Map::new();
        snap.insert("mode".into(), json!("RACE"));
        snap.insert("crossover_learned".into(), json!(false));
        snap.insert("learn_mature_gears".into(), json!(3));
        snap.insert("learn_target_gears".into(), json!(8));
        snap.insert("transmission_type".into(), json!("sequential"));
        snap.insert("clutch_assist_enabled".into(), json!(true));

        let view = HudViewData::from_snapshot(&snap, false, false, false);
        assert_eq!(view.mode_label, "赛道");
        assert_eq!(view.mode_color, [0x22, 0xC5, 0x5E]);
        assert_eq!(view.learn_label, "学习中 3/8");
        assert_eq!(view.learn_kind, LearnKind::Learning);
        assert_eq!(view.trans_label, "SEQ");
        assert_eq!(view.trans_kind, TransKind::Sequential);
        assert!(view.clutch_on);

        snap.insert("relearn_status".into(), json!("learned"));
        snap.insert("relearn_status_rpm".into(), json!(8200.0));
        let relearned = HudViewData::from_snapshot(&snap, true, false, false);
        assert_eq!(relearned.learn_label, "断油 8200 已标定");
        assert_eq!(relearned.learn_kind, LearnKind::Learned);
        assert!(relearned.click_through);
    }

    #[test]
    fn hud_window_prefs_roundtrip_json() {
        let prefs = HudWindowPrefs {
            x: 120,
            y: 48,
            visible: true,
            click_through: true,
        };
        let text = serde_json::to_string(&prefs).unwrap();
        let parsed: HudWindowPrefs = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed, prefs);
    }

    #[test]
    fn default_config_initializes_hud_with_clutch_off() {
        use std::sync::Arc;
        use virtual_tcu::config::ConfigStore;
        use virtual_tcu::input::OutputInterface;
        use virtual_tcu::logic::TCULogic;
        use virtual_tcu::storage::ProfileStore;
        use virtual_tcu::telemetry::TelemetryLogger;

        struct NoopOutput;

        impl OutputInterface for NoopOutput {
            fn key_up(&self) -> String {
                "e".to_string()
            }

            fn key_down(&self) -> String {
                "q".to_string()
            }

            fn is_self_press(&self, _key: &str) -> bool {
                false
            }

            fn shift_to(&self, _from_gear: u8, _target_gear: u8) {}

            fn shutdown(&self) {}
        }

        let dir = std::env::temp_dir().join(format!(
            "virtual_tcu_hud_default_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let config = Arc::new(ConfigStore::from_path(dir.join("tcu_config.json")));
        let profiles = ProfileStore::new(Some(dir.join("tcu_profiles.json")));
        let logger = Arc::new(TelemetryLogger::new());
        let tcu = TCULogic::new(
            Arc::new(NoopOutput),
            profiles,
            Arc::clone(&config),
            logger,
            None,
        );
        let snap = tcu.snapshot(None);
        let view = HudViewData::from_snapshot(&snap, false, false, false);

        assert!(!config.get_bool("feat_clutch_assist", true));
        assert_eq!(
            snap.get("clutch_assist_enabled").and_then(|v| v.as_bool()),
            Some(false)
        );
        assert!(!view.clutch_on);
        assert_eq!(view.mode_label, "日常");
        assert_eq!(view.trans_kind, TransKind::Unknown);
        assert_eq!(view.trans_label, "-");

        let _ = fs::remove_dir_all(&dir);
    }
}
