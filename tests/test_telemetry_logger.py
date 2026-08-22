from virtual_tcu.telemetry import logger as logger_module
from virtual_tcu.telemetry.logger import TelemetryLogger
from virtual_tcu.telemetry.replay_reader import iter_replay_records


def test_overlapping_events_do_not_duplicate_post_event_packets(tmp_path, monkeypatch):
    monkeypatch.setattr(logger_module.paths, "log_dir", lambda: tmp_path)
    logger = TelemetryLogger()
    assert logger.start("events", "bin.gz")

    packets = [bytes((i,)) for i in range(100)]
    for packet in packets[:60]:
        logger.write_packet(packet)
    logger.mark_event()

    for packet in packets[60:90]:
        logger.write_packet(packet)
    logger.mark_event()

    for packet in packets[90:]:
        logger.write_packet(packet)
    logger.mark_event()

    path = logger.stop()
    assert path is not None
    records = list(iter_replay_records(path))

    assert [raw for _, raw in records] == packets
