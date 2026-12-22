"""Extract text-free measurements from the three private CLI result formats."""

import hashlib
import math
import sys
import unicodedata
from collections import Counter, defaultdict

from .manifest import ROOT, load, parse, require

# The tracked evaluation scripts use sibling imports. Reuse their exact timing,
# word segmentation, edit distance and speaker assignment rules.
sys.path.insert(0, str(ROOT / "tests"))
try:
    import it_generalization as it
    from meeting_stability import distribution
    from speaker_quality import diarize, edit_count, words
finally:
    sys.path.pop(0)


def lines(path):
    with path.open(encoding="utf-8") as stream:
        for line in stream:
            yield parse(line)


def unsigned(value):
    require(type(value) is int and 0 <= value < 2**64, "Invalid timing or counter")
    return value


def speaker_id(row):
    value = row.get("speaker")
    if value is None:
        return None
    if isinstance(value, dict):
        value = value.get("id")
    require(isinstance(value, str) and value.strip(), "Invalid speaker label")
    return value


def overlap(a, b):
    return a["start_ms"] < b["end_ms"] and b["start_ms"] < a["end_ms"]


def han_only(text):
    """Flag isolated Han interjections for inspection without rewriting names or speech."""
    found = False
    for c in text:
        if c.isalpha():
            if not unicodedata.name(c, "").startswith(("CJK UNIFIED IDEOGRAPH-", "CJK COMPATIBILITY IDEOGRAPH-")):
                return False
            found = True
    return found


def language_scores(case, stage, rows, counts):
    turns = case["turns"]
    if stage != "mt":
        counts["source_han_only_rows"] = sum(han_only(row["source_text"]) for row in rows)
    if stage != "asr":
        counts["target_han_only_rows"] = sum(han_only(row["target_text"]) for row in rows)
        counts["replacement_chars"] = sum(
            row[field].count("\ufffd") for row in rows for field in ("source_text", "target_text")
        )
    good = [r for r in rows if r["status"] == "final"]
    counts.update(
        rows=len(rows),
        final=len(good),
        empty_source=sum(not r["source_text"].strip() for r in rows),
        uncertain=sum(r["status"] == "uncertain" for r in rows),
        untranslated=sum(r["status"] == "untranslated" for r in rows),
        pending=sum(r["status"] == "pending" for r in rows),
    )
    mapping = {}
    if stage != "mt" and not turns:
        counts["unreferenced_trials"] += 1
    if stage != "mt" and turns:
        # Score the entire clip, including inserted words outside labeled turns.
        duration = max(r["end_ms"] for r in turns + rows) + 1
        expected, actual = words(turns, "text", duration), words(rows, "source_text", duration)
        unit = "wer" if case["source"] == "en" else "cer"
        if unit == "cer":
            expected, actual = "".join(expected), "".join(actual)
        require(expected, "Reference has no scoreable tokens")
        counts.update({unit + "_units": len(expected), unit + "_edits": edit_count(expected, actual)})
        complete = [r for r in good if r["source_text"].strip() and (stage == "asr" or r["target_text"].strip())]
        covered = sum(any(overlap(r, t) for r in complete) for t in turns)
        counts.update(reference_turns=len(turns), covered_turns=covered, missing_reference_turns=len(turns) - covered)
        if stage == "meeting" and "speaker" in turns[0]:
            profiles = (dict(r, speaker=speaker_id(r)) for r in rows)
            speaker = diarize(turns, profiles, case["samples"] / 16)
            mapping = speaker["mapping"]
            if not mapping:
                counts["missing_speaker_labels"] += 1
            if counts["speaker_notices"]:
                counts["speaker_failures"] += 1
            counts.update(
                {k: speaker[k] for k in ("reference_speaker_ms", "missed_ms", "false_alarm_ms", "confusion_ms")}
            )
    if stage != "asr" and case["target"] == case["source"]:
        counts.update(passthrough=len(rows), exact_passthrough=sum(r["source_text"] == r["target_text"] for r in good))
    checks = {}
    for i, rule in enumerate(case["checks"]):
        candidates = good
        if "turn" in rule:
            candidates = [r for r in good if overlap(r, turns[rule["turn"]])]
        pair = [rule["source"], rule["target"]]
        fields = it.checks({"checks": [pair], "suite": True}, candidates)
        metrics = ("source_text",) if stage == "asr" else ("target_text", "aligned")
        if stage == "meeting":
            metrics += ("source_text",)
        if "speaker" in rule and stage != "asr":

            def matches(row, expected=rule["speaker"]):
                speaker = speaker_id(row)
                return (mapping.get(speaker) if stage == "meeting" else speaker) == expected

            same = [r for r in candidates if matches(r)]
            fields["speaker/0"] = it.checks({"checks": [pair], "suite": True}, same)["aligned/0"]
            metrics += ("speaker",)
        for metric in metrics:
            checks[f"{rule['kind']}/{metric}/{i}"] = fields[metric + "/0"]
    return checks


