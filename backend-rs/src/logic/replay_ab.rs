use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::clock::{Clock, MockClock};
use crate::config::ConfigStore;
use crate::input::OutputInterface;
use crate::logic::TCULogic;
use crate::storage::ProfileStore;
use crate::telemetry::{parse_fh6_packet, read_replay_records, TelemetryLogger};

struct LatencyMockOutput {
    clock: Arc<MockClock>,
    last_shift_time: Mutex<Option<f64>>,
}

impl LatencyMockOutput {
    fn new(clock: Arc<MockClock>) -> Self {
        Self {
            clock,
            last_shift_time: Mutex::new(None),
        }
    }

    fn take_last_shift_time(&self) -> Option<f64> {
        self.last_shift_time.lock().unwrap().take()
    }
}

impl OutputInterface for LatencyMockOutput {
    fn key_up(&self) -> String {
        "e".to_string()
    }

    fn key_down(&self) -> String {
        "q".to_string()
    }

    fn is_self_press(&self, _key: &str) -> bool {
        false
    }

    fn shift_to(&self, _from_gear: u8, _target_gear: u8) {
        *self.last_shift_time.lock().unwrap() = Some(self.clock.now_unix());
    }

    fn shutdown(&self) {}
}

pub fn analyze_shift_latency<W: Write>(paths: &[PathBuf], out: &mut W) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }

    writeln!(out, "\n=== Shift Latency A/B Analysis ===").map_err(|e| e.to_string())?;
    let tmp_dir = std::env::temp_dir().join("virtual_tcu_ab_dummy");
    for path in paths {
        let cfg = Arc::new(ConfigStore::from_path(tmp_dir.join("cfg.json")));
        let prof = ProfileStore::from_path(tmp_dir.join("prof.json"));
        let clock = Arc::new(MockClock::new(0.0));
        let mock_out = Arc::new(LatencyMockOutput::new(Arc::clone(&clock)));
        let tcu = TCULogic::with_clock(
            mock_out.clone(),
            prof,
            cfg,
            Arc::new(TelemetryLogger::new()),
            clock.clone(),
            None,
        );

        let mut latencies: Vec<f64> = Vec::new();
        let mut pending_shift_time: Option<f64> = None;
        let mut prev_gear: Option<u8> = None;

        for (rel_ms, raw) in read_replay_records(path)? {
            let Some(t) = parse_fh6_packet(&raw) else {
                continue;
            };
            let now_s = rel_ms as f64 / 1000.0;
            clock.set_both(now_s);

            if let (Some(pg), Some(pending)) = (prev_gear, pending_shift_time) {
                if t.gear != pg {
                    latencies.push((now_s - pending) * 1000.0);
                    pending_shift_time = None;
                }
            }

            let cur_gear = t.gear;
            let _ = mock_out.take_last_shift_time();
            tcu.process(t, None);
            if let Some(ts) = mock_out.take_last_shift_time() {
                pending_shift_time = Some(ts);
            }
            prev_gear = Some(cur_gear);
        }

        let fname = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !latencies.is_empty() {
            latencies.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let n = latencies.len();
            let median = if n % 2 == 1 {
                latencies[n / 2]
            } else {
                (latencies[n / 2 - 1] + latencies[n / 2]) / 2.0
            };
            let p90 = latencies[(n * 90) / 100];
            let p99 = latencies[(n * 99) / 100];
            writeln!(out, "{fname}:").map_err(|e| e.to_string())?;
            writeln!(out, "  Samples: {n}").map_err(|e| e.to_string())?;
            writeln!(out, "  Median : {median:.1} ms").map_err(|e| e.to_string())?;
            writeln!(out, "  P90    : {p90:.1} ms").map_err(|e| e.to_string())?;
            writeln!(out, "  P99    : {p99:.1} ms").map_err(|e| e.to_string())?;
        } else {
            writeln!(out, "{fname}:\n  No shifts detected.").map_err(|e| e.to_string())?;
        }
    }
    writeln!(out, "==================================\n").map_err(|e| e.to_string())?;
    Ok(())
}
