use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::clock::{Clock, SystemClock};
use crate::telemetry::model::Telemetry;

pub struct GraphBuffer {
    max_points: usize,
    buf: Mutex<VecDeque<[Value; 6]>>,
    clock: Arc<dyn Clock>,
}

impl GraphBuffer {
    pub fn new(max_points: usize) -> Self {
        Self::with_clock(max_points, Arc::new(SystemClock::new()))
    }

    pub fn with_clock(max_points: usize, clock: Arc<dyn Clock>) -> Self {
        Self {
            max_points,
            buf: Mutex::new(VecDeque::with_capacity(max_points)),
            clock,
        }
    }

    pub fn push(&self, td: &Telemetry) {
        let entry = [
            json!(self.clock.now_unix()),
            json!(td.rpm_pct()),
            json!(td.throttle()),
            json!(td.brake()),
            json!(td.speed_kmh()),
            json!(td.gear),
        ];
        let mut guard = self.buf.lock().expect("GraphBuffer lock poisoned");
        if self.max_points == 0 {
            return;
        }
        if guard.len() >= self.max_points {
            guard.pop_front();
        }
        guard.push_back(entry);
    }

    pub fn snapshot(&self) -> Vec<Value> {
        let guard = self.buf.lock().expect("GraphBuffer lock poisoned");
        guard
            .iter()
            .map(|arr| Value::Array(arr.to_vec()))
            .collect()
    }
}

impl Default for GraphBuffer {
    fn default() -> Self {
        Self::new(300)
    }
}
