use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::telemetry::model::Telemetry;
use crate::telemetry::parser::parse_fh6_packet;
use crate::telemetry::replay_reader::read_replay_records;
use crate::telemetry::snapshot_chart::write_csv_rows;

#[inline]
fn round_n(v: f64, decimals: i32) -> f64 {
    let factor = 10_f64.powi(decimals);
    (v * factor).round() / factor
}

pub const TELEMETRY_RECORD_COLUMNS: [&str; 45] = [
    "is_race_on",
    "engine_max_rpm",
    "current_rpm",
    "accel_x",
    "accel_y",
    "accel_z",
    "vel_x",
    "vel_y",
    "vel_z",
    "ang_vel_x",
    "ang_vel_y",
    "ang_vel_z",
    "speed_ms",
    "power_w",
    "torque_nm",
    "boost_raw",
    "accel_raw",
    "brake_raw",
    "clutch_raw",
    "gear",
    "car_ordinal",
    "car_class",
    "pi",
    "session_timestamp",
    "idle_rpm",
    "drivetrain",
    "num_cylinders",
    "slip_fl",
    "slip_fr",
    "slip_rl",
    "slip_rr",
    "is_shifting",
    "profile_tune_id",
    "time_ms",
    "gear_label",
    "speed_kmh",
    "speed_effective_ms",
    "rpm_pct",
    "throttle",
    "brake",
    "clutch",
    "power_kw",
    "drivetrain_name",
    "rear_slip",
    "front_slip",
];

pub fn gear_label(gear: u8) -> String {
    if gear == 0 {
        "R".to_string()
    } else if gear == 11 {
        "N".to_string()
    } else if gear > 11 {
        format!("S{}", gear - 11)
    } else {
        gear.to_string()
    }
}

pub fn format_text_line(rel_ms: u32, t: &Telemetry, prev_gear: Option<u8>) -> String {
    let shift = match prev_gear {
        Some(pg) if t.gear != pg => format!("  << {}->{}", gear_label(pg), gear_label(t.gear)),
        _ => String::new(),
    };
    let race = if t.is_race_on != 0 { 'Y' } else { 'N' };
    format!(
        "{rel_ms:7} ms  gear={:>2}  rpm={:6.0}/{:.0}  speed={:6.1} km/h  T={:.2} B={:.2}  pwr={:5.1} kW  trq={:5.0} Nm  race={race}{shift}",
        gear_label(t.gear),
        t.current_rpm,
        t.engine_max_rpm,
        t.speed_kmh(),
        t.throttle(),
        t.brake(),
        t.power_w / 1000.0,
        t.torque_nm,
    )
}

