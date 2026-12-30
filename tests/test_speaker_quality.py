import hashlib
from itertools import product
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import wave

from speaker_quality import diarize, errors, evaluate, fixed_caption_min_errors_ms, word_error


def segment(start, end, speaker):
    return dict(start_ms=start, end_ms=end, speaker=speaker)


class SpeakerQuality(unittest.TestCase):
    def test_overlap_duplicates_silence_and_unknown(self):
        reference = [segment(0, 10, "a"), segment(5, 15, "b"), segment(6, 8, "a")]
        output = [segment(0, 12, {"id": 2}), segment(12, 16, "1"),
                  segment(16, 17, None), segment(17, 30, "1")]
        score = diarize(reference, output, 20)
        self.assertEqual(score["mapping"], {"2": "a", "1": "b"})
        self.assertEqual(score["overlap_ms"], 5)
        self.assertEqual(score["reference_speaker_ms"], 20)
        self.assertEqual(score["missed_ms"], 5)
        self.assertEqual(score["confusion_ms"], 2)
        self.assertEqual(score["false_alarm_ms"], 4)
        self.assertEqual(score["der_percent"], 55)
        # A saves 10 ms, B saves 3 less 1 ms of silence, the rest stay blank.
        self.assertEqual(fixed_caption_min_errors_ms(reference, output, 20), 8)

    def test_fixed_captions_match_exhaustive_relabeling(self):
        reference = [segment(-10, 6, "A"), segment(3, 5, "A"), segment(4, 10, "B"),
                     segment(12, 13, "A"), segment(18, 30, "B")]
        # The first caption straddles a turn. A gap misses B at 9–10, and the
        # second caption contains too much silence to justify naming A again.
        captions = [segment(-1, 9, None), segment(10, 17, "X"), segment(17, 32, "X")]
        best = min(errors(diarize(reference, [dict(row, speaker=label)
                                              for row, label in zip(captions, labels)], 20))
                   for labels in product(("A", "B", None), repeat=len(captions)))
        self.assertEqual(best, 8)
        self.assertEqual(fixed_caption_min_errors_ms(reference, captions, 20), best)
        self.assertEqual(fixed_caption_min_errors_ms(reference, [], 20), 15)

    def test_fixed_captions_allow_touching_intervals_and_repeated_speakers(self):
        reference = [segment(0, 4, "A"), segment(4, 7, "B"), segment(7, 10, "A")]
        captions = [segment(7, 12, None), segment(-2, 4, None), segment(4, 7, None),
                    segment(-4, 0, "X"), segment(10, 15, "X")]
        self.assertEqual(fixed_caption_min_errors_ms(reference, captions, 10), 0)
        self.assertEqual(fixed_caption_min_errors_ms(reference, [segment(0, 10, None)], 10), 3)

    def test_word_assignment_is_independent_of_speaker_names(self):
        ref = [dict(segment(i, i + 1, speaker), text=word)
               for i, (word, speaker) in enumerate(zip(("one", "two", "three"), "aba"))]
        rows = [dict(row, english=row["text"], speaker={"id": label})
                for label, row in zip("xyx", ref)]
        self.assertEqual(word_error(ref, rows, 3)["cp_edits"], 0)
        rows[2]["speaker"] = None
        score = word_error(ref, rows, 3)
        self.assertEqual((score["edits"], score["cp_edits"], score["unlabeled_words"]), (0, 2, 1))
        rows[2]["speaker"] = {"id": "y"}
        self.assertEqual(word_error(ref, rows, 3)["cp_edits"], 2)

    def test_global_assignment_beats_greedy(self):
        reference = [segment(0, 11, "a"), segment(11, 16, "b")]
        output = [segment(0, 6, "x"), segment(6, 11, "y"), segment(11, 16, "x")]
        score = diarize(reference, output, 16)
        self.assertEqual(score["mapping"], {"x": "b", "y": "a"})
        self.assertEqual(score["correct_speaker_ms"], 10)

    def test_surplus_labels_and_absent_predictions(self):
        reference = [segment(0, 10, "a")]
        self.assertEqual(diarize(reference, [], 10)["der_percent"], 100)
        score = diarize(reference, [segment(0, 20, s) for s in "xyz"], 20)
        self.assertEqual(score["der_percent"], 500)
        self.assertEqual(len(score["mapping"]), 1)


