use std::sync::{Arc, Mutex};

use crate::clock::{Clock, SystemClock};

pub struct Watchdog {
    inner: Mutex<(f64, bool)>,
    clock: Arc<dyn Clock>,
}

impl Watchdog {
    pub fn new() -> Self {
        Self::with_clock(Arc::new(SystemClock::new()))
    }

    pub fn with_clock(clock: Arc<dyn Clock>) -> Self {
        let now = clock.now_unix();
        Self {
            inner: Mutex::new((now, false)),
            clock,
        }
    }

    pub fn heartbeat(&self) {
        let mut guard = self.inner.lock().expect("Watchdog lock poisoned");
        guard.0 = self.clock.now_unix();
        guard.1 = true;
    }

    pub fn check(&self) -> bool {
        let guard = self.inner.lock().expect("Watchdog lock poisoned");
        if !guard.1 {
            return false;
        }
        (self.clock.now_unix() - guard.0) > 5.0
    }
}

impl Default for Watchdog {
    fn default() -> Self {
        Self::new()
    }
}