def result(case, stage, rows, counts, samples):
    checks = language_scores(case, stage, rows, counts)
    # Keep raw text confined to the optional blind-review export.
    return {"counts": dict(counts), "samples": dict(samples), "checks": checks}


def asr(case, output):
    require(output["id"] == "clip" and isinstance(output["results"], list), "Unexpected ASR clip")
    counts = Counter(audio_samples=case["samples"], elapsed_ms=unsigned(output["elapsed_ms"]))
    for item in output["results"]:
        require(unsigned(item["start_ms"]) < unsigned(item["end_ms"]), "Invalid ASR interval")
        for field, key in (("text", "replacement_chars"), ("candidate", "candidate_replacement_chars")):
            raw = item.get(key, 0)
            require(type(raw) is int and raw >= 0, "Invalid ASR replacement character count")
            counts[key] += max(raw, (item.get(field) or "").count("\ufffd"))
    rows = [
        {
            "start_ms": r["start_ms"],
            "end_ms": r["end_ms"],
            "source_text": r["text"],
            "target_text": "",
            "status": "final",
        }
        for r in output["results"]
        if r["text"].strip()
    ]
    return result(case, "asr", rows, counts, {"asr_elapsed": [output["elapsed_ms"]]}), rows


def mt(case, outputs, *, native=False, paired_fingerprint=None):
    rows, counts, waits = [], Counter(), []
    for turn, item in zip(case["turns"], outputs, strict=True):
        evidence = item.get("input", {})
        if "source_text" in item:
            require(item["source_text"] == turn["text"], "Unpaired MT source text")
        if "source_sha256" in evidence:
            expected = hashlib.sha256(turn["text"].encode("utf-8")).hexdigest()
            require(evidence["source_sha256"] == expected, "Unpaired MT source digest")
        elif "source_text" not in item:
            # Only archived paired challenges can establish relative identity
            # using the older, implementation-specific Rust fingerprints.
            require(
                not native
                and isinstance(paired_fingerprint, str)
                and paired_fingerprint
                and paired_fingerprint == evidence.get("source_fingerprint"),
                "Unpaired source fingerprints",
            )
        require(
            (turn["start_ms"], turn["end_ms"]) == (unsigned(item["start_ms"]), unsigned(item["end_ms"]))
            and item.get("target", "ko") == case["target"],
            "Unpaired MT output",
        )
        text = item["target_text" if case["target"] == "en" else "korean"] or ""
        counts["translation_errors"] += int(bool(item["error"]))
        status = "untranslated" if item["error"] or not text.strip() else "uncertain" if item["review"] else "final"
        rows.append(
            {
                "start_ms": turn["start_ms"],
                "end_ms": turn["end_ms"],
                "speaker": turn.get("speaker"),
                "source_text": turn["text"],
                "target_text": text,
                "status": status,
            }
        )
        wait = item["translation_ms"]
        # Offline CT2 controls report fractional ms or null for a whole batch.
        if native:
            unsigned(wait)
        elif wait is not None:
            require(type(wait) in (int, float) and math.isfinite(wait) and wait >= 0, "Invalid translation time")
        waits.append(wait)
    return result(case, "mt", rows, counts, {"translation": waits}), rows


def observe(events, target, counts, first, quiet, backlog):
    """Measure UI exposure of text that is revised, cleared or withdrawn."""
    visible = {}
    wall = 0
    for event in events:
        kind = event["event"]
        if "wall_ms" in event:
            now = unsigned(event["wall_ms"])
            require(now >= wall, "Out-of-order replay events")
            wall = now
        if kind == "asr_decode":
            counts["asr_decode_us"] += unsigned(event["decode_us"])
            tail = event["trailing_quiet_ms"]
            if tail is not None and unsigned(tail):
                quiet[event["source"], unsigned(event["source_end_ms"])] = tail
        if kind == "health":
            backlog.append((event["wall_ms"], unsigned(event["pending_translations"])))
        if (kind == "error" and event.get("component") == "speaker") or (
            kind == "health" and event.get("speaker_notice")
        ):
            counts["speaker_notices"] = 1
        if kind == "translation_result" and event["ok"] is not True:
            counts["translation_errors"] += 1
        if kind in ("caption", "caption_removed"):
            key = event["id"]
            removed = kind == "caption_removed"
            if removed:
                require(type(event["withdrawn"]) is bool, "Invalid caption withdrawal")
                counts["withdrawn"] += int(event["withdrawn"])
            else:
                require(type(event["final_input"]) is bool, "Invalid caption finality")
                it.normalize_caption(event, target)
            for field in ("source", "target"):
                index = key, field
                previous, since = visible.get(index, ("", 0))
                now = event["wall_ms"]
                text = "" if removed else event[field + "_text"].strip()
                if previous and previous != text and (not removed or event["withdrawn"]):
                    counts[field + "_updates"] += 1
                    if not text.startswith(previous):
                        counts[field + "_revisions"] += 1
                        counts[field + "_revised_ms"] += now - since
                if removed:
                    visible.pop(index, None)
                    if event["withdrawn"]:
                        first.pop(index, None)
                elif event["visibility"] == "ui_tick" and text != previous:
                    visible[index] = text, now
                    if text:
                        first.setdefault(index, now)
        yield event


