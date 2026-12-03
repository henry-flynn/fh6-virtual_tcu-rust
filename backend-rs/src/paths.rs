use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Returns true when running from a packaged/release installation rather than `cargo` / dev tree.
pub fn is_frozen() -> bool {
    if cfg!(test) {
        return false;
    }
    if std::env::var_os("TCU_DEV_MODE").is_some_and(|v| v == "1") {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    !is_cargo_target_exe(&exe)
}

fn is_cargo_target_exe(exe: &Path) -> bool {
    let mut prev_is_target = false;
    for comp in exe.components() {
        let s = comp.as_os_str().to_string_lossy();
        if prev_is_target && (s == "debug" || s == "deps" || s == "x86_64-pc-windows-msvc") {
            return true;
        }
        prev_is_target = s == "target";
    }
    false
}

/// Directory containing the executable (packaged) or current working directory (dev).
pub fn install_dir() -> PathBuf {
    if is_frozen() {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                return parent.to_path_buf();
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Root for read-only bundled assets (executable directory when packaged, repo root in dev).
pub fn bundle_root() -> PathBuf {
    if is_frozen() {
        return install_dir();
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("web-dist").is_dir() {
            return cwd;
        }
        if let Some(parent) = cwd.parent() {
            if parent.join("web-dist").is_dir() {
                return parent.to_path_buf();
            }
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or(manifest_dir)
}

fn appdata_dir() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Virtual_TCU_Rust");
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return PathBuf::from(home)
            .join("AppData")
            .join("Roaming")
            .join("Virtual_TCU_Rust");
    }
    PathBuf::from(".").join("Virtual_TCU_Rust")
}

/// Copy `tcu_config.json` and `tcu_profiles.json` from `legacy_dir` into `data_dir` if missing.
/// Never overwrites existing target files and never deletes source files.
pub fn migrate_legacy_files(legacy_dir: &Path, data_dir: &Path) {
    if legacy_dir == data_dir {
        return;
    }
    for name in ["tcu_config.json", "tcu_profiles.json"] {
        let source = legacy_dir.join(name);
        let target = data_dir.join(name);
        if target.exists() || !source.is_file() {
            continue;
        }
        match fs::copy(&source, &target) {
            Ok(_) => println!("  [OK] Migrated {name} to {}", data_dir.display()),
            Err(exc) => println!("  [!] Could not migrate {name}: {exc}"),
        }
    }
}

/// Stable writable data directory (`%APPDATA%/Virtual_TCU_Rust` when packaged, `cwd` in dev).
pub fn user_data_dir() -> PathBuf {
    if let Some(override_dir) = std::env::var_os("TCU_DATA_DIR") {
        let p = PathBuf::from(override_dir);
        let _ = fs::create_dir_all(&p);
        return p;
    }
    if is_frozen() {
        let data = appdata_dir();
        let _ = fs::create_dir_all(&data);
        migrate_legacy_files(&install_dir(), &data);
        data
    } else {
        let data = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let _ = fs::create_dir_all(&data);
        data
    }
}

/// Directory containing compiled dashboard static assets (`index.html` and `assets/`).
pub fn web_dist_dir() -> PathBuf {
    let root = bundle_root();
    let dist_layout = root.join("web-dist");
    if dist_layout.is_dir() {
        return dist_layout;
    }
    let direct_layout = root.join("web").join("dist");
    if direct_layout.is_dir() {
        return direct_layout;
    }
    dist_layout
}

pub fn config_file() -> PathBuf {
    user_data_dir().join("tcu_config.json")
}

pub fn profiles_file() -> PathBuf {
    user_data_dir().join("tcu_profiles.json")
}

pub fn log_dir() -> PathBuf {
    let d = user_data_dir().join("logs");
    let _ = fs::create_dir_all(&d);
    d
}

pub fn crash_log_path() -> PathBuf {
    user_data_dir().join("crash.log")
}

/// Atomically write UTF-8 text to `path` via a sibling `<filename>.tmp` file.
pub fn atomic_write_str(path: &Path, content: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let file_name = path
        .file_name()
        .map(|n| format!("{}.tmp", n.to_string_lossy()))
        .unwrap_or_else(|| "tmp.tmp".to_string());
    let temp_path = path.with_file_name(file_name);
    fs::write(&temp_path, content.as_bytes())?;
    fs::rename(&temp_path, path)
}

#[cfg(test)]
mod tests {
    use super::appdata_dir;
    use std::ffi::OsStr;

    #[test]
    fn appdata_dir_uses_isolated_rust_folder() {
        assert_eq!(appdata_dir().file_name(), Some(OsStr::new("Virtual_TCU_Rust")));
    }
}
