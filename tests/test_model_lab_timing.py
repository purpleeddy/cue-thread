"""Synthetic meeting journals exercise diagnostics without loading a model."""

import io
import json
import tempfile
import unittest
from contextlib import nullcontext, redirect_stderr
from pathlib import Path
from unittest.mock import patch

from tests.test_model_lab import caption, meeting_metadata, meeting_summary, write_lines
from tools.model_lab import manifest, quick, report, score
from tools.model_lab.__main__ import replay_alerts


def decode(key, finalizing=True):
    return {
        "event": "asr_decode",
        "source": "system",
        "source_id": key,
        "finalizing": finalizing,
        "decode_us": 10000,
        "source_end_ms": 900,
        "trailing_quiet_ms": 100,
    }


def replay(events, rows, target="en"):
    arm = {"asr": "a", "mt": "b", "policy": "baseline"}
    models = {"a": {"adapter": "whisper", "path": "asr"}, "b": {"translator": "hy", "path": "mt"}}
    source = "ko" if target == "en" else "en"
    case = {"target": target, "source": source, "recognition": "auto", "samples": 16000, "turns": [], "checks": []}
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        meta = meeting_metadata(folder, target, "auto", "asr", "mt")
        write_lines(folder / "events.jsonl", [meta, *events])
        write_lines(folder / "captions.jsonl", rows)
        (folder / "summary.json").write_text(json.dumps(meeting_summary(meta, case["samples"], len(rows))))
        return score.meeting(case, folder, models, arm)[0]


