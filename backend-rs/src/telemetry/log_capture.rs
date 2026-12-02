use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};

pub type LogListener = Arc<dyn Fn(Value) + Send + Sync>;

pub struct LogCapture {
    buffer: Mutex<VecDeque<Value>>,
    listeners: Mutex<Vec<(u64, LogListener)>>,
    next_id: Mutex<u64>,
    max_len: usize,
}

impl LogCapture {
    pub fn new(max_len: usize) -> Self {
        Self {
            buffer: Mutex::new(VecDeque::with_capacity(max_len)),
            listeners: Mutex::new(Vec::new()),
            next_id: Mutex::new(1),
            max_len,
        }
    }

    pub fn detect_level(cleaned: &str) -> &'static str {
        if cleaned.contains("[ERROR]") || cleaned.contains("[!!]") || cleaned.contains("failed:") {
            "ERROR"
        } else if cleaned.contains("[WARN]") || cleaned.contains("[!]") {
            "WARN"
        } else if cleaned.contains("[DEBUG]") {
            "DEBUG"
        } else {
            "INFO"
        }
    }

    /// Print to stdout, flush immediately, capture in ring buffer, and notify listeners.
    pub fn emit(&self, text: &str) {
        println!("{text}");
        let _ = io::stdout().flush();

        let cleaned = text.trim();
        if cleaned.is_empty() {
            return;
        }
        let level = Self::detect_level(cleaned);
        let msg = json!({
            "type": "system_log",
            "level": level,
            "msg": cleaned,
        });

        {
            let mut buf = self.buffer.lock().expect("LogCapture buffer lock poisoned");
            if self.max_len > 0 {
                if buf.len() >= self.max_len {
                    buf.pop_front();
                }
                buf.push_back(msg.clone());
            }
        }

        let callbacks: Vec<LogListener> = {
            let guard = self.listeners.lock().expect("LogCapture listeners lock poisoned");
            guard.iter().map(|(_, cb)| Arc::clone(cb)).collect()
        };
        for cb in callbacks {
            cb(msg.clone());
        }
    }

    pub fn add_listener(&self, cb: LogListener) -> u64 {
        let mut id_guard = self.next_id.lock().expect("LogCapture id lock poisoned");
        let id = *id_guard;
        *id_guard += 1;
        let mut guard = self.listeners.lock().expect("LogCapture listeners lock poisoned");
        guard.push((id, cb));
        id
    }

    pub fn remove_listener(&self, id: u64) {
        let mut guard = self.listeners.lock().expect("LogCapture listeners lock poisoned");
        guard.retain(|(entry_id, _)| *entry_id != id);
    }

    pub fn snapshot(&self) -> Vec<Value> {
        self.buffer
            .lock()
            .expect("LogCapture buffer lock poisoned")
            .iter()
            .cloned()
            .collect()
    }

    pub fn clear(&self) {
        self.buffer
            .lock()
            .expect("LogCapture buffer lock poisoned")
            .clear();
    }
}

static GLOBAL_LOG_CAPTURE: OnceLock<LogCapture> = OnceLock::new();

pub fn log_capture() -> &'static LogCapture {
    GLOBAL_LOG_CAPTURE.get_or_init(|| LogCapture::new(200))
}
