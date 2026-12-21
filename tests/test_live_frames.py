import json
import unittest

from live_frames import MODES, arrivals, compare, distribution, simulate


def event(seconds, role="assistant", text="hello", kind="delta"):
    return f"{seconds} " + json.dumps(dict(event=kind, role=role, text=text))


def run(lines, mode, duration=18000, pcm=20):
    return simulate(arrivals(lines), duration, pcm, *MODES[mode])


class LiveFramesTest(unittest.TestCase):
    def test_immediate_wake_after_an_idle_period(self):
        lines = ['0 {"event":"ready","connect_ms":7000}', event("2.001")]
        self.assertEqual(run(lines, "poll_40ms")["first"], 19)
        for mode in ("wake_40ms", "wake_20ms"):
            self.assertEqual(run(lines, mode)["first"], 0)

    def test_source_just_before_translation_can_occupy_a_frame(self):
        lines = [event("0.101", "user"), event("0.102")]
        self.assertEqual(run(lines, "poll_40ms")["first"], 18)
        self.assertEqual(run(lines, "wake_40ms")["first"], 39)
        self.assertEqual(run(lines, "wake_20ms")["first"], 19)
        self.assertEqual(run(lines, "wake_16ms")["first"], 15)

    def test_deadline_survives_subsequent_events_and_batches_ties(self):
        lines = [event("0.100", "user"), event("0.101", text="..."),
                 event("0.139999999", text="8"), event("0.14", kind="done")]
        result = run(lines, "wake_40ms")
        self.assertEqual(result["frames"], 2)
        self.assertEqual(result["first"], 0.000001)
        self.assertEqual(result["active"], [39, 0.000001, 0])
        self.assertEqual(result["drain"], [])

    def test_idle_ticks_after_eof_and_late_drain(self):
        lines = [event("0.1"), event("0.221"), event("0.260"), event("3600.001")]
        result = run(lines, "poll_40ms", duration=100)
        self.assertEqual(result["active"], [0])
        self.assertEqual(result["drain"], [39, 0, 19])
        self.assertEqual(result["frames"], 3)
        self.assertEqual(run(lines, "wake_20ms", duration=100)["drain"], [0, 0, 0])

    def test_frozen_media_clock_does_not_hide_late_arrival(self):
        lines = ['0.121 {"event":"done","role":"assistant","text":"끝","media_ms":100}']
        result = run(lines, "poll_40ms", duration=100, pcm=32)
        self.assertEqual(result["drain"], [19])
        self.assertEqual(result["first"], 19)

    def test_no_translation_is_not_zero_delay(self):
        report = compare([arrivals([event("0.20", "user")]), arrivals([event("0.20")])])
        self.assertTrue(report["simulated"])
        for mode in MODES:
            stats = report["schedules"][mode]
            self.assertEqual(stats["first_target_ms"]["missing"], 1)
            self.assertEqual(stats["first_target_ms"]["count"], 1)
            self.assertIsNone(stats["drain_target_ms"]["p95"])
        self.assertEqual(distribution(list(range(1, 21)))["p95"], 19)

    def test_invalid_timestamps_and_failed_traces_are_rejected(self):
        cases = [[event(t)] for t in ("NaN", "Infinity", "-0.01", "a")]
        cases += [[event("0.21"), event("0.209")], [event(1, kind="error")],
                  [event(1, role="other")], ['0 {"event":"ready"}'], []]
        for lines in cases:
            with self.subTest(lines=lines), self.assertRaises(ValueError):
                arrivals(lines)
        for duration, pcm in [(0, 20), (100, -1)]:
            with self.assertRaises(ValueError):
                run([event(1)], "wake_20ms", duration, pcm)