class ReplayGate(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = root = Path(directory.name)
        raw = json.dumps(dict(segment(0, 10, "A"), text="It's 1,000.")).encode()
        digest = hashlib.sha256(raw).hexdigest()
        for ext in ["ref", "asr.jsonl"]:
            (root / f"test.{ext}").write_bytes(raw)
        pcm = bytes(640)
        with wave.open(str(root / "test.wav"), "wb") as wav:
            wav.setparams((1, 2, 16000, 320, "NONE", ""))
            wav.writeframes(pcm)
        clip = dict(id="test", split="development", duration_ms=20,
                    ref_sha256=digest, asr_sha256=digest, pcm_sha256=hashlib.sha256(pcm).hexdigest())
        (root / "manifest.json").write_text(json.dumps([clip]))
        self.meta = dict(event="metadata", clip_start_ms=0, source_media_ms=0, channels=1,
                         sample_format="s16le", sample_rate=16000, source_path=str(root / "test.wav"))
        self.summary = dict(completed=True, audio_ms=20, caption_count=1, caption_dropped=0,
                            pending_speakers=0, asr_error=False, asr_drained=True,
                            decode_error=None, stop_timed_out=False, pending_translations=0,
                            speaker_notice="", audio_samples=320, padding_samples=0,
                            audio=dict(overwritten_unconsumed_samples=0, unavailable_reads=0,
                                       unavailable_requested_samples=0, produced_samples=320,
                                       consumed_samples=320))
        self.caption = dict(segment(0, 5, "X"), final_input=True, status="warning",
                            source="system", source_start_ms=0, source_end_ms=10,
                            english="it’s 1000")
        self.before, self.after = root / "before", root / "after"
        for run in (self.before, self.after):
            (run / "test").mkdir(parents=True)
            for filename, data in (("events.jsonl", self.meta), ("summary.json", self.summary),
                                   ("captions.jsonl", self.caption)):
                (run / "test" / filename).write_text(json.dumps(data))

    def test_paired_gate(self):
        score = evaluate(self.root, self.before)["clips"]["test"]
        self.assertEqual((score["der_percent"], score["edits"]), (0, 0))
        (self.after / "test/captions.jsonl").write_text(json.dumps(
            dict(self.caption, speaker=None, english="wrong")))
        self.assertEqual(evaluate(self.root, self.before, self.after)["regressions"], [])
        self.assertEqual(evaluate(self.root, self.after, self.before)["regressions"],
                         ["test DER", "test WER", "test cpWER"])

    def test_false_alarm_regresses_even_when_der_improves(self):
        for run, end in ((self.before, 5), (self.after, 12)):
            (run / "test/captions.jsonl").write_text(json.dumps(dict(self.caption, source_end_ms=end)))
        self.assertEqual(evaluate(self.root, self.after, self.before)["regressions"],
                         ["test false_alarm_ms"])

    def test_fixed_caption_diagnostic_only_uses_final_system_intervals(self):
        for extra, expected in ((dict(final_input=False), 0), (dict(source="microphone"), 0),
                                (dict(speaker=None), None), (dict(speaker="X"), None)):
            with self.subTest(extra=extra):
                rows = [self.caption, dict(self.caption, english="", **extra)]
                (self.after / "test/summary.json").write_text(json.dumps(dict(self.summary, caption_count=2)))
                (self.after / "test/captions.jsonl").write_text("\n".join(map(json.dumps, rows)))
                report = evaluate(self.root, self.after, self.before)
                self.assertEqual(report["clips"]["test"]["fixed_caption_min_errors_ms"], expected)
                self.assertEqual(report["der_percent"], 0)
                self.assertEqual(report["regressions"], [])

    def test_wrong_name_cannot_replace_a_miss_even_if_der_improves(self):
        def write_run(run, boundary, second_speaker):
            rows = [dict(self.caption, source_end_ms=boundary, english="it's"),
                    dict(self.caption, source_start_ms=boundary, speaker=second_speaker, english="1000")]
            (run / "test/summary.json").write_text(json.dumps(dict(self.summary, caption_count=2)))
            (run / "test/captions.jsonl").write_text("\n".join(map(json.dumps, rows)))

        # The reference is one speaker throughout. An unlabeled word and a
        # wrongly labeled word form equivalent separate streams for cpWER.
        write_run(self.before, 6, None)
        for boundary in (6, 7):
            with self.subTest(boundary=boundary):
                write_run(self.after, boundary, "Y")
                result = evaluate(self.root, self.after, self.before)
                self.assertEqual(result["regressions"], ["test confusion_ms"])
                self.assertEqual(result["clips"]["test"]["confusion_ms"], 10 - boundary)

    def test_incomplete_replays(self):
        for field in ("speaker_notice", "pending_translations", "stop_timed_out", "audio_samples",
                      "padding_samples", "produced_samples", "consumed_samples", "unavailable_reads",
                      "overwritten_unconsumed_samples", "unavailable_requested_samples"):
            summary = dict(self.summary, audio=self.summary["audio"].copy())
            target = summary if field in summary else summary["audio"]
            target[field] = 1
            (self.after / "test/summary.json").write_text(json.dumps(summary))
            with self.subTest(field=field), self.assertRaises(ValueError):
                evaluate(self.root, self.after)

    def test_empty_or_nonfinal(self):
        path = self.after / "test/captions.jsonl"
        for changes in (dict(final_input=False), dict(source="microphone"), dict(english=" ")):
            path.write_text(json.dumps(dict(self.caption, **changes)))
            with self.assertRaisesRegex(ValueError, "no final"):
                evaluate(self.root, self.after)
        path.write_text("")
        with self.assertRaisesRegex(ValueError, "incomplete"):
            evaluate(self.root, self.after)

    def test_wrong_audio_and_reference(self):
        (self.root / "test.ref").write_text("")
        with self.assertRaisesRegex(ValueError, "hash mismatch"):
            evaluate(self.root, self.after)
        with (self.root / "test.wav").open("r+b") as stream:
            stream.seek(-1, 2)
            stream.write(b"x")
        with self.assertRaisesRegex(ValueError, "wrong PCM"):
            evaluate(self.root, self.after)
