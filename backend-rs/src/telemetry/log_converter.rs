use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::thread;

use serde_json::{Map, Value};

use crate::telemetry::parser::parse_fh6_packet;
use crate::telemetry::replay::{
    format_paths, format_text_line, telemetry_record, telemetry_record_row,
    TELEMETRY_RECORD_COLUMNS,
};
use crate::telemetry::replay_reader::read_replay_records;
use crate::telemetry::snapshot_chart::{render_chart_html, write_csv_rows};

fn base_stem(path: &Path) -> String {
    let mut stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "replay".to_string());
    if let Some(stripped) = stem.strip_suffix(".bin") {
        stem = stripped.to_string();
    }
    if let Some(stripped) = stem.strip_prefix("tcu_") {
        stem = stripped.to_string();
    }
    stem
}

fn write_csv_file(path: &Path, rows: &[Vec<String>]) -> Result<(), String> {
    let file = File::create(path).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::new(file);
    write_csv_rows(&mut writer, &TELEMETRY_RECORD_COLUMNS, rows).map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}

pub fn convert_replay_csv_split(bin_gz_path: &Path, out_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let stem = base_stem(bin_gz_path);
    let mut roaming_rows: Vec<Vec<String>> = Vec::new();
    let mut race_segments: Vec<Vec<(i32, Vec<String>)>> = Vec::new();
    let mut current_race: Vec<(i32, Vec<String>)> = Vec::new();
    let mut in_race = false;

    for (rel_ms, raw) in read_replay_records(bin_gz_path)? {
        let Some(t) = parse_fh6_packet(&raw) else {
            continue;
        };
        let row = telemetry_record_row(rel_ms, &t);
        if t.is_race_on != 0 {
            in_race = true;
            current_race.push((t.car_ordinal, row));
        } else {
            if in_race && !current_race.is_empty() {
                race_segments.push(std::mem::take(&mut current_race));
            }
            in_race = false;
            roaming_rows.push(row);
        }
    }
    if in_race && !current_race.is_empty() {
        race_segments.push(current_race);
    }

    let mut generated = Vec::new();
    if !roaming_rows.is_empty() {
        let p = out_dir.join(format!("{stem}_roaming.csv"));
        write_csv_file(&p, &roaming_rows)?;
        generated.push(p);
    }
    for (idx, seg) in race_segments.iter().enumerate() {
        let seg_car = seg
            .iter()
            .find(|(co, _)| *co != 0)
            .map(|(co, _)| *co)
            .unwrap_or(0);
        let p = out_dir.join(format!("{stem}_race{}_car{seg_car}.csv", idx + 1));
        let rows: Vec<Vec<String>> = seg.iter().map(|(_, r)| r.clone()).collect();
        write_csv_file(&p, &rows)?;
        generated.push(p);
    }
    Ok(generated)
}

pub fn convert_replay(bin_gz_path: &Path, fmt: &str) -> Result<Vec<PathBuf>, String> {
    let fmt_lower = fmt.trim().to_ascii_lowercase();
    if fmt_lower == "bin.gz" {
        return Ok(Vec::new());
    }

    let out_dir = bin_gz_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = base_stem(bin_gz_path);
    let mut generated = Vec::new();

    match fmt_lower.as_str() {
        "csv" => {
            generated = convert_replay_csv_split(bin_gz_path, out_dir)?;
        }
        "csv_chart" => {
            let csv_files = convert_replay_csv_split(bin_gz_path, out_dir)?;
            for csv_path in csv_files {
                if let Some(chart_path) = render_chart_html(&csv_path, None, true) {
                    generated.push(chart_path);
                }
            }
        }
        "json" => {
            let mut rows: Vec<Value> = Vec::new();
            for (rel_ms, raw) in read_replay_records(bin_gz_path)? {
                if let Some(t) = parse_fh6_packet(&raw) {
                    let rec: Map<String, Value> = telemetry_record(rel_ms, &t);
                    rows.push(Value::Object(rec));
                }
            }
            if !rows.is_empty() {
                let p = out_dir.join(format!("{stem}.json"));
                let pretty = serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?;
                fs::write(&p, format!("{pretty}\n")).map_err(|e| e.to_string())?;
                generated.push(p);
            }
        }
        "jsonl" => {
            let mut lines = String::new();
            for (rel_ms, raw) in read_replay_records(bin_gz_path)? {
                if let Some(t) = parse_fh6_packet(&raw) {
                    let line = serde_json::to_string(&Value::Object(telemetry_record(rel_ms, &t)))
                        .map_err(|e| e.to_string())?;
                    lines.push_str(&line);
                    lines.push('\n');
                }
            }
            if !lines.is_empty() {
                let p = out_dir.join(format!("{stem}.jsonl"));
                fs::write(&p, lines.as_bytes()).map_err(|e| e.to_string())?;
                generated.push(p);
            }
        }
        "text" => {
            let mut lines = String::new();
            let mut prev_gear: Option<u8> = None;
            for (rel_ms, raw) in read_replay_records(bin_gz_path)? {
                if let Some(t) = parse_fh6_packet(&raw) {
                    lines.push_str(&format_text_line(rel_ms, &t, prev_gear));
                    lines.push('\n');
                    prev_gear = Some(t.gear);
                }
            }
            if !lines.is_empty() {
                let p = out_dir.join(format!("{stem}_text.txt"));
                fs::write(&p, lines.as_bytes()).map_err(|e| e.to_string())?;
                generated.push(p);
            }
        }
        "summary" => {
            let p = out_dir.join(format!("{stem}_summary.txt"));
            let mut buf = Vec::new();
            format_paths(&[bin_gz_path.to_path_buf()], &mut buf, "summary", false)?;
            fs::write(&p, &buf).map_err(|e| e.to_string())?;
            generated.push(p);
        }
        _ => {}
    }

    Ok(generated)
}

pub fn convert_replay_async<F, E>(bin_gz_path: PathBuf, fmt: String, on_done: F, on_error: E)
where
    F: FnOnce(Vec<PathBuf>) + Send + 'static,
    E: FnOnce(String) + Send + 'static,
{
    let _ = thread::Builder::new()
        .name("log-converter".to_string())
        .spawn(move || match convert_replay(&bin_gz_path, &fmt) {
            Ok(files) => on_done(files),
            Err(err) => on_error(err),
        });
}
