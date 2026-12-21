"""Check paired English-to-Korean --eval-translate and --eval-meeting results offline.

Use identical inputs and models and set both latency budgets before measuring.
Replay identity checks use recorded metadata only.
Exit 0 on success, 1 for regressions, 2 for unusable data. Reports omit text and paths.
"""

import argparse
import json
import os
from pathlib import Path

TRANSLATION_FIELDS = ("start_ms", "end_ms", "input", "korean", "review", "error")
CAPTION_FIELDS = (
    "start_ms", "end_ms", "source_start_ms", "source_end_ms", "english", "korean", "status",
)
REPLAY_TIMINGS = (
    "first_english", "first_korean", "first_matching_korean", "final_korean",
    "final_korean_from_last_voice",
)


class InvalidRun(ValueError):
    """Only fixed, non-sensitive messages may reach the report."""


class GuardParser(argparse.ArgumentParser):
    def error(self, message):
        raise InvalidRun("invalid_arguments")


def rows(path):
    with path.open(encoding="utf-8") as stream:
        return [json.loads(line) for line in stream]


def translation_stats(items):
    times = sorted(row["translation_ms"] for row in items)
    if not times or any(type(t) is not int or t <= 0 for t in times):
        raise InvalidRun("missing_translation_timing")
    for row in items:
        if (row.get("target", "ko") != "ko" or not 0 <= row["start_ms"] < row["end_ms"]
                or not row["input"]["source_fingerprint"].strip()):
            raise InvalidRun("invalid_translation_input")
    # Nearest rank, matching the replay's caption_latency distributions.
    n = len(times)
    return {
        "rows": n,
        "reviews": sum(row["review"] is not None for row in items),
        "errors": sum(row["error"] is not None for row in items),
        "empty": sum(not (row["korean"] or "").strip() for row in items),
        "translation": {"count": n, "p50_ms": times[(n - 1) // 2],
                        "p95_ms": times[(95 * n - 1) // 100]},
    }


def replay_metadata(folder, summary):
    # --stop-at-eof runs have no requested_duration_ms. Check the actual sample
    # count and the terminal event, and compare the recorded settings across runs.
    with (folder / "events.jsonl").open(encoding="utf-8") as events:
        meta = json.loads(events.readline())
        last = None
        for line in events:
            if last and last["event"] == "summary":
                raise InvalidRun("extra_events")
            last = json.loads(line)
    # The app adds recognition and timing fields after writing the final event.
    # Read-wait distributions are computed after the terminal event. Every
    # other counter (including samples, overwrites and unavailable reads)
    # must still agree exactly, even on the second input.
    recorded = dict(summary)
    for track in ("audio", "microphone_audio"):
        if (last and isinstance(last.get(track), dict) and isinstance(recorded.get(track), dict)
                and "asr_read_wait" not in last[track]):
            recorded[track] = recorded[track].copy()
            recorded[track].pop("asr_read_wait", None)
    if not last or any(
        last[k] != v for k, v in recorded.items()
        if k not in ("caption_latency", "recognition", "target")
    ):
        raise InvalidRun("inconsistent_replay_summary")
    # Before selectable output, only the bilingual flag was recorded.
    # Never infer missing fields for a partially written modern replay.
    if "recognition" not in summary and "target" not in summary and not (
        "recognition" in meta or "target" in meta
    ) and type(meta.get("bilingual")) is bool:
        meta["recognition"] = summary["recognition"] = "auto" if meta["bilingual"] else "en"
        meta["target"] = "ko"
    if (meta["event"] != "metadata" or meta["recognition"] != summary["recognition"]
            or meta["recognition"] not in ("en", "auto") or meta["target"] != "ko"
            or meta["speed"] != 1 or meta["measurement"] != "production_path_paced"
            or not meta["source_path"] or not meta["source_probe"]
            or not meta["asr"] or not meta["translation"]):
        raise InvalidRun("unsupported_replay")
    # The same WAV may have been opened via an absolute path containing ../.
    meta["source_path"] = os.path.normpath(meta["source_path"])
    probe = meta["source_probe"]["format"]
    probe["filename"] = os.path.normpath(probe["filename"])
    for key in ("app_version", "unix_ms", "wall_ms", "session"):
        meta.pop(key, None)
    mic = summary.get("microphone_audio")
    count = summary.get("microphone_samples")
    dual = meta.get("microphone_track") is not None
    if (mic is not None) != dual or (count is not None) != dual:
        raise InvalidRun("inconsistent_microphone")
    if dual:
        if (type(count) is not int or count <= 0 or mic["produced_samples"] != count
                or mic["consumed_samples"] != count or mic["overwritten_unconsumed_samples"]
                or mic["unavailable_reads"] or mic.get("unavailable_requested_samples", 0)):
            raise InvalidRun("microphone_audio_loss")
        meta["microphone_samples"] = count
    meta["audio_samples"] = summary["audio_samples"]
    return meta


def load_replay(folder):
    summary = json.loads((folder / "summary.json").read_text(encoding="utf-8"))
    captions = rows(folder / "captions.jsonl")
    n = len(captions)
    audio = summary["audio"]
    samples = summary["audio_samples"]
    problems = ("asr_error", "decode_error", "speaker_notice", "stop_timed_out",
                "padding_samples", "caption_dropped", "pending_translations", "pending_speakers")
    if (summary["event"] != "summary"
            or summary.get("target", "ko") != "ko" or summary["completed"] is not True
            or summary["asr_drained"] is not True or not n or summary["caption_count"] != n
            or any(summary[k] for k in problems)):
        raise InvalidRun("incomplete_replay")
    if (samples <= 0 or summary["audio_ms"] != samples / 16
            or audio["produced_samples"] != samples or audio["consumed_samples"] != samples
            or audio["overwritten_unconsumed_samples"] or audio["unavailable_reads"]
            or audio.get("unavailable_requested_samples", 0)):
        raise InvalidRun("audio_loss")

    latency = summary["caption_latency"]
    coverage = latency["coverage"]
    if (coverage["retained"] != n or coverage["final_input"] != n
            or any(coverage[k] for k in ("never_korean", "pending", "untranslated", "uncertain"))):
        raise InvalidRun("incomplete_coverage")

    incomplete = sum(
        row["final_input"] is not True or row["status"] != "final"
        or not row["english"].strip() or not row["korean"].strip() for row in captions
    )
    stats = {"captions": n, "audio_ms": summary["audio_ms"], "incomplete_captions": incomplete}
    for name in REPLAY_TIMINGS:
        values = {k: latency[name][k] for k in ("count", "p50_ms", "p95_ms")}
        if (any(type(t) is not int for t in values.values())
                or not 0 <= values["p50_ms"] <= values["p95_ms"]
                or not 0 < values["count"] <= n
                or (name != "final_korean_from_last_voice" and values["count"] != n)):
            raise InvalidRun("missing_replay_timing")
        stats[name] = values
    return replay_metadata(folder, summary), captions, stats


def changes(before, after, fields):
    # Preserve order and distinguish JSON booleans from numeric 0 and 1.
    return {
        field: sum(json.dumps(a[field], sort_keys=True) != json.dumps(b[field], sort_keys=True)
                   for a, b in zip(before, after))
        for field in fields
    }


def compare(args):
    limits = {"p50_ms": args.max_p50_increase_ms, "p95_ms": args.max_p95_increase_ms}
    if min(limits.values()) < 0 or args.expected_rows <= 0:
        raise InvalidRun("invalid_limit")
    before, after = rows(args.baseline), rows(args.candidate)
    left, right = translation_stats(before), translation_stats(after)
    meta, old, old_stats = load_replay(args.baseline_replay)
    other, new, new_stats = load_replay(args.candidate_replay)
    if meta != other:
        raise InvalidRun("replay_input_model_or_settings_mismatch")
    left.update(old_stats)
    right.update(new_stats)

    diffs = {"translation": changes(before, after, TRANSLATION_FIELDS),
             "replay": changes(old, new, CAPTION_FIELDS)}
    failures = [f"{group}.{field}" for group, counts in diffs.items()
                for field, count in counts.items() if count]
    if len(before) != args.expected_rows or len(after) != args.expected_rows:
        failures.append("translation.rows")
    if left["errors"] or right["errors"] or left["empty"] or right["empty"]:
        failures.append("translation.incomplete")
    if len(old) != len(new):
        failures.append("replay.captions")
    if left["incomplete_captions"] or right["incomplete_captions"]:
        failures.append("replay.incomplete")
    delta = {}
    for name in ("translation", *REPLAY_TIMINGS):
        delta[name] = {k: right[name][k] - left[name][k] for k in ("count", *limits)}
        if delta[name]["count"]:
            failures.append(f"{name}.count")
        for metric, limit in limits.items():
            if delta[name][metric] > limit:
                failures.append(f"{name}.{metric}")
    return {"passed": not failures, "failures": failures, "max_increase": limits,
            "expected_rows": args.expected_rows, "baseline": left, "candidate": right,
            "changes": diffs, "delta": delta}


def main(argv=None):
    parser = GuardParser(description=__doc__)
    parser.add_argument("baseline", type=Path, help="Baseline translation JSONL")
    parser.add_argument("candidate", type=Path, help="Candidate translation JSONL")
    parser.add_argument("baseline_replay", type=Path, help="Baseline English replay directory")
    parser.add_argument("candidate_replay", type=Path, help="Candidate English replay directory")
    parser.add_argument("--expected-rows", type=int, default=198, help="Translation rows (default 198)")
    for p in (50, 95):
        parser.add_argument(f"--max-p{p}-increase-ms", type=int, required=True, metavar="MS",
                            help=f"Maximum p{p} increase for each translation and replay metric")
    try:
        report = compare(parser.parse_args(argv))
        print(json.dumps(report, allow_nan=False, indent=2))
        return 0 if report["passed"] else 1
    except (OSError, KeyError, ValueError, TypeError, AttributeError, OverflowError) as error:
        reason = str(error) if isinstance(error, InvalidRun) else "invalid_or_missing_data"
        print(json.dumps({"passed": False, "error": reason}))
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
