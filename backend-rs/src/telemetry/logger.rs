use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Value};

use crate::config::constants::Cfg;
use crate::paths;
use crate::telemetry::replay::format_paths;
use crate::telemetry::replay_reader::LOG_MAGIC;
use crate::telemetry::snapshot_chart::render_chart_html;

enum CaptureSink {
    Gzip(GzEncoder<BufWriter<File>>),
    Plain(BufWriter<File>),
}

impl CaptureSink {
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        match self {
            CaptureSink::Gzip(w) => w.write_all(buf),
            CaptureSink::Plain(w) => w.write_all(buf),
        }
    }

    fn finish(self) -> io::Result<()> {
        match self {
            CaptureSink::Gzip(w) => {
                let mut inner = w.finish()?;
                inner.flush()
            }
            CaptureSink::Plain(mut w) => w.flush(),
        }
    }
}

struct LoggerInner {
    mode: String,
    output_format: String,
    sink: Option<CaptureSink>,
    target_path: Option<PathBuf>,
    capture_path: Option<PathBuf>,
    start_time: f64,
    packets_logged: u64,
    bytes_written: usize,
    pre_buffer: VecDeque<(u32, Vec<u8>)>,
    post_event_remaining: usize,
}

pub struct TelemetryLogger {
    custom_log_dir: Option<PathBuf>,
    inner: Mutex<LoggerInner>,
}

impl TelemetryLogger {
    pub fn new() -> Self {
        Self::with_optional_log_dir(None)
    }

    pub fn with_log_dir(dir: PathBuf) -> Self {
        Self::with_optional_log_dir(Some(dir))
    }

    fn with_optional_log_dir(custom_log_dir: Option<PathBuf>) -> Self {
        Self {
            custom_log_dir,
            inner: Mutex::new(LoggerInner {
                mode: "off".to_string(),
                output_format: "bin.gz".to_string(),
                sink: None,
                target_path: None,
                capture_path: None,
                start_time: 0.0,
                packets_logged: 0,
                bytes_written: 0,
                pre_buffer: VecDeque::with_capacity(60),
                post_event_remaining: 0,
            }),
        }
    }

    fn resolve_log_dir(&self) -> PathBuf {
        match &self.custom_log_dir {
            Some(d) => {
                let _ = fs::create_dir_all(d);
                d.clone()
            }
            None => paths::log_dir(),
        }
    }

