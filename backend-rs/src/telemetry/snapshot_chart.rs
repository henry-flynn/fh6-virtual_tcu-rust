use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Escape a single CSV field according to RFC 4180.
pub fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let escaped = field.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        field.to_string()
    }
}

/// Write a CSV header and rows using `\r\n` line endings (matching Python `csv.writer`).
pub fn write_csv_rows<W: Write>(
    writer: &mut W,
    headers: &[&str],
    rows: &[Vec<String>],
) -> std::io::Result<()> {
    let header_line: Vec<String> = headers.iter().map(|h| csv_escape(h)).collect();
    write!(writer, "{}\r\n", header_line.join(","))?;
    for row in rows {
        let line: Vec<String> = row.iter().map(|c| csv_escape(c)).collect();
        write!(writer, "{}\r\n", line.join(","))?;
    }
    Ok(())
}

/// Parse RFC-4180 CSV content into a vector of column-name -> value maps.
pub fn parse_csv_dicts(content: &str) -> Vec<HashMap<String, String>> {
    let clean = content.strip_prefix('\u{feff}').unwrap_or(content);
    let records = parse_csv_records(clean);
    let Some((headers, data_rows)) = records.split_first() else {
        return Vec::new();
    };
    let mut result = Vec::with_capacity(data_rows.len());
    for row in data_rows {
        let mut map = HashMap::with_capacity(headers.len());
        for (idx, col) in headers.iter().enumerate() {
            let val = row.get(idx).cloned().unwrap_or_default();
            map.insert(col.clone(), val);
        }
        result.push(map);
    }
    result
}

fn parse_csv_records(input: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                _ => field.push(ch),
            }
        }
    }

    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

fn parse_float(value: Option<&String>, default: f64) -> f64 {
    match value {
        Some(s) if !s.is_empty() => s.trim().parse::<f64>().unwrap_or(default),
        _ => default,
    }
}

fn time_axis(rows: &[HashMap<String, String>]) -> Vec<f64> {
    if rows.is_empty() {
        return Vec::new();
    }
    if rows[0].contains_key("timestamp_ms") {
        let t0 = parse_float(rows[0].get("timestamp_ms"), 0.0);
        return rows
            .iter()
            .map(|r| (parse_float(r.get("timestamp_ms"), 0.0) - t0) / 1000.0)
            .collect();
    }
    if rows[0].contains_key("time_ms") {
        let t0 = parse_float(rows[0].get("time_ms"), 0.0);
        return rows
            .iter()
            .map(|r| (parse_float(r.get("time_ms"), 0.0) - t0) / 1000.0)
            .collect();
    }
    (0..rows.len()).map(|i| i as f64).collect()
}

fn x_axis_label(rows: &[HashMap<String, String>]) -> &'static str {
    if rows.is_empty()
        || rows[0].contains_key("timestamp_ms")
        || rows[0].contains_key("time_ms")
    {
        "Time (s)"
    } else {
        "Frame"
    }
}

fn series(rows: &[HashMap<String, String>], key: &str) -> Vec<Option<f64>> {
    if rows.is_empty() || !rows[0].contains_key(key) {
        return Vec::new();
    }
    rows.iter()
        .map(|r| Some(parse_float(r.get(key), 0.0)))
        .collect()
}

fn slip_series(rows: &[HashMap<String, String>]) -> Vec<Option<f64>> {
    if rows.is_empty() {
        return Vec::new();
    }
    if rows[0].contains_key("max_slip_ratio") {
        return rows
            .iter()
            .map(|r| Some(parse_float(r.get("max_slip_ratio"), 0.0)))
            .collect();
    }
    let front = series(rows, "front_slip");
    let rear = series(rows, "rear_slip");
    if !front.is_empty() && !rear.is_empty() {
        return front
            .into_iter()
            .zip(rear)
            .map(|(f, r)| Some(f.unwrap_or(0.0).max(r.unwrap_or(0.0))))
            .collect();
    }
    if !front.is_empty() {
        front
    } else {
        rear
    }
}

fn scale(values: &[Option<f64>]) -> (f64, f64) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut any = false;
    for v in values.iter().flatten() {
        any = true;
        lo = lo.min(*v);
        hi = hi.max(*v);
    }
    if !any {
        return (0.0, 1.0);
    }
    if hi <= lo {
        hi = lo + 1.0;
    }
    let span = hi - lo;
    (lo - span * 0.05, hi + span * 0.05)
}

struct SeriesSpec<'a> {
    label: &'a str,
    ys: Vec<Option<f64>>,
    color: &'a str,
    step: bool,
}