def meeting(case, directory, models, arm):
    summary = load(directory / "summary.json")
    events = lines(directory / "events.jsonl")
    meta = next(events)
    target = case["target"]
    require(
        meta["event"] == "metadata"
        and meta["measurement"] == "production_path_paced"
        and type(meta["speed"]) in (int, float)
        and meta["speed"] == 1
        and meta["stop_at_eof"] is True
        and unsigned(meta["clip_start_ms"]) == 0
        and meta["target"] == summary.get("target", "ko") == target
        and meta["recognition"] == summary["recognition"] == case["recognition"]
        and meta.get("policy", "baseline") == summary.get("policy", "baseline") == arm["policy"]
        and meta.get("translator", "hy") == summary.get("translator", "hy") == models[arm["mt"]]["translator"]
        and meta.get("microphone_track") is None
        and summary.get("microphone_samples") is None
        and summary.get("microphone_audio") is None
        and meta["evaluation_qwen_model"] == str(models[arm["asr"]]["path"])
        and meta["evaluation_hy_model"] == str(models[arm["mt"]]["path"]),
        "Replay profile differs from requested trial",
    )
    audio = summary["audio"]
    counts = Counter(
        audio_samples=case["samples"],
        dropped=unsigned(summary["caption_dropped"]),
        audio_overwrites=unsigned(audio["overwritten_unconsumed_samples"]),
        unavailable_reads=unsigned(audio["unavailable_reads"]),
        unavailable_samples=unsigned(audio["unavailable_requested_samples"]),
        pending_translations=unsigned(summary["pending_translations"]),
        pending_speakers=unsigned(summary["pending_speakers"]),
        speaker_notices=int(bool(summary["speaker_notice"])),
        replay_errors=int(
            summary["completed"] is not True
            or summary["asr_drained"] is not True
            or summary["asr_error"] is not False
            or bool(summary["decode_error"])
            or summary["stop_timed_out"] is not False
        ),
        incomplete_audio=int(
            not (
                case["samples"]
                == unsigned(summary["audio_samples"])
                == unsigned(audio["produced_samples"])
                == unsigned(audio["consumed_samples"])
            )
            or bool(unsigned(summary["padding_samples"]))
        ),
    )
    if case["turns"] and "speaker" in case["turns"][0] and "speaker" not in models:
        counts["missing_speaker_model"] = 1
    first, quiet, samples, backlog = {}, {}, defaultdict(list), []
    stable = it.stable_final(observe(events, target, counts, first, quiet, backlog))
    rows = [it.normalize_caption(row, target) for row in lines(directory / "captions.jsonl")]
    require(
        len({r["id"] for r in rows}) == len(rows) == unsigned(summary["caption_count"]),
        "Invalid retained caption count",
    )
    for row in rows:
        require(
            type(row["final_input"]) is bool
            and type(row["start_ms"]) is int
            and max(0, row["start_ms"]) < unsigned(row["end_ms"]),
            "Invalid retained caption",
        )
        key, start = row["id"], max(0, row["start_ms"])
        for field in ("source", "target"):
            wall = first.get((key, field))
            samples["first_" + field].append(wall - start if wall is not None and wall >= start else None)
        if not row["final_input"] or row["status"] not in ("final", "uncertain", "untranslated"):
            row["status"] = "pending"
        elif row["status"] == "final" and not row["target_text"].strip():
            row["status"] = "untranslated"
        if row["status"] != "final":
            continue
        require(key in stable and stable[key][0] == it.signature(row), "Final caption differs from event journal")
        end, wall = row["end_ms"], stable[key][1]
        tail = quiet.get((row["source"], end))
        voice = end - tail if tail else None
        samples["stable_from_voice"].append(wall - voice if voice is not None and start <= voice <= wall else None)
    # Do not extrapolate drift from short clips or skip a silent endpoint.
    duration = case["samples"] / 16
    if duration >= 600000:
        start, end = [
            distribution([n for t, n in backlog if a <= t < b])["p95_ms"]
            for a, b in ((0, 300000), (duration - 300000, duration))
        ]
        if start is not None and end is not None:
            counts.update(backlog_trials=1, backlog_increases=int(end > start))
        for name in ("first_source", "first_target"):
            early, late = [
                distribution([v for r, v in zip(rows, samples[name], strict=True) if a <= max(0, r["start_ms"]) < b])
                for a, b in ((0, 300000), (duration - 300000, duration))
            ]
            for percentile in ("p50_ms", "p95_ms"):
                a, b = early[percentile], late[percentile]
                samples[name + "_drift_" + percentile[:-3]].append(b - a if a is not None and b is not None else None)
    return result(case, "meeting", rows, counts, samples), rows
