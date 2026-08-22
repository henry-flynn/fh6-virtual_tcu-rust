"""Per-tune profile keys and ratio-drift slot splitting."""

import json

from tests.conftest import CAR_KEY, CAR_KEY_BASE, make_telemetry
from virtual_tcu.config.store import ConfigStore  # noqa: E402
from virtual_tcu.input.interface import OutputInterface  # noqa: E402
from virtual_tcu.logic.tcu import TCULogic  # noqa: E402
from virtual_tcu.storage.profiles import ProfileStore  # noqa: E402
from virtual_tcu.telemetry.car_key import storage_key  # noqa: E402
from virtual_tcu.telemetry.logger import TelemetryLogger  # noqa: E402


class _Out(OutputInterface):
    @property
    def key_up(self) -> str:
        return "e"

    @property
    def key_down(self) -> str:
        return "q"

    def is_self_press(self, key: str) -> bool:
        return False

    def shift_to(self, from_gear: int, target_gear: int):
        pass

    def shutdown(self):
        pass


def test_profile_store_legacy_three_part_key(tmp_path):
    prof = ProfileStore(path=str(tmp_path / "prof.json"))
    prof.data["100_5_800"] = {"gear_ratios": {"1": 100.0}, "gear_counts": {"1": 10}}
    prof.save()

    got = prof.get(CAR_KEY)
    assert got is not None
    assert got["gear_ratios"]["1"] == 100.0


def test_profile_store_four_part_storage_key(tmp_path):
    prof = ProfileStore(path=str(tmp_path / "prof.json"))
    prof.set(CAR_KEY, {"gear_ratios": {"1": 90.0}})

    assert storage_key(CAR_KEY) in prof.data
    assert prof.get(CAR_KEY)["gear_ratios"]["1"] == 90.0


def test_profile_store_recovers_newest_matching_tune_slot(tmp_path):
    prof = ProfileStore(path=str(tmp_path / "prof.json"))
    signature = 123456
    old_key = (*CAR_KEY_BASE, 1001)
    new_key = (*CAR_KEY_BASE, 1002)
    prof.set(old_key, {"tune_signature": signature, "updated_at": "2026-01-01T00:00:00+00:00"})
    prof.set(new_key, {"tune_signature": signature, "updated_at": "2026-02-01T00:00:00+00:00"})

    assert prof.find_tune_key(CAR_KEY_BASE, signature) == new_key


def test_profile_store_migrates_flat_file_without_losing_custom_fields(tmp_path):
    path = tmp_path / "prof.json"
    key = storage_key(CAR_KEY)
    path.write_text(
        json.dumps(
            {
                key: {
                    "gear_ratios": {"1": 90.0},
                    "racing_transmission": True,
                    "rev_limiter": 7200.0,
                }
            }
        ),
        encoding="utf-8",
    )

    prof = ProfileStore(path=path)
    assert prof.get(CAR_KEY)["racing_transmission"] is True

    stored = json.loads(path.read_text(encoding="utf-8"))
    assert stored["version"] == 1
    assert stored["profiles"][key]["rev_limiter"] == 7200.0


def test_ratio_drift_splits_tune_slot(tmp_path, monkeypatch):
    import virtual_tcu.logic.tcu as tcu_mod

    clock = {"now": 1000.0}
    monkeypatch.setattr(tcu_mod.time, "time", lambda: clock["now"])

    cfg = ConfigStore(path=str(tmp_path / "cfg.json"))
    prof = ProfileStore(path=str(tmp_path / "prof.json"))
    tcu = TCULogic(_Out(), prof, cfg, TelemetryLogger())
    tcu._current_car_key = CAR_KEY
    # Baseline tune. A new gearbox changes every gear, so 2nd and 3rd both drift.
    tcu._profile_baseline_ratios[CAR_KEY] = {1: 100.0, 2: 40.0, 3: 25.0}
    tcu._tune_id_by_base[CAR_KEY_BASE] = CAR_KEY[3]

    # New box ~30% shorter: 2nd reads ~52 (1872 rpm @ 36 km/h), 3rd ~33.
    g2 = make_telemetry(gear=2, speed_ms=10.0, current_rpm=1872.0, accel_raw=255, torque_nm=400.0)
    g3 = make_telemetry(gear=3, speed_ms=10.0, current_rpm=1188.0, accel_raw=255, torque_nm=400.0)
    g2.profile_tune_id = CAR_KEY[3]
    g3.profile_tune_id = CAR_KEY[3]

    # One gear drifting is not enough (single-gear tweaks are ignored).
    for _ in range(tcu_mod.RATIO_DRIFT_GEAR_FLAG_SAMPLES + 1):
        tcu._check_tune_ratio_drift(g2)
    assert tcu._tune_id_by_base[CAR_KEY_BASE] == CAR_KEY[3], "single drifted gear must not split"

    # A second drifted gear pushes it over the line → new slot.
    for _ in range(tcu_mod.RATIO_DRIFT_GEAR_FLAG_SAMPLES + 1):
        tcu._check_tune_ratio_drift(g3)

    new_id = tcu._tune_id_by_base[CAR_KEY_BASE]
    assert new_id != CAR_KEY[3]
    assert tcu._current_car_key[3] == new_id
    assert tcu._profile_baseline_ratios.get(tcu._current_car_key) is None


