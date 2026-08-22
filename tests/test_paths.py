from virtual_tcu import paths


def test_frozen_data_uses_appdata_and_migrates_legacy_files(tmp_path, monkeypatch):
    install = tmp_path / "install"
    appdata = tmp_path / "appdata" / "VirtualTCU"
    install.mkdir()
    (install / "tcu_config.json").write_text('{"current_mode": "RACE"}', encoding="utf-8")
    (install / "tcu_profiles.json").write_text('{"version": 1}', encoding="utf-8")

    monkeypatch.setattr(paths, "is_frozen", lambda: True)
    monkeypatch.setattr(paths, "install_dir", lambda: install)
    monkeypatch.setattr(paths, "_appdata_dir", lambda: appdata)

    assert paths.user_data_dir() == appdata
    assert (appdata / "tcu_config.json").read_text(encoding="utf-8") == '{"current_mode": "RACE"}'
    assert (appdata / "tcu_profiles.json").read_text(encoding="utf-8") == '{"version": 1}'
