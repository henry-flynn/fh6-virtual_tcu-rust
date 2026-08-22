import socket
import struct
import threading
import time

import virtual_tcu.logic.tcu as tcu_module
from virtual_tcu.config.store import ConfigStore
from virtual_tcu.telemetry.logger import TelemetryLogger
from virtual_tcu.telemetry.receiver import TelemetryReceiver


def test_mode_and_relearn_timeout_survive_config_reload(tmp_path):
    path = tmp_path / "config.json"
    config = ConfigStore(path)
    config.set("current_mode", "MANUAL")
    config.set("relearn_blip_timeout_ms", 1500)

    reloaded = ConfigStore(path)
    assert reloaded.get("current_mode") == "MANUAL"
    assert reloaded.get("relearn_blip_timeout_ms") == 1500


def test_reverse_hold_listens_to_the_matching_shift_keys(make_logic, monkeypatch):
    callbacks = {}
    monkeypatch.setattr(
        tcu_module.keyboard,
        "on_press_key",
        lambda key, callback: callbacks.__setitem__((key, "press"), callback),
    )
    monkeypatch.setattr(
        tcu_module.keyboard,
        "on_release_key",
        lambda key, callback: callbacks.__setitem__((key, "release"), callback),
    )
    monkeypatch.setattr(tcu_module.keyboard, "unhook_key", lambda _key: None)

    tcu = make_logic()
    tcu._paddle_keys = ("", "")
    tcu._setup_paddle_listeners()

    callbacks[("e", "press")](None)
    assert tcu._up_held is True
    assert tcu._down_held is False
    callbacks[("e", "release")](None)
    callbacks[("q", "press")](None)
    assert tcu._up_held is False
    assert tcu._down_held is True


def test_receiver_restart_does_not_revive_blocked_worker(tmp_path):
    probe = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    probe.bind(("127.0.0.1", 0))
    port = probe.getsockname()[1]
    probe.close()

    config = ConfigStore(tmp_path / "config.json")
    assert config.set_network("127.0.0.1", 8765, port)[0]
    entered = threading.Event()
    release = threading.Event()
    first = True

    def on_packet(_td, _raw):
        nonlocal first
        if first:
            first = False
            entered.set()
            release.wait(3.0)

    receiver = TelemetryReceiver(TelemetryLogger(), on_packet=on_packet, config=config)
    sender = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    raw = bytearray(324)
    struct.pack_into("<iIfff", raw, 0, 1, 1, 8000.0, 900.0, 3000.0)
    raw[319] = 2

    try:
        assert receiver.start()
        sender.sendto(raw, ("127.0.0.1", port))
        assert entered.wait(1.0)
        assert receiver.restart()
        release.set()
        time.sleep(0.1)
        alive = [
            thread
            for thread in threading.enumerate()
            if thread.name == "UDP_Receiver" and thread.is_alive()
        ]
        assert len(alive) == 1
    finally:
        release.set()
        receiver.stop()
        sender.close()