def test_ratio_drift_no_split_when_matching(tmp_path, monkeypatch):
    import virtual_tcu.logic.tcu as tcu_mod

    monkeypatch.setattr(tcu_mod.time, "time", lambda: 1000.0)
    cfg = ConfigStore(path=str(tmp_path / "cfg.json"))
    prof = ProfileStore(path=str(tmp_path / "prof.json"))
    tcu = TCULogic(_Out(), prof, cfg, TelemetryLogger())
    tcu._current_car_key = CAR_KEY
    tcu._profile_baseline_ratios[CAR_KEY] = {1: 100.0, 2: 40.0, 3: 25.0}
    tcu._tune_id_by_base[CAR_KEY_BASE] = CAR_KEY[3]

    # Raw ratios match the saved 2nd/3rd exactly → never splits, however long.
    g2 = make_telemetry(gear=2, speed_ms=10.0, current_rpm=1440.0, accel_raw=255, torque_nm=400.0)
    g3 = make_telemetry(gear=3, speed_ms=10.0, current_rpm=900.0, accel_raw=255, torque_nm=400.0)
    g2.profile_tune_id = CAR_KEY[3]
    g3.profile_tune_id = CAR_KEY[3]
    for _ in range(20):
        tcu._check_tune_ratio_drift(g2)
        tcu._check_tune_ratio_drift(g3)
    assert tcu._tune_id_by_base[CAR_KEY_BASE] == CAR_KEY[3]


def test_learning_status_metadata_round_trips(tmp_path):
    cfg = ConfigStore(path=str(tmp_path / "cfg.json"))
    prof = ProfileStore(path=str(tmp_path / "prof.json"))
    td = make_telemetry(gear=6)
    tcu = TCULogic(_Out(), prof, cfg, TelemetryLogger())
    tcu._current_car_key = CAR_KEY
    tcu._signature_by_key[CAR_KEY] = td.tune_signature
    tcu._max_gear_seen[CAR_KEY] = 6
    tcu._gear_plateau_s[CAR_KEY] = 31.5
    tcu._upshift_cap_by_key[CAR_KEY] = 6
    tcu._cap_confirm[CAR_KEY] = 2
    tcu.save_profiles()

    restored = TCULogic(
        _Out(),
        ProfileStore(path=str(tmp_path / "prof.json")),
        cfg,
        TelemetryLogger(),
    )
    restored._signature_by_key[CAR_KEY] = td.tune_signature
    restored._load_profiles(CAR_KEY, td)
    assert restored._max_gear_seen[CAR_KEY] == 6
    assert restored._gear_plateau_s[CAR_KEY] == 31.5
    assert restored._upshift_cap_by_key[CAR_KEY] == 6
    assert restored._cap_confirm[CAR_KEY] == 2


def test_switching_cars_saves_previous_signature(tmp_path):
    cfg = ConfigStore(path=str(tmp_path / "cfg.json"))
    prof = ProfileStore(path=str(tmp_path / "prof.json"))
    tcu = TCULogic(_Out(), prof, cfg, TelemetryLogger())
    old_td = make_telemetry(gear=3)
    tcu._current_car_key = CAR_KEY
    tcu._signature_by_key[CAR_KEY] = old_td.tune_signature
    tcu._calibrator.load(CAR_KEY, {"ratios": {3: 50.0}, "counts": {3: 10}})

    new_td = make_telemetry(car_ordinal=200, gear=3)
    tcu.process(new_td)

    saved = prof.get(CAR_KEY)
    assert saved is not None
    assert saved["tune_signature"] == old_td.tune_signature