    fn now_epoch_s() -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    pub fn normalize_format(fmt: &str) -> &'static str {
        match fmt.trim().to_ascii_lowercase().as_str() {
            "bin.gz" => "bin.gz",
            "bin" => "bin",
            "txt" | "text" => "txt",
            "csv" => "csv",
            "csv_chart" => "csv_chart",
            "json" => "json",
            "jsonl" => "jsonl",
            "summary" => "summary",
            _ => "bin.gz",
        }
    }

    fn is_raw_format(fmt: &str) -> bool {
        matches!(fmt, "bin.gz" | "bin")
    }

    fn target_suffix(fmt: &str) -> &str {
        match fmt {
            "txt" | "summary" => "txt",
            "csv_chart" => "chart.html",
            other => other,
        }
    }

    fn replay_format(fmt: &str) -> &str {
        match fmt {
            "txt" => "text",
            "csv_chart" => "csv",
            other => other,
        }
    }

    pub fn start(&self, mode: &str, output_format: &str) -> bool {
        self.stop(false);
        if mode != "events" && mode != "all" {
            return false;
        }
        let fmt = Self::normalize_format(output_format).to_string();
        let dir = self.resolve_log_dir();
        let ts = Local::now().format("%Y%m%d_%H%M%S").to_string();
        let prefix = Cfg::LOG_FILE_PREFIX;
        let target_path = dir.join(format!("{prefix}_{ts}.{}", Self::target_suffix(&fmt)));
        let capture_path = if Self::is_raw_format(&fmt) {
            target_path.clone()
        } else {
            dir.join(format!(".{prefix}_{ts}.capture.bin.gz"))
        };

        let file = match File::create(&capture_path) {
            Ok(f) => f,
            Err(e) => {
                println!("[Logger] start failed: {e}");
                return false;
            }
        };
        let mut sink = if capture_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("gz"))
        {
            CaptureSink::Gzip(GzEncoder::new(BufWriter::new(file), Compression::new(6)))
        } else {
            CaptureSink::Plain(BufWriter::new(file))
        };

        if let Err(e) = sink.write_all(LOG_MAGIC) {
            println!("[Logger] header write failed: {e}");
            let _ = sink.finish();
            let _ = fs::remove_file(&capture_path);
            return false;
        }

        let mut g = self.inner.lock().expect("TelemetryLogger lock poisoned");
        g.mode = mode.to_string();
        g.output_format = fmt;
        g.sink = Some(sink);
        g.target_path = Some(target_path);
        g.capture_path = Some(capture_path);
        g.start_time = Self::now_epoch_s();
        g.packets_logged = 0;
        g.bytes_written = LOG_MAGIC.len();
        g.pre_buffer.clear();
        g.post_event_remaining = 0;
        true
    }

    fn write_record_locked(g: &mut LoggerInner, rel_ms: u32, raw: &[u8]) -> bool {
        let Some(sink) = g.sink.as_mut() else {
            return false;
        };
        let packet_len = u16::try_from(raw.len()).unwrap_or(u16::MAX);
        let payload = &raw[..packet_len as usize];
        let mut hdr = [0u8; 6];
        hdr[0..4].copy_from_slice(&rel_ms.to_le_bytes());
        hdr[4..6].copy_from_slice(&packet_len.to_le_bytes());
        if let Err(e) = sink.write_all(&hdr).and_then(|_| sink.write_all(payload)) {
            println!("[Logger] write error: {e}");
            if let Some(s) = g.sink.take() {
                let _ = s.finish();
            }
            g.mode = "off".to_string();
            return false;
        }
        g.bytes_written += 6 + payload.len();
        g.packets_logged += 1;
        true
    }

    pub fn write_packet(&self, raw: &[u8]) {
        if raw.is_empty() {
            return;
        }
        let should_stop = {
            let mut g = self.inner.lock().expect("TelemetryLogger lock poisoned");
            if g.mode == "off" || g.sink.is_none() {
                return;
            }
            if g.bytes_written >= Cfg::LOG_MAX_MB * 1024 * 1024 {
                true
            } else {
                let rel_ms = ((Self::now_epoch_s() - g.start_time).max(0.0) * 1000.0) as u32;
                if g.mode == "all" {
                    Self::write_record_locked(&mut g, rel_ms, raw);
                } else if g.mode == "events" {
                    if g.post_event_remaining > 0 {
                        Self::write_record_locked(&mut g, rel_ms, raw);
                        g.post_event_remaining -= 1;
                    } else {
                        if g.pre_buffer.len() >= 60 {
                            g.pre_buffer.pop_front();
                        }
                        g.pre_buffer.push_back((rel_ms, raw.to_vec()));
                    }
                }
                false
            }
        };
        if should_stop {
            self.stop(false);
        }
    }

    pub fn mark_event(&self) {
        let mut g = self.inner.lock().expect("TelemetryLogger lock poisoned");
        if g.mode != "events" || g.sink.is_none() {
            return;
        }
        let buffered: Vec<(u32, Vec<u8>)> = g.pre_buffer.drain(..).collect();
        for (rel_ms, raw) in buffered {
            if !Self::write_record_locked(&mut g, rel_ms, &raw) {
                return;
            }
        }
        g.post_event_remaining = 30;
    }

    pub fn stop(&self, discard: bool) -> Option<String> {
        let (sink_opt, capture_opt, target_opt, fmt) = {
            let mut g = self.inner.lock().expect("TelemetryLogger lock poisoned");
            let was_active = g.sink.is_some() || g.mode != "off";
            g.mode = "off".to_string();
            g.pre_buffer.clear();
            g.post_event_remaining = 0;
            if !was_active {
                return None;
            }
            (
                g.sink.take(),
                g.capture_path.take(),
                g.target_path.take(),
                g.output_format.clone(),
            )
        };

        if let Some(sink) = sink_opt {
            if let Err(e) = sink.finish() {
                println!("[Logger] flush error: {e}");
            }
        }

        let capture_path = capture_opt?;
        if discard {
            let _ = fs::remove_file(&capture_path);
            return None;
        }

        if Self::is_raw_format(&fmt) {
            return Some(capture_path.to_string_lossy().into_owned());
        }

        let target_path = target_opt?;
        if fmt == "csv_chart" {
            let tmp_csv = capture_path.with_extension("tmp.csv");
            match Self::export_to_file(&capture_path, &tmp_csv, "csv") {
                Ok(()) => {
                    let chart = render_chart_html(&tmp_csv, Some(&target_path), true);
                    let _ = fs::remove_file(&capture_path);
                    return chart.map(|p| p.to_string_lossy().into_owned());
                }
                Err(e) => {
                    println!("[Logger] export failed: {e}");
                    let _ = fs::remove_file(&tmp_csv);
                    return Some(capture_path.to_string_lossy().into_owned());
                }
            }
        }

        let replay_fmt = Self::replay_format(&fmt);
        match Self::export_to_file(&capture_path, &target_path, replay_fmt) {
            Ok(()) => {
                let _ = fs::remove_file(&capture_path);
                Some(target_path.to_string_lossy().into_owned())
            }
            Err(e) => {
                println!("[Logger] export failed: {e}");
                Some(capture_path.to_string_lossy().into_owned())
            }
        }
    }

    fn export_to_file(capture_path: &Path, out_path: &Path, replay_fmt: &str) -> Result<(), String> {
        let mut out = BufWriter::new(File::create(out_path).map_err(|e| e.to_string())?);
        format_paths(&[capture_path.to_path_buf()], &mut out, replay_fmt, false)?;
        out.flush().map_err(|e| e.to_string())
    }

    pub fn is_recording(&self) -> bool {
        let g = self.inner.lock().expect("TelemetryLogger lock poisoned");
        g.mode != "off" && g.sink.is_some()
    }

    pub fn status(&self) -> Value {
        let g = self.inner.lock().expect("TelemetryLogger lock poisoned");
        let file = g
            .target_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| Value::String(n.to_string_lossy().into_owned()))
            .unwrap_or(Value::Null);
        json!({
            "mode": g.mode,
            "recording": g.mode != "off" && g.sink.is_some(),
            "packets": g.packets_logged,
            "size_kb": g.bytes_written / 1024,
            "file": file,
            "format": g.output_format,
        })
    }
}

impl Default for TelemetryLogger {
    fn default() -> Self {
        Self::new()
    }
}
