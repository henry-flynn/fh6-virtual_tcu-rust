use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;

use clap::{Parser, ValueEnum};

use virtual_tcu::logic::analyze_shift_latency;
use virtual_tcu::telemetry::replay::{format_paths, resolve_paths};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ReplayFormat {
    Text,
    Csv,
    Json,
    Jsonl,
    Summary,
}

impl ReplayFormat {
    fn as_str(self) -> &'static str {
        match self {
            ReplayFormat::Text => "text",
            ReplayFormat::Csv => "csv",
            ReplayFormat::Json => "json",
            ReplayFormat::Jsonl => "jsonl",
            ReplayFormat::Summary => "summary",
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "tcu-replay",
    about = "Format Virtual TCU replay logs (.bin / .bin.gz) to readable output."
)]
struct ReplayCli {
    /// Replay log file(s) or glob patterns, e.g. logs/tcu_replay_*.bin.gz
    #[arg(required = true)]
    files: Vec<String>,

    /// Write to file instead of stdout
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Output format
    #[arg(long, value_enum, default_value_t = ReplayFormat::Text)]
    format: ReplayFormat,

    /// Only print rows where gear changed
    #[arg(long)]
    shift_only: bool,

    /// Analyze shift latency (time from command to actual gear change)
    #[arg(long)]
    clutch_ab: bool,
}

fn run(cli: ReplayCli) -> Result<(), String> {
    let paths = resolve_paths(&cli.files)?;
    if paths.is_empty() {
        return Err("no input files matched".to_string());
    }

    let mut out_writer: Box<dyn Write> = if let Some(ref out_path) = cli.output {
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let file = File::create(out_path).map_err(|e| e.to_string())?;
        Box::new(BufWriter::new(file))
    } else {
        Box::new(BufWriter::new(io::stdout().lock()))
    };

    let res = if cli.clutch_ab {
        analyze_shift_latency(&paths, &mut out_writer)
    } else {
        format_paths(&paths, &mut out_writer, cli.format.as_str(), cli.shift_only)
    };
    let _ = out_writer.flush();

    if let Some(ref out_path) = cli.output {
        eprintln!("[replay] wrote {}", out_path.display());
    }
    res
}

fn main() {
    let cli = ReplayCli::parse();
    if let Err(err) = run(cli) {
        eprintln!("[replay] {err}");
        std::process::exit(1);
    }
}
