use crate::config::constants::Cfg;
use crate::telemetry::model::Telemetry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReverseHoldEvent {
    EngagedReverse,
    ExitedReverse,
}

impl ReverseHoldEvent {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReverseHoldEvent::EngagedReverse => "ENGAGED_REVERSE",
            ReverseHoldEvent::ExitedReverse => "EXITED_REVERSE",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReverseHoldDetector {
    down_pressed_since: Option<f64>,
    up_pressed_since: Option<f64>,
    down_armed: bool,
    up_armed: bool,
}

impl ReverseHoldDetector {
    pub fn new() -> Self {
        Self {
            down_pressed_since: None,
            up_pressed_since: None,
            down_armed: true,
            up_armed: true,
        }
    }

    pub fn update<F>(
        &mut self,
        td: &Telemetry,
        q_held: bool,
        e_held: bool,
        now: f64,
        mut shift_to: F,
    ) -> Option<ReverseHoldEvent>
    where
        F: FnMut(u8, u8),
    {
        if !q_held {
            self.down_armed = true;
        }
        if !e_held {
            self.up_armed = true;
        }

        if self.down_armed && td.gear == 1 && td.speed_kmh() < 3.0 && q_held {
            match self.down_pressed_since {
                None => self.down_pressed_since = Some(now),
                Some(since) if (now - since) * 1000.0 >= Cfg::REVERSE_HOLD_MS as f64 => {
                    shift_to(1, 0);
                    self.down_pressed_since = None;
                    self.down_armed = false;
                    return Some(ReverseHoldEvent::EngagedReverse);
                }
                Some(_) => {}
            }
        } else {
            self.down_pressed_since = None;
        }

        if self.up_armed && td.gear == 0 && td.speed_kmh() < 3.0 && e_held {
            match self.up_pressed_since {
                None => self.up_pressed_since = Some(now),
                Some(since) if (now - since) * 1000.0 >= Cfg::REVERSE_EXIT_MS as f64 => {
                    shift_to(0, 1);
                    self.up_pressed_since = None;
                    self.up_armed = false;
                    return Some(ReverseHoldEvent::ExitedReverse);
                }
                Some(_) => {}
            }
        } else {
            self.up_pressed_since = None;
        }

        None
    }
}

impl Default for ReverseHoldDetector {
    fn default() -> Self {
        Self::new()
    }
}