pub fn telemetry_record(rel_ms: u32, t: &Telemetry) -> Map<String, Value> {
    let mut rec = Map::new();
    rec.insert("is_race_on".into(), json!(t.is_race_on));
    rec.insert("engine_max_rpm".into(), json!(t.engine_max_rpm));
    rec.insert("current_rpm".into(), json!(t.current_rpm));
    rec.insert("accel_x".into(), json!(t.accel_x));
    rec.insert("accel_y".into(), json!(t.accel_y));
    rec.insert("accel_z".into(), json!(t.accel_z));
    rec.insert("vel_x".into(), json!(t.vel_x));
    rec.insert("vel_y".into(), json!(t.vel_y));
    rec.insert("vel_z".into(), json!(t.vel_z));
    rec.insert("ang_vel_x".into(), json!(t.ang_vel_x));
    rec.insert("ang_vel_y".into(), json!(t.ang_vel_y));
    rec.insert("ang_vel_z".into(), json!(t.ang_vel_z));
    rec.insert("speed_ms".into(), json!(t.speed_ms));
    rec.insert("power_w".into(), json!(t.power_w));
    rec.insert("torque_nm".into(), json!(t.torque_nm));
    rec.insert("boost_raw".into(), json!(t.boost_raw));
    rec.insert("accel_raw".into(), json!(t.accel_raw));
    rec.insert("brake_raw".into(), json!(t.brake_raw));
    rec.insert("clutch_raw".into(), json!(t.clutch_raw));
    rec.insert("gear".into(), json!(t.gear));
    rec.insert("car_ordinal".into(), json!(t.car_ordinal));
    rec.insert("car_class".into(), json!(t.car_class));
    rec.insert("pi".into(), json!(t.pi));
    rec.insert("session_timestamp".into(), json!(t.session_timestamp));
    rec.insert("idle_rpm".into(), json!(t.idle_rpm));
    rec.insert("drivetrain".into(), json!(t.drivetrain));
    rec.insert("num_cylinders".into(), json!(t.num_cylinders));
    rec.insert("slip_fl".into(), json!(t.slip_fl));
    rec.insert("slip_fr".into(), json!(t.slip_fr));
    rec.insert("slip_rl".into(), json!(t.slip_rl));
    rec.insert("slip_rr".into(), json!(t.slip_rr));
    rec.insert("is_shifting".into(), json!(t.is_shifting));
    rec.insert("profile_tune_id".into(), json!(t.profile_tune_id));
    rec.insert("time_ms".into(), json!(rel_ms));
    rec.insert("gear_label".into(), json!(gear_label(t.gear)));
    rec.insert("speed_kmh".into(), json!(round_n(t.speed_kmh(), 4)));
    rec.insert(
        "speed_effective_ms".into(),
        json!(round_n(t.speed_effective_ms(), 4)),
    );
    rec.insert("rpm_pct".into(), json!(round_n(t.rpm_pct(), 6)));
    rec.insert("throttle".into(), json!(round_n(t.throttle(), 6)));
    rec.insert("brake".into(), json!(round_n(t.brake(), 6)));
    rec.insert(
        "clutch".into(),
        json!(round_n(t.clutch_raw as f64 / 255.0, 6)),
    );
    rec.insert(
        "power_kw".into(),
        json!(round_n(t.power_w as f64 / 1000.0, 4)),
    );
    rec.insert("drivetrain_name".into(), json!(t.drivetrain_name()));
    rec.insert("rear_slip".into(), json!(round_n(t.rear_slip(), 4)));
    rec.insert("front_slip".into(), json!(round_n(t.front_slip(), 4)));
    rec
}

pub fn telemetry_record_row(rel_ms: u32, t: &Telemetry) -> Vec<String> {
    let rec = telemetry_record(rel_ms, t);
    TELEMETRY_RECORD_COLUMNS
        .iter()
        .map(|col| match rec.get(*col) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Bool(b)) => {
                if *b {
                    "True".to_string()
                } else {
                    "False".to_string()
                }
            }
            Some(v) => v.to_string(),
            None => String::new(),
        })
        .collect()
}

pub struct ReplayFormatStats {
    pub parsed: usize,
    pub skipped: usize,
    pub shifts: usize,
    pub duration_ms: u32,
    pub car_ordinal: Option<i32>,
    pub json_rows: Vec<Map<String, Value>>,
}

