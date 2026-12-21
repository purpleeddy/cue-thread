import json
from pathlib import Path
import tempfile
import unittest

from meeting_stability import inspect, resource_blocks


def sample(t):
    return dict(elapsed_ms=t * 1000, cpu_percent_1core=138, footprint_kib_sum=t * 1024)


class StabilityTest(unittest.TestCase):
    def test_boundary_and_drain(self):
        blocks = resource_blocks(map(sample, range(5, 316, 5)), 310, 5)
        self.assertEqual([b["samples"] for b in blocks], [60, 2])
        self.assertEqual(blocks[0]["footprint_mib_peak"], 300)
        self.assertEqual(blocks[1]["footprint_mib_median"], 307.5)
        self.assertEqual(blocks[1]["cpu_1core_mean"], 138)

    def test_rss_and_footprint_are_distinct(self):
        rss = dict(elapsed_s=5, cpu=140.5, rss_kib=2048)
        block, = resource_blocks([rss], 5, 5)
        self.assertEqual(block["rss_mib_median"], 2)
        self.assertNotIn("footprint_mib_median", block)
        with self.assertRaises(ValueError):
            resource_blocks([rss, sample(10)], 10, 5)

    def test_missing_reordered_or_truncated_trace_is_not_evidence(self):
        for times in ([], [5], [5, 10, 10, 20, 30], [5, 25, 30], [20, 25, 30]):
            with self.assertRaises(ValueError):
                resource_blocks(map(sample, times), 30, 5)


class DualTrackTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.resources = self.root / "resources.jsonl"
        self.resources.write_text("".join(json.dumps(sample(t)) + "\n" for t in range(5, 601, 5)))
        meta = dict(target="ko", recognition="auto", microphone_track="mic.wav",
                    measurement="production_path_paced", speed=1, stop_at_eof=True)
        (self.root / "events.jsonl").write_text(json.dumps(meta))
        n = 600 * 16000
        audio = dict(produced_samples=n, consumed_samples=n, overwritten_unconsumed_samples=0,
                     unavailable_reads=0, max_lag_ms=200)
        self.latency = dict(coverage=dict(retained=3, final_input=3, pending=0, uncertain=0,
                                          first_korean_before_start=0, first_english_before_start=0,
                                          untranslated=0, never_korean=0),
                            first_english=dict(count=3), first_korean=dict(count=3),
                            final_korean=dict(count=3), final_korean_from_last_voice=dict(count=2))
        self.summary = dict(completed=True, audio_ms=600000, wall_ms=600800, asr_error=False,
                            decode_error=None, caption_dropped=0, stop_timed_out=False,
                            pending_translations=0, pending_speakers=0, speaker_notice="",
                            recognition="auto", asr_drained=True, padding_samples=0,
                            audio=audio, microphone_audio=dict(audio, max_lag_ms=360),
                            audio_samples=n, microphone_samples=n, caption_count=3,
                            caption_latency=self.latency)
        self.captions = [
            dict(id=i, source=source, start_ms=start, final_input=True, status="final", korean="안녕",
                 timing=dict(first_english_wall_ms=start+20, first_korean_wall_ms=start+delay))
            for i, (source, start, delay) in enumerate([
                ("system", 0, 120), ("microphone", 35, 600), ("system", 300000, 180)])]

    def report(self):
        (self.root / "summary.json").write_text(json.dumps(self.summary))
        (self.root / "captions.jsonl").write_text("\n".join(map(json.dumps, self.captions)))
        return inspect(self.root, self.resources, 600, 5)

    def test_legacy_korean_target_tracks_are_independent(self):
        report = self.report()
        self.assertTrue(report["passed"])
        self.assertEqual(report["max_lag_ms"], 360)
        tracks = report["tracks"]
        self.assertEqual(tracks["system"]["last_minus_first"]["first_target"]["p95_ms"], 60)
        self.assertIsNone(tracks["microphone"]["last_minus_first"]["first_target"]["p50_ms"])
        self.captions[1]["source"] = "system"
        self.assertFalse(self.report()["passed"])

    def test_bad_microphone_counters_or_timing_coverage_rejected(self):
        mic = self.summary["microphone_audio"]
        for obj, key in [(mic, "consumed_samples"), (mic, "overwritten_unconsumed_samples"),
                         (mic, "unavailable_reads"), (self.summary, "microphone_samples"),
                         (self.latency["coverage"], "retained"), (self.latency["first_korean"], "count")]:
            obj[key] += 1
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.report()
            obj[key] -= 1

    def test_english_target_checks_residual_hangul(self):
        meta = self.root / "events.jsonl"
        meta.write_text(json.dumps(dict(json.loads(meta.read_text()), target="en")))
        self.summary["target"] = "en"
        for obj in [self.latency, self.latency["coverage"], *(row["timing"] for row in self.captions)]:
            for key in list(obj):
                obj[key.replace("english", "source").replace("korean", "target")] = obj.pop(key)
        for row in self.captions:
            row["target_text"] = "Hello"
        self.assertTrue(self.report()["passed"])
        self.captions[1]["target_text"] = "안녕"
        self.assertFalse(self.report()["passed"])