class MeetingTimingTest(unittest.TestCase):
    def test_wrong_script_flash_is_visible_even_if_the_final_was_corrected(self):
        for target in ("en", "ko"):
            draft = caption(target, "我啊. .", "나야.", 250)
            final = caption(target, "It's me.", "나야.", 1000, True)
            measured = replay(
                [
                    draft,
                    dict(draft, wall_ms=350),
                    caption(target, "API v2.1", "え。", 550),
                    caption(target, "네, API입니다.", "2.0", 750),
                    final,
                ],
                [final],
                target,
            )
            self.assertEqual(
                replay_alerts((measured, {"counts": {}})),
                {"baseline": {"source_other_script_displays": 1, "target_other_script_displays": 1}},
            )
            self.assertNotIn("我", json.dumps(measured, ensure_ascii=False))

    def test_corrected_repeating_draft_counts_once_and_skips_verbatim_target(self):
        loop = "비공개 반복 문구. " * 23
        draft = caption("ko", loop, loop, 300)
        final = caption("ko", "corrected", "수정", 1632, True)
        measured = replay([draft, dict(draft, wall_ms=800), final], [final], target="ko")
        counts = measured["counts"]
        self.assertEqual(counts["source_draft_repetition_ms"], 1332)
        self.assertEqual(counts["source_repetition_rows"], 0)
        self.assertEqual(replay_alerts((measured, {"counts": {}})), {"baseline": {"source_draft_repetitions": 1}})
        self.assertNotIn("source_draft_repetitions", report.FAILURES)
        self.assertNotIn("비공개", json.dumps(measured, ensure_ascii=False))

    def test_withdrawn_repeating_translation_tracks_only_changed_target_text(self):
        loop = "Private repeated phrase. " * 10
        measured = replay(
            [
                caption("en", "원문", loop, 300),
                caption("en", "원문 수정", loop, 400),
                caption("en", "원문 수정", loop + "more", 500),
                {"event": "caption_removed", "id": "1", "wall_ms": 800, "withdrawn": True},
            ],
            [],
        )
        self.assertEqual(measured["counts"]["target_draft_repetition_ms"], 500)
        self.assertEqual(replay_alerts((measured, {"counts": {}})), {"baseline": {"target_draft_repetitions": 2}})
        self.assertNotIn("target_draft_repetitions", report.FAILURES)
        self.assertNotIn("Private", json.dumps(measured))

    def test_drain_and_final_repetitions_do_not_count_as_visible_drafts(self):
        loop = "Private repeated phrase. " * 10
        hidden = dict(caption("en", loop, "", 300), visibility="drain")
        final = caption("en", "원문", loop, 800, True)
        measured = replay([hidden, final], [final])
        self.assertEqual(replay_alerts((measured, {"counts": {}})), {"baseline": {"target_repetition_rows": 1}})
        self.assertFalse(any("_draft_repetition" in key for key in measured["counts"]))

    def test_distinct_finalizing_sources_including_silent_or_withdrawn_results(self):
        final = {"event": "asr", "source": "system", "is_final": True, "english": "private phrase"}
        measured = replay(
            [
                decode("confirmed"),
                dict(decode("silent"), filtered_tail=True),
                decode("silent"),
                decode("blank"),
                decode("withdrawn"),
                decode("buffering", False),
                dict(final, source_id="blank", english=" "),
                dict(final, source_id="withdrawn", is_final=False),
                {"event": "asr_withdraw", "source": "system", "source_id": "withdrawn"},
                dict(final, source_id="confirmed"),
            ],
            [],
            target="ko",
        )
        counts = measured["counts"]
        self.assertEqual(counts["asr_finalizing"], 4)
        self.assertNotIn("missing_reference_turns", counts)
        alerts = {"asr_unconfirmed": 3, "asr_filtered_tails": 1, "asr_withdrawn": 1}
        self.assertEqual(replay_alerts((measured, {"counts": {}})), {"baseline": alerts})
        self.assertFalse(set(alerts).intersection(report.FAILURES))
        self.assertNotIn("private", json.dumps(measured))

    def test_joined_source_and_first_request_use_distinct_clocks(self):
        asr = {"event": "asr", "source": "system", "source_id": "a", "source_text": "private phrase", "is_final": False}
        dispatch = {
            "event": "translation_dispatch",
            "id": "1",
            "revision": 0,
            "first_candidate_age_ms": 145,
            "candidate_age_ms": 60,
            "eligible_wait_ms": 20,
        }
        result = {"event": "translation_result", "id": "1", "revision": 0, "ok": True}
        final = dict(caption("en", "private phrase", "output", 1300, True), source_ids=["b", "a"])
        measured = replay(
            [
                dict(asr, wall_ms=120, source_id="other"),
                dict(asr, wall_ms=160, source_text="  "),
                dict(asr, wall_ms=200),
                dict(asr, wall_ms=250, source_id="b"),
                caption("en", "private phrase", "", 300),
                dict(dispatch, wall_ms=600),
                dict(result, wall_ms=620, id="other"),
                dict(result, wall_ms=640, revision=1),
                dict(result, wall_ms=720),
                dict(dispatch, wall_ms=730),
                dict(result, wall_ms=750),
                decode("a"),
                dict(asr, wall_ms=950, is_final=True),
                final,
                {"event": "caption_removed", "id": "1", "wall_ms": 1400, "withdrawn": False},
            ],
            [final],
        )
        self.assertEqual(measured["counts"]["asr_unconfirmed"], 0)
        self.assertEqual(
            measured["samples"],
            {
                "first_asr": [100],
                "first_source": [200],
                "first_candidate": [355],
                "first_dispatch": [500],
                "eligible_wait": [20],
                "dispatch_to_result": [120],
                "first_target": [1200],
                "first_translated": [None],
                "first_sustained_translation": [None],
                "stable_from_voice": [500],
            },
        )
        self.assertNotIn("private", json.dumps(measured))

    def test_first_translation_excludes_passthrough_and_unchanged_target(self):
        for target, copy, source, translation in (
            ("en", "Gracias.", "음성 인식", "Speech recognition"),
            ("ko", "네.", "Speech recognition", "음성 인식"),
        ):
            first = caption(target, copy, copy, 300)
            final = caption(target, source, translation, 1200, True)
            events = [
                first,
                caption(target, source, copy, 500),
                caption(target, source, "123", 600),
                caption(target, "AI 인식", "AI 인식", 700),
                dict(final, wall_ms=800, visibility="drain"),
                final,
            ]
            measured = replay(events, [final], target)
            self.assertEqual(measured["samples"]["first_target"], [200])
            self.assertEqual(measured["samples"]["first_translated"], [1100])
            self.assertEqual(measured["samples"]["first_sustained_translation"], [1100])
            self.assertNotIn("translation_interruptions", measured["counts"])

    def test_short_translation_clear_waits_for_the_next_continuous_run(self):
        draft = caption("en", "회의", "Meeting", 300)
        refresh = caption("en", "회의 중", "In a meeting", 800)
        final = caption("en", "회의 중입니다.", "We are in a meeting.", 2400, True)
        for duration, first in ((999, 2300), (1000, 200)):
            for source, text in (("회의", "  "), ("Meeting", "Meeting"), ("회의", "123")):
                gap = caption("en", source, text, 300 + duration)
                measured = replay([draft, refresh, gap, dict(gap, wall_ms=1500), final], [final])
                self.assertEqual(measured["samples"]["first_translated"], [200])
                self.assertEqual(measured["samples"]["first_sustained_translation"], [first])
                self.assertEqual(measured["counts"]["translation_interruptions"], 1)
                self.assertEqual(measured["counts"]["interrupted_translation_ms"], duration)
                self.assertNotIn("Meeting", json.dumps(measured))

    def test_continuous_refresh_to_retained_final_and_normal_eviction(self):
        draft = caption("ko", "Hello", "안녕", 300)
        final = caption("ko", "Hello there", "안녕하세요", 700, True)
        removed = {"event": "caption_removed", "id": "1", "wall_ms": 800, "withdrawn": False}
        for events in ([draft, final], [draft, final, removed]):
            measured = replay(events, [final], target="ko")
            self.assertEqual(measured["samples"]["first_sustained_translation"], [200])
            self.assertNotIn("translation_interruptions", measured["counts"])

    def test_retry_keeps_a_translation_only_with_explicit_hold_and_unchanged_start(self):
        draft = caption("en", "회의", "Meeting", 300)
        blank = caption("en", "회의 중", "", 600)
        final = caption("en", "회의 중입니다.", "In a meeting.", 1600, True)
        held = dict(blank, clear_translation=False)
        for event in (blank, dict(blank, clear_translation=True), dict(held, start_ms=150), held):
            measured = replay([draft, event, dict(event, wall_ms=900), final], [final])
            self.assertEqual(measured["samples"]["first_translated"], [200])
            self.assertEqual(measured["counts"]["target_revisions"], 1)
            if event is held:
                self.assertEqual(measured["samples"]["first_sustained_translation"], [200])
                self.assertNotIn("translation_interruptions", measured["counts"])
            else:
                self.assertEqual(measured["samples"]["first_sustained_translation"], [1500])
                self.assertEqual(measured["counts"]["translation_interruptions"], 1)
                self.assertEqual(measured["counts"]["interrupted_translation_ms"], 300)
        same = dict(final, target_text="Meeting", visibility="drain")
        measured = replay([draft, held, same], [same])
        self.assertEqual(measured["samples"]["first_sustained_translation"], [200])

    def test_retry_cannot_convert_a_held_copy_into_a_new_translation(self):
        copy = caption("en", "Meeting", "Meeting", 300)
        blank = dict(caption("en", "회의", "", 600), clear_translation=False)
        final = caption("en", "회의", "Meeting", 1700, True)
        measured = replay([copy, blank, final], [final])
        self.assertEqual(measured["samples"]["first_translated"], [1600])
        self.assertEqual(measured["samples"]["first_sustained_translation"], [None])
        self.assertNotIn("translation_interruptions", measured["counts"])

    def test_withdrawal_forgets_a_held_translation_before_id_reuse(self):
        draft = caption("en", "회의", "Meeting", 300)
        retry = dict(caption("en", "회의 중", "", 500), clear_translation=False)
        removal = {"event": "caption_removed", "id": "1", "wall_ms": 750, "withdrawn": True}
        reused = dict(retry, wall_ms=900)
        final = caption("en", "회의", "Meeting", 2200, True)
        measured = replay([draft, retry, removal, reused, final], [final])
        self.assertEqual(measured["samples"]["first_sustained_translation"], [2100])
        self.assertEqual(measured["counts"]["translation_interruptions"], 1)
        self.assertEqual(measured["counts"]["interrupted_translation_ms"], 450)

    def test_drain_cannot_display_or_extend_a_draft_but_can_confirm_its_text(self):
        draft = caption("en", "회의", "Meeting", 300)
        final = dict(caption("en", "회의 시작", "Starting the meeting", 2400, True), visibility="drain")
        same = dict(final, target_text="Meeting")
        for events, expected in (([final], None), ([draft, final], None), ([draft, same], 200)):
            measured = replay(events, [events[-1]])
            self.assertEqual(measured["samples"]["first_sustained_translation"], [expected])
            self.assertNotIn("translation_interruptions", measured["counts"])

    def test_passed_through_target_does_not_start_a_run_on_a_source_only_edit(self):
        copy = caption("en", "Meeting", "Meeting", 300)
        final = caption("en", "회의", "Meeting", 1600, True)
        measured = replay([copy, final], [final])
        self.assertEqual(measured["samples"]["first_sustained_translation"], [None])
        self.assertNotIn("translation_interruptions", measured["counts"])

    def test_withdrawal_discards_the_early_translation_clock(self):
        early = caption("en", "안녕", "Hello", 300)
        final = caption("en", "회의", "Meeting", 1100, True)
        removal = {"event": "caption_removed", "id": "1", "wall_ms": 500, "withdrawn": True}
        measured = replay([early, removal, final], [final])
        self.assertEqual(measured["samples"]["first_translated"], [1000])
        self.assertEqual(measured["samples"]["first_sustained_translation"], [1000])
        self.assertEqual(measured["counts"]["translation_interruptions"], 1)
        self.assertEqual(measured["counts"]["interrupted_translation_ms"], 200)
        self.assertNotIn("translation_interruptions", report.FAILURES)

    def test_between_tick_withdrawal_resets_time_without_inventing_a_visible_gap(self):
        early = caption("en", "안녕", "Hello", 300)
        withdrawal = {"event": "asr_withdraw", "source": "system", "source_id": "1", "wall_ms": 450}
        final = caption("en", "회의", "Meeting", 1600, True)
        measured = replay([early, withdrawal, final], [final])
        self.assertEqual(measured["samples"]["first_sustained_translation"], [1500])
        self.assertNotIn("translation_interruptions", measured["counts"])
        removal = {"event": "caption_removed", "id": "1", "wall_ms": 600, "withdrawn": True}
        measured = replay([early, withdrawal, removal], [])
        self.assertEqual(measured["counts"]["interrupted_translation_ms"], 300)
        self.assertNotIn("first_sustained_translation", measured["samples"])

    def test_asr_source_ids_must_match_journal_with_legacy_single_id_fallback(self):
        asr = {"event": "asr", "source": "system", "source_id": "1", "english": "private source", "wall_ms": 140}
        final = caption("ko", "private source", "비공개", 990, True)
        explicit = dict(final, source_ids=["1"])
        for event, row in ((final, explicit), (explicit, final), (final, final)):
            measured = replay([asr, event], [row], target="ko")
            self.assertEqual(measured["samples"]["first_asr"], [40])
            self.assertNotIn("private", json.dumps(measured))
        for ids in (["private-other"], ["1", "private-other"], "1", [], None):
            with self.subTest(ids=ids), self.assertRaises(manifest.Invalid) as failure:
                replay([asr, explicit], [dict(final, source_ids=ids)], target="ko")
            self.assertNotIn("private", str(failure.exception))

    def test_inconsistent_dispatch_clocks_do_not_create_latency_samples(self):
        final = caption("en", "private", "output", 1300, True)
        dispatch = {"event": "translation_dispatch", "id": "1", "wall_ms": 600, "revision": 0}
        for wait, age, first in ((21, 20, 30), (10, 31, 30), (10, 9, None), (11, None, 10), (0, 0, -1)):
            with self.subTest(wait=wait, age=age, first=first), self.assertRaises(manifest.Invalid):
                event = dict(dispatch, eligible_wait_ms=wait, candidate_age_ms=age, first_candidate_age_ms=first)
                replay([event, final], [final])
        event = dict(dispatch, eligible_wait_ms=40, candidate_age_ms=40, first_candidate_age_ms=40)
        measured = replay([event, final], [final])
        self.assertEqual(measured["samples"]["first_candidate"], [460])

    def test_same_id_recovery_between_ticks_resets_exposure_but_counts_visible_revisions(self):
        asr = {"event": "asr", "source": "system", "source_id": "1", "source_text": "old", "is_final": False}
        for source, target, revisions in (("old", "stale", 0), ("new", "updated", 1)):
            final = caption("en", source, target, 1300, True)
            measured = replay(
                [
                    dict(asr, wall_ms=780),
                    caption("en", "old", "stale", 810),
                    {"event": "asr_withdraw", "source": "system", "source_id": "1", "wall_ms": 825},
                    dict(asr, source_text=source, is_final=True, wall_ms=830),
                    final,
                ],
                [final],
            )
            self.assertEqual(measured["samples"]["first_asr"], [730])
            for field in ("source", "target"):
                self.assertEqual(measured["samples"]["first_" + field], [1200])
                self.assertEqual(measured["counts"].get(field + "_revisions", 0), revisions)
                self.assertEqual(measured["counts"].get(field + "_revised_ms", 0), 490 * revisions)

    def test_asr_withdrawal_before_first_ui_tick_can_recover_with_no_translation_request(self):
        asr = {"event": "asr", "source": "system", "source_id": "1", "source_text": "private", "is_final": False}
        final = caption("en", "Restored", "Restored", 980, True)
        measured = replay(
            [
                dict(asr, wall_ms=300),
                {"event": "translation_dispatch", "id": "1", "wall_ms": 310, "revision": 0},
                {"event": "asr_withdraw", "source": "system", "source_id": "1", "wall_ms": 315},
                {"event": "translation_result", "id": "1", "wall_ms": 400, "revision": 0, "ok": True},
                decode("1"),
                dict(asr, wall_ms=950, is_final=True, source_text="Restored"),
                final,
            ],
            [final],
        )
        self.assertEqual(measured["counts"]["asr_unconfirmed"], 0)
        self.assertEqual(measured["counts"]["asr_withdrawn"], 1)
        self.assertEqual(measured["samples"]["first_asr"], [850])
        self.assertEqual(measured["samples"]["first_target"], [880])
        for metric in ("first_candidate", "first_dispatch", "eligible_wait", "dispatch_to_result"):
            self.assertEqual(measured["samples"][metric], [None])

    def test_withdrawal_resets_first_dispatch_and_unmatched_results_stay_missing(self):
        dispatch = {"event": "translation_dispatch", "id": "1", "revision": 2}
        final = caption("en", "private", "output", 1300, True)
        measured = replay(
            [
                dict(dispatch, wall_ms=300),
                caption("en", "withdrawn", "stale", 360),
                {"event": "caption_removed", "id": "1", "wall_ms": 410, "withdrawn": True},
                dict(dispatch, wall_ms=600, first_candidate_age_ms=550, candidate_age_ms=120, eligible_wait_ms=0),
                dict(dispatch, wall_ms=700),
                {"event": "translation_result", "id": "1", "wall_ms": 710, "revision": 2, "ok": True},
                final,
            ],
            [final],
        )
        timings = measured["samples"]
        self.assertEqual(timings["first_target"], [1200])
        self.assertEqual(timings["first_dispatch"], [500])
        self.assertEqual(timings["eligible_wait"], [0])
        for metric in ("first_asr", "first_candidate", "dispatch_to_result"):
            self.assertEqual(timings[metric], [None])

    def test_quick_row_times_preserve_missing_captions_without_exposing_text(self):
        first = caption("en", "회의", "Private meeting", 600, True)
        last = dict(caption("en", "안내", "안내", 1400, True), id="private-row", source_ids=["private-voice"])
        measured = replay([first, last], [first, last])
        for enabled in (False, True):
            runner = nullcontext((lambda *_: (measured, [first, last]), {"executable": "a" * 64}, {}))
            with patch.object(quick, "runner", return_value=runner), redirect_stderr(io.StringIO()) as progress:
                result = quick.screen(None, "meeting", {"baseline": {}}, {}, [{}], [1], row_times=enabled)
            event = json.loads(progress.getvalue())
            if enabled:
                self.assertEqual(event["first_sustained_translation_ms"], [500, None])
            else:
                self.assertNotIn("first_sustained_translation_ms", event)
            self.assertNotIn("first_sustained_translation_ms", json.dumps(result))
            for value in ("Private meeting", "회의", "안내", "private-row", "private-voice"):
                self.assertNotIn(value, json.dumps(event, ensure_ascii=False))

    def test_quick_screen_keeps_legacy_missing_values_and_counter_only_alerts(self):
        final = dict(caption("en", "private", "output", 1300, True), id="private-row", source_ids=["private-voice"])
        legacy = {"event": "translation_dispatch", "id": "private-row", "wall_ms": 400, "candidate_age_ms": 50}
        measured = replay([legacy, decode("private-voice"), final], [final])
        runner = nullcontext((lambda *_: (measured, []), {"executable": "a" * 64}, {}))
        with patch.object(quick, "runner", return_value=runner), redirect_stderr(io.StringIO()) as progress:
            result = quick.screen(None, "meeting", {"baseline": {}}, {}, [{}], [1])
        self.assertEqual(json.loads(progress.getvalue())["alerts"], {"asr_unconfirmed": 1})
        self.assertNotIn("private", progress.getvalue() + json.dumps(result))
        timings = result["results"]["baseline"]["latency_ms"]
        self.assertEqual(timings["first_dispatch"]["p50_ms"], 300)
        for metric in ("first_asr", "first_candidate", "eligible_wait", "dispatch_to_result"):
            self.assertEqual(timings[metric], {"count": 0, "missing": 1, "p50_ms": None, "p95_ms": None})
        plan = {"arms": [{}, {}], "stage": "meeting", "candidate": "test", "axes": ["asr"]}
        case = {
            "source": "ko",
            "target": "en",
            "recognition": "auto",
            "condition": "meeting",
            "turns": [],
            "checks": [],
        }
        card = report.compare(plan, [case], [(measured, measured)])
        self.assertEqual(card["baseline"]["latency_ms"], timings)
        self.assertEqual(card["paired"]["p95_deltas_ms"]["first_candidate"]["missing"], 1)
        self.assertEqual(card["paired"]["p95_deltas_ms"]["first_sustained_translation"]["missing"], 1)
        self.assertNotIn("first_sustained_translation", report.TIMINGS)
        self.assertNotIn("private", json.dumps(card))
