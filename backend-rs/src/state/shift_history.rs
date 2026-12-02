use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

use crate::clock::{Clock, SystemClock};
use crate::telemetry::model::Telemetry;

#[inline]
fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

pub struct ShiftHistory {
    max_size: usize,
    history: Mutex<VecDeque<Value>>,
    clock: Arc<dyn Clock>,
}

impl ShiftHistory {
    pub fn new(max_size: usize) -> Self {
        Self::with_clock(max_size, Arc::new(SystemClock::new()))
    }

    pub fn with_clock(max_size: usize, clock: Arc<dyn Clock>) -> Self {
        Self {
            max_size,
            history: Mutex::new(VecDeque::with_capacity(max_size)),
            clock,
        }
    }

    pub fn record(
        &self,
        action: &str,
        td: &Telemetry,
        reason: &str,
        rule: &str,
        blocked_by: Option<&str>,
        sent_at: Option<f64>,
    ) {
        let mut obj = Map::new();
        obj.insert("ts".into(), json!(self.clock.now_unix()));
        obj.insert("action".into(), json!(action));
        obj.insert("gear".into(), json!(td.gear));
        obj.insert("rpm_pct".into(), json!(round1(td.rpm_pct() * 100.0)));
        obj.insert("throttle".into(), json!(round1(td.throttle() * 100.0)));
        obj.insert("brake".into(), json!(round1(td.brake() * 100.0)));
        obj.insert("speed".into(), json!(round1(td.speed_kmh())));
        obj.insert("reason".into(), json!(reason));
        obj.insert("rule".into(), json!(rule));
        obj.insert(
            "blocked_by".into(),
            match blocked_by {
                Some(b) => Value::String(b.to_string()),
                None => Value::Null,
            },
        );
        if let Some(ts) = sent_at {
            obj.insert("shift_sent_at".into(), json!(ts));
        }

        let mut guard = self.history.lock().expect("ShiftHistory lock poisoned");
        if self.max_size == 0 {
            return;
        }
        if guard.len() >= self.max_size {
            guard.pop_front();
        }
        guard.push_back(Value::Object(obj));
    }

    pub fn snapshot(&self) -> Vec<Value> {
        self.history
            .lock()
            .expect("ShiftHistory lock poisoned")
            .iter()
            .cloned()
            .collect()
    }
}

impl Default for ShiftHistory {
    fn default() -> Self {
        Self::new(20)
    }
}
