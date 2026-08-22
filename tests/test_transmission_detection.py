import time

from conftest import CAR_KEY, make_telemetry


def _enable_clutch_detection(tcu):
    tcu._config.set("feat_clutch_assist", True)
    tcu._config.set("vjoy_use_clutch", True)


def test_fast_clutchless_upshift_detects_sequential(make_logic, out):
    tcu = make_logic()
    _enable_clutch_detection(tcu)

    tcu._shift_to(2, 3)
    assert out.no_clutch_shifts == [(2, 3)]

    tcu._detect_transmission_frame(make_telemetry(gear=3))

    assert tcu._racing_transmission[CAR_KEY] is True
    assert tcu.snapshot(make_telemetry(gear=3))["transmission_type"] == "sequential"


def test_slow_clutchless_upshift_detects_clutch_gearbox(make_logic, out):
    tcu = make_logic()
    _enable_clutch_detection(tcu)

    tcu._shift_to(2, 3)
    for _ in range(5):
        tcu._detect_transmission_frame(make_telemetry(gear=2))
    tcu._detect_transmission_frame(make_telemetry(gear=3))

    assert tcu._racing_transmission[CAR_KEY] is False
    assert tcu.snapshot(make_telemetry(gear=3))["transmission_type"] == "clutch"


def test_unacknowledged_probe_retries_with_clutch(make_logic, out):
    tcu = make_logic()
    _enable_clutch_detection(tcu)

    tcu._shift_to(2, 3)
    tcu._detect_deadline = time.monotonic() - 1.0
    tcu._detect_transmission_frame(make_telemetry(gear=2))

    assert tcu._racing_transmission[CAR_KEY] is False
    assert tcu._detect_active is None
    assert [shift[0] for shift in out.shifts] == ["UP"]
    assert tcu.snapshot(make_telemetry(gear=2))["transmission_type"] == "clutch"


def test_f7_relearn_preserves_transmission_type_and_resets_detector(make_logic):
    tcu = make_logic()
    tcu._racing_transmission[CAR_KEY] = True
    tcu._rev_limiter.load(CAR_KEY, 7200.0)
    tcu._rev_limiter._rpm_window[CAR_KEY] = object()
    tcu._rev_limiter._torque_window[CAR_KEY] = object()
    tcu._rev_limiter._peak_torque[CAR_KEY] = 500.0
    tcu._rev_limiter._peak_hold[CAR_KEY] = (7200.0, 20)
    tcu._profiles.set(
        CAR_KEY,
        {
            "racing_transmission": True,
            "rev_limiter": 7200.0,
            "gear_ratios": {"1": 120.0},
        },
    )
    tcu._run_relearn_blip = lambda *_args: None

    assert tcu.reset_crossover_learning()

    assert tcu._racing_transmission[CAR_KEY] is True
    assert CAR_KEY not in tcu._rev_limiter._redline
    assert CAR_KEY not in tcu._rev_limiter._rpm_window
    assert CAR_KEY not in tcu._rev_limiter._torque_window
    assert CAR_KEY not in tcu._rev_limiter._peak_torque
    assert CAR_KEY not in tcu._rev_limiter._peak_hold
    assert tcu._profiles.get(CAR_KEY)["racing_transmission"] is True


def test_f7_relearn_has_three_second_minimum(make_logic):
    tcu = make_logic()
    tcu._config.set("relearn_blip_timeout_ms", 1500)

    assert tcu._relearn_blip_timeout_s() == 3.0
