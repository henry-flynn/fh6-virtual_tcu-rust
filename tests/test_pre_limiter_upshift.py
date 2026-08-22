"""Predictive pre-limiter upshift protection."""

from tests.conftest import make_telemetry
from virtual_tcu.config.constants import Cfg


def _prepare_learned_race_car(tcu, td, *, redline: float, rpm_rate: float) -> None:
    tcu._rev_limiter.load(td.car_key, redline)
    tcu._rpm_rate_gear = 2
    tcu._rpm_rate_last = redline * 0.90
    tcu._rpm_rate_ema = rpm_rate
    tcu._power_curve.optimal_upshift_rpm = lambda *_args, **_kwargs: 0.99
    tcu._power_curve.crossover_upshift_ok = lambda *_args, **_kwargs: False
    tcu._turbo_lag_block_upshift = lambda _td: False


def test_fast_low_gear_gets_earlier_pre_limiter_ceiling(make_logic):
    tcu = make_logic("RACE")
    td = make_telemetry(gear=2, engine_max_rpm=9230.0)
    _prepare_learned_race_car(tcu, td, redline=9230.0, rpm_rate=2900.0)

    ceiling = tcu._pre_limiter_ceiling_pct(td)

    assert 0.970 < ceiling < 0.978


def test_slow_high_gear_stays_close_to_redline(make_logic):
    tcu = make_logic("RACE")
    td = make_telemetry(gear=8, engine_max_rpm=9230.0)
    _prepare_learned_race_car(tcu, td, redline=9230.0, rpm_rate=600.0)

    ceiling = tcu._pre_limiter_ceiling_pct(td)

    assert 0.982 < ceiling <= Cfg.PRE_LIMITER_MAX_PCT


def test_pre_limiter_overrides_false_crossover(make_logic, out, clock):
    tcu = make_logic("RACE")
    td = make_telemetry(
        gear=2,
        engine_max_rpm=9230.0,
        current_rpm=9000.0,
        speed_ms=90.0 / 3.6,
        accel_raw=255,
        brake_raw=0,
    )
    _prepare_learned_race_car(tcu, td, redline=9230.0, rpm_rate=2900.0)
    out.now = clock.now

    assert tcu._track_upshift_in_band(td, clock.now, offset=0.03)
    assert out.shifts[-1][0] == "UP"
    assert tcu._tcu_state_sub == "pre-limiter"


def test_real_crossover_still_shifts_before_pre_limiter(make_logic, out, clock):
    tcu = make_logic("RACE")
    td = make_telemetry(
        gear=2,
        engine_max_rpm=9230.0,
        current_rpm=8800.0,
        speed_ms=90.0 / 3.6,
        accel_raw=255,
        brake_raw=0,
    )
    _prepare_learned_race_car(tcu, td, redline=9230.0, rpm_rate=2900.0)
    tcu._power_curve.optimal_upshift_rpm = lambda *_args, **_kwargs: 0.94
    tcu._power_curve.crossover_upshift_ok = lambda *_args, **_kwargs: True
    out.now = clock.now

    assert tcu._track_upshift_in_band(td, clock.now, offset=0.03)
    assert out.shifts[-1][0] == "UP"
    assert tcu._tcu_state_sub == "crossover"


def test_learned_redline_caps_immature_model_target(make_logic, out, clock):
    tcu = make_logic("RACE")
    td = make_telemetry(
        gear=2,
        engine_max_rpm=9230.0,
        current_rpm=9000.0,
        speed_ms=90.0 / 3.6,
        accel_raw=255,
        brake_raw=0,
    )
    _prepare_learned_race_car(tcu, td, redline=9230.0, rpm_rate=2900.0)
    tcu._power_curve.crossover_upshift_ok = lambda *_args, **_kwargs: None
    tcu._power_curve.is_crossover_mature = lambda *_args, **_kwargs: False
    out.now = clock.now

    assert tcu._track_upshift_in_band(td, clock.now, offset=0.03)
    assert out.shifts[-1][0] == "UP"
    assert tcu._tcu_state_sub == "pre-limiter"


def test_no_learned_redline_keeps_legacy_ceiling(make_logic):
    tcu = make_logic("RACE")
    td = make_telemetry(gear=2, engine_max_rpm=10_000.0)
    tcu._rpm_rate_ema = 5000.0

    assert tcu._pre_limiter_ceiling_pct(td) == Cfg.UPSHIFT_LIMITER_CEIL


def test_rpm_rate_resets_on_gear_change(make_logic):
    tcu = make_logic("RACE")
    td = make_telemetry(gear=2, current_rpm=7000.0, accel_raw=255)
    tcu._update_rpm_rise_rate(td, 0.016)
    td.current_rpm = 7100.0
    tcu._update_rpm_rise_rate(td, 0.016)
    assert tcu._rpm_rate_ema > 0.0

    td.gear = 3
    td.current_rpm = 5600.0
    tcu._update_rpm_rise_rate(td, 0.016)

    assert tcu._rpm_rate_gear == 3
    assert tcu._rpm_rate_ema == 0.0


def test_unknown_next_gear_cannot_short_shift_below_race_floor(make_logic, out, clock):
    tcu = make_logic("RACE", seed_ratios=False)
    tcu._power_curve.optimal_upshift_rpm = lambda *_args, **_kwargs: 0.82
    tcu._power_curve.crossover_upshift_ok = lambda *_args, **_kwargs: None
    tcu._power_curve.is_crossover_mature = lambda *_args, **_kwargs: True
    tcu._turbo_lag_block_upshift = lambda _td: False
    td = make_telemetry(
        gear=3,
        engine_max_rpm=8000.0,
        current_rpm=6800.0,
        speed_ms=100.0 / 3.6,
        accel_raw=255,
        brake_raw=0,
    )

    assert not tcu._track_upshift_in_band(td, clock.now, offset=0.03)
    assert not out.shifts

    td.current_rpm = 7520.0
    assert tcu._track_upshift_in_band(td, clock.now, offset=0.03)
    assert out.shifts[-1][0] == "UP"
