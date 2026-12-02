use std::fs;
use std::io::{self, BufRead, Write};
use std::process::Command;

use windows_sys::Win32::System::Console::{SetConsoleCP, SetConsoleOutputCP};

use crate::paths;

pub fn configure_stdio_utf8() {
    unsafe {
        SetConsoleOutputCP(65001);
        SetConsoleCP(65001);
    }
}

pub fn spawn_self_restart() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    Command::new(exe).args(args).spawn()?;
    Ok(())
}

pub fn write_crash_log(message: &str) {
    let log_path = paths::crash_log_path();
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&log_path, message.as_bytes());
}

pub fn pause_before_exit(code: i32) {
    if code == 0 && !paths::is_frozen() {
        return;
    }
    print!("\nPress Enter to exit...");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().lock().read_line(&mut line);
}

pub fn report_fatal(message: &str, interactive_pause: bool) -> ! {
    configure_stdio_utf8();
    println!("\n[ERROR] {message}");
    write_crash_log(message);
    println!("\n  Crash log: {}", paths::crash_log_path().display());
    if interactive_pause {
        pause_before_exit(1);
    }
    std::process::exit(1);
}
