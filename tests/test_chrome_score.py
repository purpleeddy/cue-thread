"""Guard the recorded-audio comparisons against missing words and late labels."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).parent / "chrome"))
from score import caption_history, erased_chars, opening_times, score, score_clips


class ChromeScores(unittest.TestCase):
    def test_only_letters_lost_between_drafts_count_as_erased(self):
        self.assertEqual(erased_chars("next", "nextweek"), 0)
        self.assertEqual(erased_chars("nextweek", "next"), 4)
        self.assertEqual(erased_chars("주말회의", "주말정기회의"), 0)
        self.assertEqual(erased_chars("내일회의", "오늘회의"), 2)
        self.assertEqual(erased_chars("xxxz", "zxxx"), 1)

    def test_stale_update_cannot_revive_a_removed_draft(self):
        line = dict(type="caption", id="1", final=False, target_text="First")
        events = [
            dict(line, revision=1),
            dict(type="remove", id="1", revision=3),
            dict(line, revision=2, final=True),
            dict(line, id="2", revision=1, target_text="We'll meet."),
            dict(line, id="2", revision=2, target_text=""),
            dict(line, id="2", revision=3, target_text="WE'LL MEET at 2.", final=True),
        ]
        live, erased, remaining = caption_history(events)
        self.assertEqual(list(live), ["2"])
        self.assertEqual((erased, remaining), (5, 11))

    def test_moved_row_does_not_keep_a_previous_translation(self):
        line = dict(type="caption", id="1", start_ms=0, final=False, source_text="기다려요", target_text="Wait.")
        events = [
            dict(line, ms=800),
            dict(line, ms=1100, start_ms=100, target_text=""),
            dict(line, ms=1800, start_ms=100, final=True),
        ]
        live, erased, remaining = caption_history(events)
        self.assertEqual((erased, remaining), (4, 4))
        self.assertEqual(opening_times(live["1"], "en", 0), (800, 800, 1800))

    def test_empty_recordings_count_as_recognition_errors(self):
        refs = [
            dict(id="a", sha="one", lang="en", ref="Please wait."),
            dict(id="b", sha="two", lang="ko", ref="잠깐만요."),
        ]
        rows = [
            dict(id="a", sha="one", result="", ms=80),
            dict(id="b", sha="two", result="잠깐만", ms=110),
        ]
        result = score_clips(refs, rows)
        self.assertEqual(result["en"]["percent"], 100)
        self.assertEqual(result["en"]["empty"], 1)
        self.assertEqual(result["ko"]["percent"], 25)
        for invalid in [rows[:1], rows[::-1], [rows[0], dict(rows[1], sha="changed")]]:
            with self.assertRaises(ValueError):
                score_clips(refs, invalid)
        with self.assertRaises(ValueError):
            score_clips([refs[0], dict(refs[1], id="a")], [rows[0], dict(rows[1], id="a")])

    def test_withdrawn_or_revised_opening_is_only_stable_after_it_returns(self):
        line = dict(source_text="다음 주에", target_text="Next week")
        last = dict(line, ms=2260, target_text="Next week, we'll meet.")
        for middle in [dict(line, ms=1600, target_text="This week"),
                       dict(line, ms=1600, target_text="", clear_translation=True)]:
            history = [dict(line, ms=1100), middle, last]
            self.assertEqual(opening_times(history, "en", 100), (1000, 1000, 2160))
        history = [dict(line, ms=1100), dict(line, ms=1600, target_text=""), last]
        self.assertEqual(opening_times(history, "en", 100), (1000, 1000, 1000))

    def test_topic_only_is_counted_separately(self):
        history = [dict(source_text="The deadline…", target_text="마감일은…", ms=100)]
        self.assertEqual(opening_times(history, "ko", 100), (0, None, 0))
        history.append(dict(history[0], final=True, ms=450, source_text="The deadline..."))
        self.assertEqual(opening_times(history, "ko", 100), (0, 350, 0))

    def test_topic_and_late_speaker_are_not_a_second_translation(self):
        refs = [dict(start=100, end=2100, ref="Wait five minutes.")]
        base = dict(type="caption", id="1", start_ms=0, end_ms=2300, final=True,
                    source_text=refs[0]["ref"], target_text="5분 기다리세요.")
        rows = [
            dict(base, ms=1050, final=False, source_text="Wait…", target_text="기다리세요…"),
            dict(base, ms=1540, final=False),
            dict(base, ms=2420),
            dict(base, ms=3020, speaker_profile={"id": "2"}),
        ]
        result = score(refs, rows, "en")
        self.assertEqual(result["translated"], 1)
        self.assertEqual(result["first_ms"]["median"], 950)
        self.assertEqual(result["beyond_topic_ms"]["median"], 1440)
        self.assertEqual(result["stable_lead_ms"]["median"], 1440)
        self.assertEqual(result["final_from_end_ms"]["median"], 320)
        self.assertEqual(result["changes"]["median"], 1)

    def test_reviewed_and_removed_drafts_do_not_count_as_translated(self):
        refs = [dict(start=0, end=1100, ref="안녕하세요.")]
        row = dict(type="caption", id="1", ms=800, start_ms=0, end_ms=1100, final=False,
                   source_text="안녕하세요.", target_text="Hello.")
        for last in [dict(row, final=True, target_text=""), dict(type="remove", id="1")]:
            result = score(refs, [row, last], "ko")
            self.assertEqual(result["translated"], 0)
            self.assertIsNone(result["first_ms"])


if __name__ == "__main__":
    unittest.main()
