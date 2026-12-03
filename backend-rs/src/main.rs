use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "virtual_tcu", about = "Virtual TCU for Forza Horizon 6")]
struct Cli {
    /// Run as a headless backend emitting `[backend-ready]` and listening on stdin for `shutdown`.
    #[arg(long)]
    backend_only: bool,

    /// Override writable data directory (config, profiles, logs).
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

fn main() {
    let cli = Cli::parse();
    let code = virtual_tcu::app::run_app(cli.backend_only, cli.data_dir);
    if code != 0 {
        std::process::exit(code);
    }
}