pub fn format_replay<W: Write>(
    path: &Path,
    out: &mut W,
    fmt: &str,
    shift_only: bool,
) -> Result<ReplayFormatStats, String> {
    let records = read_replay_records(path)?;
    let mut prev_gear: Option<u8> = None;
    let mut parsed = 0usize;
    let mut skipped = 0usize;
    let mut shifts = 0usize;
    let mut first_ms: Option<u32> = None;
    let mut last_ms: Option<u32> = None;
    let mut car_ordinal: Option<i32> = None;
    let mut tune_keys: BTreeSet<(i32, i32, i64)> = BTreeSet::new();
    let mut csv_rows: Vec<Vec<String>> = Vec::new();
    let mut json_rows: Vec<Map<String, Value>> = Vec::new();

    if fmt == "text" {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        writeln!(out, "# file: {name}").map_err(|e| e.to_string())?;
    }

    for (rel_ms, raw) in records {
        if first_ms.is_none() {
            first_ms = Some(rel_ms);
        }
        last_ms = Some(rel_ms);
        let Some(t) = parse_fh6_packet(&raw) else {
            skipped += 1;
            continue;
        };
        if car_ordinal.is_none() && t.car_ordinal != 0 {
            car_ordinal = Some(t.car_ordinal);
        }
        if t.is_race_on != 0 && t.car_ordinal != 0 {
            tune_keys.insert((t.car_ordinal, t.pi, t.engine_max_rpm as i64));
        }

        let gear_changed = prev_gear.is_some_and(|pg| t.gear != pg);
        if gear_changed {
            shifts += 1;
        }
        let include = !shift_only || gear_changed || prev_gear.is_none();

        if include {
            match fmt {
                "text" => {
                    writeln!(out, "{}", format_text_line(rel_ms, &t, prev_gear))
                        .map_err(|e| e.to_string())?;
                }
                "json" => {
                    json_rows.push(telemetry_record(rel_ms, &t));
                }
                "jsonl" => {
                    let line = serde_json::to_string(&Value::Object(telemetry_record(rel_ms, &t)))
                        .map_err(|e| e.to_string())?;
                    writeln!(out, "{line}").map_err(|e| e.to_string())?;
                }
                "csv" => {
                    csv_rows.push(telemetry_record_row(rel_ms, &t));
                }
                _ => {}
            }
        }

        prev_gear = Some(t.gear);
        parsed += 1;
    }

    if fmt == "csv" && !csv_rows.is_empty() {
        write_csv_rows(out, &TELEMETRY_RECORD_COLUMNS, &csv_rows).map_err(|e| e.to_string())?;
    } else if fmt == "summary" {
        let duration_s =
            (last_ms.unwrap_or(0).saturating_sub(first_ms.unwrap_or(0))) as f64 / 1000.0;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        writeln!(out, "{name}").map_err(|e| e.to_string())?;
        writeln!(out, "  packets: {parsed} parsed, {skipped} skipped")
            .map_err(|e| e.to_string())?;
        writeln!(out, "  duration: {duration_s:.2} s").map_err(|e| e.to_string())?;
        writeln!(out, "  gear changes: {shifts}").map_err(|e| e.to_string())?;
        if let Some(co) = car_ordinal {
            writeln!(out, "  car_ordinal: {co}").map_err(|e| e.to_string())?;
        }
        if !tune_keys.is_empty() {
            writeln!(out, "  tune variants (car_ordinal, pi, max_rpm):")
                .map_err(|e| e.to_string())?;
            for (co, pi, max_rpm) in &tune_keys {
                writeln!(out, "    - ({co}, {pi}, {max_rpm})").map_err(|e| e.to_string())?;
            }
        }
        writeln!(out).map_err(|e| e.to_string())?;
    }

    let duration_ms = match (first_ms, last_ms) {
        (Some(f), Some(l)) => l.saturating_sub(f),
        _ => 0,
    };

    Ok(ReplayFormatStats {
        parsed,
        skipped,
        shifts,
        duration_ms,
        car_ordinal,
        json_rows,
    })
}

pub fn format_paths<W: Write>(
    paths: &[PathBuf],
    out: &mut W,
    fmt: &str,
    shift_only: bool,
) -> Result<(), String> {
    if paths.is_empty() {
        return Err("no input files matched".to_string());
    }

    let mut total_parsed = 0usize;
    let mut total_skipped = 0usize;
    let mut total_shifts = 0usize;
    let mut all_json: Vec<Value> = Vec::new();

    for (i, path) in paths.iter().enumerate() {
        let mut stats = format_replay(path, out, fmt, shift_only)?;
        total_parsed += stats.parsed;
        total_skipped += stats.skipped;
        total_shifts += stats.shifts;

        if fmt == "json" {
            let fname = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            for row in &mut stats.json_rows {
                if paths.len() > 1 {
                    row.insert("_source_file".into(), Value::String(fname.clone()));
                }
            }
            for row in stats.json_rows {
                all_json.push(Value::Object(row));
            }
        }

        if fmt == "text" && paths.len() > 1 && i < paths.len() - 1 {
            writeln!(out).map_err(|e| e.to_string())?;
        }
    }

    if fmt == "json" && !all_json.is_empty() {
        let pretty = serde_json::to_string_pretty(&all_json).map_err(|e| e.to_string())?;
        writeln!(out, "{pretty}").map_err(|e| e.to_string())?;
    }

    if paths.len() > 1 && fmt == "text" {
        writeln!(
            out,
            "\n# total: {total_parsed} packets, {total_skipped} skipped, {total_shifts} gear changes"
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn resolve_paths(patterns: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for pattern in patterns {
        if pattern.contains(['*', '?', '[', ']']) {
            let mut matched: Vec<PathBuf> = glob::glob(pattern)
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .collect();
            matched.sort();
            paths.extend(matched);
        } else {
            let p = PathBuf::from(pattern);
            if p.exists() {
                paths.push(p);
            } else {
                return Err(format!("file not found: {pattern}"));
            }
        }
    }
    Ok(paths)
}
