use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Time source abstraction so TCU logic and state containers can run deterministically in tests.
pub trait Clock: Send + Sync {
    /// Current wall-clock time in seconds since Unix epoch.
    fn now_unix(&self) -> f64;
    /// Current monotonic time in seconds from an arbitrary epoch.
    fn now_monotonic(&self) -> f64;
}

/// Real OS wall-clock and monotonic clock.
#[derive(Debug)]
pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now_unix(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    fn now_monotonic(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }
}

/// Controllable clock for unit and replay tests.
#[derive(Debug)]
pub struct MockClock {
    times: Mutex<(f64, f64)>,
}

impl MockClock {
    pub fn new(initial_unix: f64) -> Self {
        Self {
            times: Mutex::new((initial_unix, initial_unix)),
        }
    }

    pub fn set_unix(&self, unix: f64) {
        let mut guard = self.times.lock().expect("MockClock poisoned");
        guard.0 = unix;
    }

    pub fn set_monotonic(&self, mono: f64) {
        let mut guard = self.times.lock().expect("MockClock poisoned");
        guard.1 = mono;
    }

    pub fn set_both(&self, t: f64) {
        let mut guard = self.times.lock().expect("MockClock poisoned");
        *guard = (t, t);
    }

    pub fn advance(&self, dt: f64) {
        let mut guard = self.times.lock().expect("MockClock poisoned");
        guard.0 += dt;
        guard.1 += dt;
    }
}

impl Clock for MockClock {
    fn now_unix(&self) -> f64 {
        self.times.lock().expect("MockClock poisoned").0
    }

    fn now_monotonic(&self) -> f64 {
        self.times.lock().expect("MockClock poisoned").1
    }
}
