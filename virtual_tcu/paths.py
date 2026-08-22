"""Runtime path resolution for dev and PyInstaller frozen builds."""

from __future__ import annotations

import os
import shutil
import sys
from pathlib import Path


def is_frozen() -> bool:
    return bool(getattr(sys, "frozen", False))


def bundle_root() -> Path:
    """Read-only bundle root (_MEIPASS when frozen, repo root in dev)."""
    if is_frozen():
        return Path(sys._MEIPASS)
    return Path(__file__).resolve().parent.parent


def install_dir() -> Path:
    """Directory containing VirtualTCU.exe (frozen) or project cwd (dev)."""
    if is_frozen():
        return Path(sys.executable).resolve().parent
    return Path.cwd()


def _appdata_dir() -> Path:
    root = Path(os.environ.get("APPDATA", Path.home() / "AppData" / "Roaming"))
    return root / "VirtualTCU"


def _migrate_legacy_frozen_data(data: Path) -> None:
    legacy = install_dir()
    if legacy == data:
        return
    for name in ("tcu_config.json", "tcu_profiles.json"):
        source = legacy / name
        target = data / name
        if target.exists() or not source.is_file():
            continue
        try:
            shutil.copy2(source, target)
            print(f"  [OK] Migrated {name} to {data}")
        except OSError as exc:
            print(f"  [!] Could not migrate {name}: {exc}")


def user_data_dir() -> Path:
    """Stable writable data directory (APPDATA when frozen, cwd in dev)."""
    if is_frozen():
        data = _appdata_dir()
        data.mkdir(parents=True, exist_ok=True)
        _migrate_legacy_frozen_data(data)
    else:
        data = Path.cwd()
        data.mkdir(parents=True, exist_ok=True)
    return data


def web_dist_dir() -> Path:
    return bundle_root() / "virtual_tcu" / "web" / "dist"


def config_file() -> Path:
    return user_data_dir() / "tcu_config.json"


def profiles_file() -> Path:
    return user_data_dir() / "tcu_profiles.json"


def log_dir() -> Path:
    d = user_data_dir() / "logs"
    d.mkdir(parents=True, exist_ok=True)
    return d


def last_run_marker() -> Path:
    return user_data_dir() / ".tcu_last_run"