fn combined_scale(series_list: &[SeriesSpec<'_>]) -> (f64, f64) {
    let mut all = Vec::new();
    for s in series_list {
        all.extend(s.ys.iter().copied());
    }
    scale(&all)
}

fn format_tick(value: f64) -> String {
    let abs = value.abs();
    if abs >= 100.0 {
        format!("{value:.0}")
    } else if abs >= 10.0 {
        format!("{value:.1}")
    } else if abs == 0.0 {
        "0".to_string()
    } else {
        // Approximate Python's `.2g` for values in (-10, 10)
        let exp = abs.log10().floor() as i32;
        let decimals = (1 - exp).max(0) as usize;
        let s = format!("{value:.decimals$}");
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    }
}

fn linear_ticks(y_min: f64, y_max: f64, count: usize) -> Vec<f64> {
    if count < 2 {
        return vec![y_min, y_max];
    }
    let step = (y_max - y_min) / (count as f64 - 1.0);
    (0..count).map(|i| y_min + i as f64 * step).collect()
}

struct ChartGeom {
    width: i32,
    height: i32,
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
    plot_w: i32,
    plot_h: i32,
}

impl ChartGeom {
    fn new(width: i32, height: i32, dual_y: bool) -> Self {
        let left = 58;
        let right = width - if dual_y { 52 } else { 16 };
        let top = 26;
        let bottom = height - 42;
        Self {
            width,
            height,
            left,
            right,
            top,
            bottom,
            plot_w: right - left,
            plot_h: bottom - top,
        }
    }

    fn px(&self, x: f64, xs: &[f64]) -> f64 {
        let x0 = xs[0];
        let x1 = xs[xs.len() - 1];
        let span = if (x1 - x0) != 0.0 { x1 - x0 } else { 1.0 };
        self.left as f64 + (x - x0) / span * self.plot_w as f64
    }

    fn py(&self, y: f64, y_min: f64, y_max: f64) -> f64 {
        let span = if (y_max - y_min) != 0.0 {
            y_max - y_min
        } else {
            1.0
        };
        self.top as f64 + (1.0 - (y - y_min) / span) * self.plot_h as f64
    }
}

fn polyline(
    geom: &ChartGeom,
    xs: &[f64],
    ys: &[Option<f64>],
    y_min: f64,
    y_max: f64,
    color: &str,
    stroke_width: f64,
    step: bool,
) -> String {
    if xs.is_empty() || y_max <= y_min {
        return String::new();
    }
    let mut points = Vec::new();
    for (&x, y_opt) in xs.iter().zip(ys.iter()) {
        if let Some(y) = y_opt {
            points.push((geom.px(x, xs), geom.py(*y, y_min, y_max)));
        }
    }
    if points.is_empty() {
        return String::new();
    }
    if points.len() < 2 {
        let (x, y) = points[0];
        return format!(
            r#"<circle cx="{x:.2}" cy="{y:.2}" r="3" fill="{color}" stroke="{color}" stroke-width="{stroke_width}"/>"#
        );
    }

    let d = if step {
        let mut parts = vec![format!("M {:.2} {:.2}", points[0].0, points[0].1)];
        for w in points.windows(2) {
            let (_, y_prev) = w[0];
            let (x_cur, y_cur) = w[1];
            parts.push(format!("L {x_cur:.2} {y_prev:.2} L {x_cur:.2} {y_cur:.2}"));
        }
        parts.join(" ")
    } else {
        points
            .iter()
            .enumerate()
            .map(|(i, (x, y))| {
                let cmd = if i == 0 { "M" } else { "L" };
                format!("{cmd} {x:.2} {y:.2}")
            })
            .collect::<Vec<_>>()
            .join(" ")
    };

    format!(r#"<path d="{d}" fill="none" stroke="{color}" stroke-width="{stroke_width}"/>"#)
}

fn vline(geom: &ChartGeom, xs: &[f64], trigger_idx: usize) -> String {
    if xs.is_empty() || trigger_idx >= xs.len() {
        return String::new();
    }
    let x = geom.px(xs[trigger_idx], xs);
    format!(
        r##"<line x1="{x:.2}" y1="{}" x2="{x:.2}" y2="{:.2}" stroke="#ef4444" stroke-width="1.5" stroke-dasharray="4 3"/>"##,
        geom.top, geom.bottom as f64
    )
}

fn axis_layer(
    geom: &ChartGeom,
    xs: &[f64],
    x_label: &str,
    y_left: Option<(&str, f64, f64)>,
    y_right: Option<(&str, f64, f64)>,
) -> String {
    let mut parts = vec![
        format!(
            r##"<rect x="{}" y="{}" width="{}" height="{}" fill="#0f172a" rx="4"/>"##,
            geom.left, geom.top, geom.plot_w, geom.plot_h
        ),
        format!(
            r#"<line x1="{}" y1="{}" x2="{}" y2="{}" class="axis-line"/>"#,
            geom.left, geom.bottom, geom.right, geom.bottom
        ),
    ];

    if let Some((label, y_min, y_max)) = y_left {
        parts.push(format!(
            r#"<line x1="{}" y1="{}" x2="{}" y2="{}" class="axis-line"/>"#,
            geom.left, geom.top, geom.left, geom.bottom
        ));
        let cy = geom.top as f64 + geom.plot_h as f64 / 2.0;
        parts.push(format!(
            r#"<text x="14" y="{cy:.2}" transform="rotate(-90 14 {cy:.2})" text-anchor="middle" class="axis-title">{}</text>"#,
            html_escape(label)
        ));
        for tick in linear_ticks(y_min, y_max, 5) {
            let y = geom.py(tick, y_min, y_max);
            parts.push(format!(
                r#"<line x1="{}" y1="{y:.2}" x2="{}" y2="{y:.2}" class="grid-line"/>"#,
                geom.left, geom.right
            ));
            parts.push(format!(
                r#"<line x1="{}" y1="{y:.2}" x2="{}" y2="{y:.2}" class="tick-line"/>"#,
                geom.left - 4,
                geom.left
            ));
            parts.push(format!(
                r#"<text x="{}" y="{:.2}" text-anchor="end" class="tick-label">{}</text>"#,
                geom.left - 8,
                y + 3.5,
                format_tick(tick)
            ));
        }
    }

    if let Some((label, y_min, y_max)) = y_right {
        parts.push(format!(
            r#"<line x1="{}" y1="{}" x2="{}" y2="{}" class="axis-line"/>"#,
            geom.right, geom.top, geom.right, geom.bottom
        ));
        let cy = geom.top as f64 + geom.plot_h as f64 / 2.0;
        let rx = (geom.width - 10) as f64;
        parts.push(format!(
            r#"<text x="{}" y="{cy:.2}" transform="rotate(90 {rx:.2} {cy:.2})" text-anchor="middle" class="axis-title">{}</text>"#,
            geom.width - 10,
            html_escape(label)
        ));
        for tick in linear_ticks(y_min, y_max, 5) {
            let y = geom.py(tick, y_min, y_max);
            parts.push(format!(
                r#"<line x1="{}" y1="{y:.2}" x2="{}" y2="{y:.2}" class="tick-line"/>"#,
                geom.right,
                geom.right + 4
            ));
            parts.push(format!(
                r#"<text x="{}" y="{:.2}" text-anchor="start" class="tick-label">{}</text>"#,
                geom.right + 8,
                y + 3.5,
                format_tick(tick)
            ));
        }
    }

    if !xs.is_empty() {
        let x0 = xs[0];
        let x1 = xs[xs.len() - 1];
        for tick in linear_ticks(x0, x1, 5) {
            let x = geom.px(tick, xs);
            parts.push(format!(
                r#"<line x1="{x:.2}" y1="{}" x2="{x:.2}" y2="{}" class="grid-line"/>"#,
                geom.top, geom.bottom
            ));
            parts.push(format!(
                r#"<line x1="{x:.2}" y1="{}" x2="{x:.2}" y2="{}" class="tick-line"/>"#,
                geom.bottom,
                geom.bottom + 4
            ));
            parts.push(format!(
                r#"<text x="{x:.2}" y="{}" text-anchor="middle" class="tick-label">{}</text>"#,
                geom.bottom + 16,
                format_tick(tick)
            ));
        }
    }

    let cx = geom.left as f64 + geom.plot_w as f64 / 2.0;
    parts.push(format!(
        r#"<text x="{cx:.2}" y="{}" text-anchor="middle" class="axis-title">{}</text>"#,
        geom.height - 6,
        html_escape(x_label)
    ));
    parts.join("\n    ")
}

#[allow(clippy::too_many_arguments)]
fn panel_svg(
    title: &str,
    xs: &[f64],
    series_list: &[SeriesSpec<'_>],
    y2_series: Option<&[SeriesSpec<'_>]>,
    trigger_idx: Option<usize>,
    x_label: &str,
    y_left_label: Option<&str>,
    y_right_label: Option<&str>,
    shared_left_scale: bool,
) -> String {
    let width = 720;
    let height = 220;
    let dual_y = y2_series.is_some_and(|s| !s.is_empty());
    let geom = ChartGeom::new(width, height, dual_y);

    let (y_left_min, y_left_max) = if !series_list.is_empty() {
        if shared_left_scale {
            combined_scale(series_list)
        } else {
            scale(&series_list[0].ys)
        }
    } else {
        (0.0, 1.0)
    };

    let (y_right_min, y_right_max) = match y2_series {
        Some(s2) if !s2.is_empty() => scale(&s2[0].ys),
        _ => (0.0, 1.0),
    };

    let mut paths = String::new();
    for s in series_list {
        let (y_min, y_max) = if shared_left_scale {
            (y_left_min, y_left_max)
        } else {
            scale(&s.ys)
        };
        paths.push_str(&polyline(
            &geom, xs, &s.ys, y_min, y_max, s.color, 2.0, s.step,
        ));
    }

    let mut y2_paths = String::new();
    if let Some(s2) = y2_series {
        for s in s2 {
            y2_paths.push_str(&polyline(
                &geom,
                xs,
                &s.ys,
                y_right_min,
                y_right_max,
                s.color,
                2.0,
                false,
            ));
        }
    }

    let y_left = y_left_label
        .filter(|_| !series_list.is_empty())
        .map(|l| (l, y_left_min, y_left_max));
    let y_right = y_right_label
        .filter(|_| y2_series.is_some_and(|s| !s.is_empty()))
        .map(|l| (l, y_right_min, y_right_max));

    let axes = axis_layer(&geom, xs, x_label, y_left, y_right);
    let vline_svg = trigger_idx.map(|i| vline(&geom, xs, i)).unwrap_or_default();

    let mut legend_parts: Vec<String> = series_list
        .iter()
        .map(|s| {
            format!(
                r#"<span class="lg"><i style="background:{}"></i>{}</span>"#,
                s.color,
                html_escape(s.label)
            )
        })
        .collect();
    if let Some(s2) = y2_series {
        for s in s2 {
            legend_parts.push(format!(
                r#"<span class="lg"><i style="background:{}"></i>{}</span>"#,
                s.color,
                html_escape(s.label)
            ));
        }
    }
    let legend = legend_parts.join(" ");

    format!(
        r#"
<section class="panel">
  <h3>{}</h3>
  <div class="legend">{legend}</div>
  <svg viewBox="0 0 {width} {height}" width="100%" height="{height}" role="img">
    {axes}
    {paths}{y2_paths}{vline_svg}
  </svg>
</section>"#,
        html_escape(title)
    )
}

pub fn chart_rows_to_html(rows: &[HashMap<String, String>], title: &str) -> Option<String> {
    if rows.is_empty() {
        return None;
    }

    let xs = time_axis(rows);
    let x_label = x_axis_label(rows);
    let trigger_idx = if xs.len() > 1 {
        Some(xs.len().saturating_sub(60))
    } else {
        Some(0)
    };

    let rpm = series(rows, "rpm_pct");
    let speed = series(rows, "speed_kmh");
    let throttle = series(rows, "throttle");
    let brake = series(rows, "brake");
    let gear = series(rows, "gear");
    let slip = slip_series(rows);

    let p1_s1: Vec<SeriesSpec<'_>> = if rpm.is_empty() {
        vec![]
    } else {
        vec![SeriesSpec {
            label: "RPM %",
            ys: rpm.clone(),
            color: "#3b82f6",
            step: false,
        }]
    };
    let p1_s2: Vec<SeriesSpec<'_>> = if speed.is_empty() {
        vec![]
    } else {
        vec![SeriesSpec {
            label: "Speed (km/h)",
            ys: speed.clone(),
            color: "#a855f7",
            step: false,
        }]
    };

    let mut p2_s1 = Vec::new();
    if !throttle.is_empty() {
        p2_s1.push(SeriesSpec {
            label: "Throttle %",
            ys: throttle.clone(),
            color: "#22c55e",
            step: false,
        });
    }
    if !brake.is_empty() {
        p2_s1.push(SeriesSpec {
            label: "Brake %",
            ys: brake.clone(),
            color: "#ef4444",
            step: false,
        });
    }

    let p3_s1: Vec<SeriesSpec<'_>> = if gear.is_empty() {
        vec![]
    } else {
        vec![SeriesSpec {
            label: "Gear",
            ys: gear.clone(),
            color: "#f97316",
            step: true,
        }]
    };
    let p3_s2: Vec<SeriesSpec<'_>> = if slip.is_empty() {
        vec![]
    } else {
        vec![SeriesSpec {
            label: "Max slip",
            ys: slip.clone(),
            color: "#22d3ee",
            step: false,
        }]
    };

    let panels = [
        panel_svg(
            "Engine RPM % vs Speed",
            &xs,
            &p1_s1,
            if p1_s2.is_empty() { None } else { Some(&p1_s2) },
            trigger_idx,
            x_label,
            if rpm.is_empty() { None } else { Some("RPM %") },
            if speed.is_empty() { None } else { Some("Speed (km/h)") },
            false,
        ),
        panel_svg(
            "Driver Inputs (Throttle / Brake)",
            &xs,
            &p2_s1,
            None,
            trigger_idx,
            x_label,
            if throttle.is_empty() && brake.is_empty() {
                None
            } else {
                Some("Pedal %")
            },
            None,
            true,
        ),
        panel_svg(
            "TCU State & Slip",
            &xs,
            &p3_s1,
            if p3_s2.is_empty() { None } else { Some(&p3_s2) },
            trigger_idx,
            x_label,
            if gear.is_empty() { None } else { Some("Gear") },
            if slip.is_empty() { None } else { Some("Slip ratio") },
            false,
        ),
    ];

    let body = panels.join("\n");
    let safe_title = html_escape(title);
    Some(format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8"/>
  <meta name="viewport" content="width=device-width, initial-scale=1"/>
  <title>{safe_title}</title>
  <style>
    body {{ margin: 0; font-family: system-ui, sans-serif; background: #020617; color: #e2e8f0; }}
    header {{ padding: 16px 20px; border-bottom: 1px solid #1e293b; }}
    header h1 {{ margin: 0; font-size: 1.1rem; }}
    header p {{ margin: 6px 0 0; color: #94a3b8; font-size: 0.85rem; }}
    main {{ padding: 12px 16px 24px; max-width: 960px; margin: 0 auto; }}
    .panel {{ margin-bottom: 18px; }}
    .panel h3 {{ margin: 0 0 8px; font-size: 0.95rem; }}
    .legend {{ margin-bottom: 6px; font-size: 0.8rem; color: #cbd5e1; }}
    .lg {{ margin-right: 12px; }}
    .lg i {{
      display: inline-block; width: 10px; height: 10px; border-radius: 2px;
      margin-right: 4px; vertical-align: middle;
    }}
    svg {{ background: #0b1220; border-radius: 8px; border: 1px solid #1e293b; }}
    .axis-title {{ fill: #94a3b8; font-size: 11px; font-family: system-ui, sans-serif; }}
    .tick-label {{ fill: #64748b; font-size: 10px; font-family: system-ui, sans-serif; }}
    .axis-line {{ stroke: #475569; stroke-width: 1.2; }}
    .tick-line {{ stroke: #475569; stroke-width: 1; }}
    .grid-line {{ stroke: #1e293b; stroke-width: 1; }}
  </style>
</head>
<body>
  <header>
    <h1>{safe_title}</h1>
    <p>red dashed line ≈ snapshot trigger</p>
  </header>
  <main>
{body}
  </main>
</body>
</html>
"#
    ))
}

pub fn write_chart_html(
    rows: &[HashMap<String, String>],
    out_path: &Path,
    title: Option<&str>,
) -> Option<PathBuf> {
    let fallback_title = out_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "chart".to_string());
    let html = chart_rows_to_html(rows, title.unwrap_or(&fallback_title))?;
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() && fs::create_dir_all(parent).is_err() {
            return None;
        }
    }
    match fs::write(out_path, html.as_bytes()) {
        Ok(()) => {
            if let Some(name) = out_path.file_name() {
                println!("[SnapshotChart] Wrote {}", name.to_string_lossy());
            }
            Some(out_path.to_path_buf())
        }
        Err(e) => {
            println!("[SnapshotChart] Failed to write chart: {e}");
            None
        }
    }
}

pub fn render_chart_html(
    csv_path: &Path,
    out_path: Option<&Path>,
    delete_source: bool,
) -> Option<PathBuf> {
    if !csv_path.is_file() {
        return None;
    }
    let content = fs::read_to_string(csv_path).ok()?;
    let rows = parse_csv_dicts(&content);
    let stem = csv_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "chart".to_string());
    let default_dest = csv_path.with_file_name(format!("{stem}.chart.html"));
    let dest = out_path.unwrap_or(&default_dest);
    let title = csv_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    let result = write_chart_html(&rows, dest, title.as_deref());
    if result.is_some() && delete_source {
        let _ = fs::remove_file(csv_path);
    }
    result
}
