"""Extract text-free measurements from the three private CLI result formats."""

import hashlib
import math
import re
import sys
import unicodedata
from collections import Counter, defaultdict

from .manifest import EVALUATORS, ROOT, expectation, load, parse, require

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


def align(turns, rows, stage, counts):
    """Never use a caption straddling two labeled turns as evidence for both."""
    if stage == "mt":
        # MT has already verified each input, including its order and exact text.
        return [[row] for row in rows]
    aligned = [[] for _ in turns]
    for row in rows:
        matches = [i for i, turn in enumerate(turns) if overlap(row, turn)]
        if len(matches) == 1:
            aligned[matches[0]].append(row)
        elif matches:
            counts["ambiguous_caption_rows"] += 1
        else:
            counts["unmatched_caption_rows"] += 1
    return aligned


def recognition_errors(language, turns, rows, counts):
    duration = max(r["end_ms"] for r in turns + rows) + 1
    expected, actual = words(turns, "text", duration), words(rows, "source_text", duration)
    unit = {"en": "wer", "ko": "cer", "mixed": "code_switch_cer"}[language]
    if unit != "wer":
        expected, actual = "".join(expected), "".join(actual)
    require(expected, "Reference has no scoreable tokens")
    counts.update({unit + "_units": len(expected), unit + "_edits": edit_count(expected, actual)})


def has_script(text, language):
    if language == "mixed":
        return has_script(text, "en") and has_script(text, "ko")
    script = "HANGUL" if language == "ko" else "LATIN"
    return any(c.isalpha() and unicodedata.name(c, "").startswith(script) for c in text)


def completed(row, *, asr_only=False):
    return bool(row["status"] == "final" and row["source_text"].strip() and (asr_only or row["target_text"].strip()))


def term_evidence(rule, rows, fields):
    """Count each turn-bound term once, reusing the checks on completed captions."""
    if fields["aligned/0"]:
        return "term_final_aligned"
    if fields["source_text/0"]:
        return "term_final_unaligned"
    if any(re.search(rule["source"], r["source_text"], re.IGNORECASE) for r in rows):
        return "term_source_incomplete"
    return "term_source_missing"


def distinguishes_translation(rule, source):
    return re.search(rule["source"], source, re.IGNORECASE) and not re.search(rule["target"], source, re.IGNORECASE)


def target_evidence(case, aligned, counts, checks):
    """Test an annotated translation on the same row as its source phrase.

    Shared names and digits are useful term checks but cannot demonstrate a
    translation. A missing linguistic check is unassessed, never a language guess.
    """
    target = case["target"]
    rules = defaultdict(list)
    for rule in case["checks"]:
        if "turn" in rule and rule["kind"] != "number":
            index = rule["turn"]
            if distinguishes_translation(rule, case["turns"][index]["text"]):
                rules[index].append(rule)
    for i, turn in enumerate(case["turns"]):
        rows = [r for r in aligned[i] if completed(r)]
        if expectation(turn, case["source"], target) == "passthrough":
            counts["passthrough_turns"] += 1
            exact = sum(r["source_text"] == r["target_text"] for r in rows)
            counts.update(passthrough=len(rows), exact_passthrough=exact)
            checks[f"passthrough/exact/{i}"] = bool(rows) and exact == len(rows)
            # Copying a partial transcript can still drop one side of a mixed turn.
            scripts = ("en", "ko") if turn["language"] == "mixed" else (target,)
            if rows and any(
                has_script(turn["text"], lang) and not any(has_script(r["target_text"], lang) for r in rows)
                for lang in scripts
            ):
                counts["unassessed_target_rows"] += len(rows)
            continue
        counts["translation_turns"] += 1
        for row in rows:
            local = [rule for rule in rules[i] if distinguishes_translation(rule, row["source_text"])]
            if not local:
                counts["unassessed_target_rows"] += 1
                continue
            matches = (re.search(rule["target"], row["target_text"], re.IGNORECASE) for rule in local)
            if row["source_text"] != row["target_text"] and any(
                match and has_script(match[0], target) for match in matches
            ):
                counts["verified_target_rows"] += 1
            else:
                counts["target_check_failures"] += 1


def language_scores(case, stage, rows, counts):
    turns = case["turns"]
    complete = [r for r in rows if completed(r, asr_only=stage == "asr")]
    if stage != "mt":
        counts["source_han_only_rows"] = sum(han_only(row["source_text"]) for row in rows)
        counts["source_repetition_rows"] = sum(it.runaway_repetition(r, "source_text") for r in complete)
    if stage != "asr":
        counts["target_han_only_rows"] = sum(han_only(row["target_text"]) for row in rows)
        counts["target_repetition_rows"] = sum(it.runaway_repetition(r, "target_text") for r in complete)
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
    mapping, checks = {}, {}
    labeled = bool(turns and "language" in turns[0])
    aligned = align(turns, rows, stage, counts) if labeled else None
    if labeled:
        counts["language_labeled_turns"] = len(turns)
        languages = ("en", "ko")
        for language in languages:
            counts[language + "_reference_turns"] = sum(
                t["language"] == language and has_script(t["text"], language) for t in turns
            )
        counts["code_switch_turns"] = sum(t["language"] == "mixed" and has_script(t["text"], "mixed") for t in turns)
        counts["bilingual_trials"] = int(all(counts[lang + "_reference_turns"] for lang in languages))
    if stage != "mt" and not turns:
        counts["unreferenced_trials"] += 1
    if stage != "mt" and turns:
        if case["source"] == "mixed":
            for turn, matching in zip(turns, aligned, strict=True):
                recognition_errors(turn["language"], [turn], matching, counts)
        else:
            # Score the entire clip, including inserted words outside labeled turns.
            recognition_errors(case["source"], turns, rows, counts)
        if labeled:
            covered = sum(any(completed(r, asr_only=stage == "asr") for r in matching) for matching in aligned)
        else:
            covered = sum(any(overlap(r, t) for r in complete) for t in turns)
        counts.update(reference_turns=len(turns), covered_turns=covered, missing_reference_turns=len(turns) - covered)
        if stage == "meeting" and "speaker" in turns[0]:
            profiles = (dict(r, speaker=speaker_id(r)) for r in rows)
            speaker = diarize(turns, profiles, case["samples"] / 16)
            mapping = speaker["mapping"]
            if not mapping:
                counts["missing_speaker_labels"] += 1
            counts.update(
                {k: speaker[k] for k in ("reference_speaker_ms", "missed_ms", "false_alarm_ms", "confusion_ms")}
            )
    if stage != "asr" and labeled:
        target_evidence(case, aligned, counts, checks)
    elif stage != "asr" and case["target"] == case["source"]:
        counts.update(passthrough=len(rows), exact_passthrough=sum(r["source_text"] == r["target_text"] for r in good))
    for i, rule in enumerate(case["checks"]):
        candidates = good
        if "turn" in rule:
            index = rule["turn"]
            if labeled:
                candidates = [r for r in aligned[index] if completed(r, asr_only=stage == "asr")]
            else:
                candidates = [r for r in good if overlap(r, turns[index])]
        pair = [rule["source"], rule["target"]]
        fields = it.checks({"checks": [pair], "suite": True}, candidates)
        if stage != "asr" and labeled and "turn" in rule and rule["kind"] == "term":
            counts[term_evidence(rule, aligned[rule["turn"]], fields)] += 1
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


def asr_replacements(items):
    counts = Counter()
    for item in items:
        for field, key in (("text", "replacement_chars"), ("candidate", "candidate_replacement_chars")):
            raw = item.get(key, 0)
            require(type(raw) is int and raw >= 0, "Invalid ASR replacement character count")
            counts[key] += max(raw, (item.get(field) or "").count("\ufffd"))
    return counts


def asr(case, output):
    require(output["id"] == "clip" and isinstance(output["results"], list), "Unexpected ASR clip")
    counts = Counter(audio_samples=case["samples"], elapsed_ms=unsigned(output["elapsed_ms"]))
    for item in output["results"]:
        require(unsigned(item["start_ms"]) < unsigned(item["end_ms"]), "Invalid ASR interval")
    counts.update(asr_replacements(output["results"]))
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


def verify_translator(model, record):
    adapter = model["translator"]
    if adapter == "hyi1" or "translator" in record:
        require(record.get("translator") == adapter, "Wrong MT evaluation adapter")
    if adapter == "hyi1":
        require([record.get("translation_sha256")] == list(model["files"].values()), "Wrong i1 checkpoint")
        return unsigned(record.get("translation_verify_ms"))
    return None


def mt(case, outputs, *, native=False, paired_fingerprint=None, model=None):
    rows, counts, waits = [], Counter(), []
    samples = {"translation": waits}
    for turn, item in zip(case["turns"], outputs, strict=True):
        if model and (elapsed := verify_translator(model, item)) is not None:
            # Each row carries the same process-level verification.
            require(samples.setdefault("translation_verify", [elapsed]) == [elapsed], "Inconsistent MT verification")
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
    return result(case, "mt", rows, counts, samples), rows


def caption_state(row):
    """Fields shared by a UI event and the corresponding retained caption."""
    start, end = row["start_ms"], row["end_ms"]
    require(
        row["source"] == "system"
        and type(start) is int
        and type(end) is int
        and row.get("source_start_ms", max(0, start)) == max(0, start)
        and row.get("source_end_ms", max(0, end)) == max(0, end),
        "Wrong caption track or time base",
    )
    ids = row.get("source_ids", [row["id"]])
    require(
        isinstance(ids, list) and ids and all(type(i) in (str, int) for i in ids),
        "Invalid caption source IDs",
    )
    return start, it.signature(row), row["final_input"], row["status"], speaker_id(row), tuple(ids)


def translated_pair(source, text, target):
    return text != source.strip() and has_script(text, target) and has_script(source, "ko" if target == "en" else "en")


class ReplayTiming:
    """Keep only timestamps and identifiers until the retained captions are known."""

    def __init__(self):
        self.asr = {}
        self.display = {}
        self.requests = {}

    def withdraw(self, key):
        self.requests.pop(key, None)
        for field in ("source", "target", "translated", "sustained_translation"):
            self.display.pop((key, field), None)

    def dispatch(self, event):
        key, revision = event["id"], event.get("revision")
        wait, age = event.get("eligible_wait_ms"), event.get("candidate_age_ms")
        first_age = event.get("first_candidate_age_ms")
        # The wording can change while waiting. Its age cannot date the first candidate.
        ages = [unsigned(t) for t in (wait, age, first_age) if t is not None]
        require(ages == sorted(ages), "Inconsistent translation dispatch timing")
        if key in self.requests:
            # The worker can reuse a revision. A missing result must not be
            # supplied by a retry for the same caption and revision.
            if self.requests[key].get("revision") == revision:
                self.requests[key].pop("revision", None)
            return
        wall = event.get("wall_ms")
        self.requests[key] = {
            "revision": unsigned(revision) if revision is not None else None,
            "dispatch": wall,
            "candidate": wall - first_age if wall is not None and first_age is not None else None,
            "eligible_wait": wait,
        }

    def result(self, event):
        request = self.requests.get(event.get("id"))
        revision = event.get("revision")
        if request and revision is not None and request.get("revision") == unsigned(revision):
            request.pop("revision")
            if request["dispatch"] is not None and "wall_ms" in event:
                request["dispatch_to_result"] = event["wall_ms"] - request["dispatch"]

    def sample(self, row, start, samples):
        key = row["id"]
        request = self.requests.get(key, {})
        ids = row.get("source_ids", [key])
        walls = {
            "first_asr": min((self.asr[i] for i in ids if self.asr.get(i) is not None), default=None),
            "first_source": self.display.get((key, "source")),
            "first_candidate": request.get("candidate"),
            "first_dispatch": request.get("dispatch"),
            "first_target": self.display.get((key, "target")),
            "first_translated": self.display.get((key, "translated")),
            "first_sustained_translation": self.display.get((key, "sustained_translation")),
        }
        for name, wall in walls.items():
            samples[name].append(wall - start if wall is not None and wall >= start else None)
        for name in ("eligible_wait", "dispatch_to_result"):
            samples[name].append(request.get(name))


def observe(events, target, counts, timing, quiet, backlog, latest):
    """Measure UI exposure of text that is revised, cleared or withdrawn."""
    visible = {}
    rendered = {}
    translations = {}
    last_tick = 0

    def finish_translation(key, now, interrupted):
        # A new translation can replace a draft without leaving a blank.
        # Count the whole uninterrupted run, even for a withdrawn row.
        since = translations.pop(key, None)
        if since is None:
            return
        if interrupted:
            counts["translation_interruptions"] += 1
            counts["interrupted_translation_ms"] += now - since
        first = timing.display.get((key, "translated"))
        if first is None:
            return
        # ASR can withdraw and reuse a row ID between two visible ticks.
        since = max(first, since)
        retained = False
        if not interrupted:
            _, (source, text, _), final, status, _, _ = latest[key]
            retained = (
                final
                and status == "final"
                and text.strip() == rendered[key][1]
                and translated_pair(source, text.strip(), target)
            )
        if now - since >= 1000 or retained:
            timing.display.setdefault((key, "sustained_translation"), since)

    def show_translation(event, text, previous):
        key, now, start = event["id"], event["wall_ms"], max(0, event["start_ms"])
        old_start, prior = rendered.get(key, (None, ""))
        # Mirror translationState in ui/caption-render.js for continuity only.
        # Older logs did not distinguish a retry from an explicit clear.
        hold = not event["target_text"] and event.get("clear_translation") is False and start == old_start
        shown = prior if hold else text
        rendered[key] = start, shown
        if not translated_pair(event["source_text"], shown, target):
            finish_translation(key, now, True)
        elif text != previous and not hold:
            # Keep the original journal clock. A copied draft still on screen
            # through a retry cannot start a continuous run by changing source.
            timing.display.setdefault((key, "translated"), now)
            if shown != prior:
                translations.setdefault(key, now)

    finalizing, confirmed, withdrawn, filtered = set(), set(), set(), set()
    wall = 0
    for event in events:
        kind = event["event"]
        if "wall_ms" in event:
            now = unsigned(event["wall_ms"])
            require(now >= wall, "Out-of-order replay events")
            wall = now
        source_id = event.get("source_id")
        if kind == "asr_decode":
            require(event["source"] == "system", "Wrong ASR track")
            counts["asr_decode_us"] += unsigned(event["decode_us"])
            if event.get("finalizing") is True and source_id is not None:
                finalizing.add(source_id)
            if event.get("filtered_tail") is True:
                require(event.get("finalizing") is True and source_id is not None, "Missing tail boundary")
                filtered.add(source_id)
            tail = event["trailing_quiet_ms"]
            if tail is not None and unsigned(tail):
                quiet[event["source"], unsigned(event["source_end_ms"])] = tail
        elif kind == "asr" and source_id is not None:
            require(event.get("source", "system") == "system", "Wrong ASR track")
            if (event.get("source_text", event.get("english")) or "").strip():
                timing.asr.setdefault(source_id, event.get("wall_ms"))
                if event.get("is_final") is True:
                    confirmed.add(source_id)
        elif kind == "asr_withdraw" and source_id is not None:
            require(event.get("source", "system") == "system", "Wrong ASR track")
            withdrawn.add(source_id)
            confirmed.discard(source_id)
            timing.asr.pop(source_id, None)
            # A replacement can reuse the ID between ticks, without a caption_removed.
            timing.withdraw(source_id)
            rendered.pop(source_id, None)
        if kind == "health":
            backlog.append((event["wall_ms"], unsigned(event["pending_translations"])))
        if (kind == "error" and event.get("component") == "speaker") or (
            kind == "health" and event.get("speaker_notice")
        ):
            counts["speaker_notices"] = 1
        if kind == "translation_dispatch" and event.get("id") is not None:
            timing.dispatch(event)
        elif kind == "translation_result":
            timing.result(event)
            if event["ok"] is not True:
                counts["translation_errors"] += 1
        if kind in ("caption", "caption_removed"):
            key = event["id"]
            removed = kind == "caption_removed"
            if removed:
                require(type(event["withdrawn"]) is bool, "Invalid caption withdrawal")
                counts["withdrawn"] += int(event["withdrawn"])
                if event["withdrawn"]:
                    latest.pop(key, None)
                    timing.withdraw(key)
            else:
                require(type(event["final_input"]) is bool, "Invalid caption finality")
                it.normalize_caption(event, target)
                latest[key] = caption_state(event)
            for field in ("source", "target"):
                index = key, field
                previous, since, repeating = visible.get(index, ("", 0, False))
                now = event["wall_ms"]
                text = "" if removed else event[field + "_text"].strip()
                if previous and previous != text and (not removed or event["withdrawn"]):
                    counts[field + "_updates"] += 1
                    if not text.startswith(previous):
                        counts[field + "_revisions"] += 1
                        counts[field + "_revised_ms"] += now - since
                if not removed and event["visibility"] != "ui_tick":
                    continue
                if field == "target":
                    last_tick = now
                    if removed:
                        finish_translation(key, now, event["withdrawn"])
                        rendered.pop(key, None)
                    else:
                        show_translation(event, text, previous)
                # Only a visible replacement or removal closes a measured interval.
                if repeating and (removed or text != previous):
                    counts[field + "_draft_repetition_ms"] += now - since
                if removed:
                    visible.pop(index, None)
                elif text != previous:
                    # A later correction can hide a wrong-script flash in the saved row.
                    if any(c.isalpha() for c in text) and not (has_script(text, "ko") or has_script(text, "en")):
                        counts[field + "_other_script_displays"] += 1
                    repeating = not event["final_input"] and it.runaway_repetition(event, field + "_text")
                    if repeating:
                        counts[field + "_draft_repetitions"] += 1
                    visible[index] = text, now, repeating
                if text:
                    timing.display.setdefault(index, now)
        yield event
    # The journal records changes. A drain or health event provides no
    # evidence that an open draft spent more time on screen.
    for key in list(translations):
        finish_translation(key, last_tick, False)
    # A final decode may contain only noise. Speech coverage needs a reference.
    if finalizing:
        counts.update(asr_finalizing=len(finalizing), asr_unconfirmed=len(finalizing - confirmed))
    if filtered:
        counts["asr_filtered_tails"] = len(filtered - confirmed)
    if withdrawn:
        counts["asr_withdrawn"] = len(withdrawn)


def asr_matches(meta, adapter):
    # Models::asr_name only adds the CPU suffix in the macOS research build.
    # Older journals have no evaluator and remain diagnostic only.
    evaluator = meta.get("evaluator")
    mac = evaluator == EVALUATORS["macos"]
    if adapter == "qwen" or (adapter == "qwen_cpu" and evaluator is None):
        return meta["asr"] == "Qwen3-ASR" or ((mac or evaluator is None) and meta["asr"] == "Qwen3-ASR CPU")
    if adapter in ("qwen_mlx", "cohere2nano") and evaluator is not None and not mac:
        return False
    names = {
        "whisper": "Whisper",
        "qwen_mlx": "Qwen3-ASR",
        "qwen_cpu": "Qwen3-ASR CPU" if mac else "Qwen3-ASR",
        "cohere2nano": "Cohere Transcribe 2.0 Nano",
        "nemotron": "Nemotron 3.5",
    }
    return meta["asr"] == names[adapter]


def uncontrolled_experiments(meta):
    return (
        meta["audio_wake_experiment"] != "event"
        or meta.get("recording", False) is not False
        or meta["speaker_vad_requested"] is not False
        or meta["speaker_timeline_enabled"] is not False
        or any(
            value is not None
            for key, value in meta.items()
            if key.endswith("_experiment") and key != "audio_wake_experiment"
        )
    )


def meeting(case, directory, models, arm):
    summary = load(directory / "summary.json")
    events = lines(directory / "events.jsonl")
    meta = next(events)
    target = case["target"]
    asr, mt = models[arm["asr"]], models[arm["mt"]]
    wav = str(directory.parent / "audio.wav")
    translators = {
        "hy": "Hy-MT3",
        "hyi1": "Hy-MT3-i1",
        "tri": "Tri-1.8B-Translation",
        "gaon": "Gaon-1.7B-v2-Translate",
    }
    require(
        meta["event"] == "metadata"
        and meta["measurement"] == "production_path_paced"
        and meta["model_start"] == "cold_process"
        and meta["source_path"] == meta["source_probe"]["format"]["filename"] == wav
        and unsigned(meta["sample_rate"]) == 16000
        and unsigned(meta["channels"]) == 1
        and meta["sample_format"] == "s16le"
        and type(meta["speed"]) in (int, float)
        and meta["speed"] == 1
        and meta["stop_at_eof"] is True
        and unsigned(meta["clip_start_ms"]) == 0
        and meta["requested_duration_ms"] is None
        and meta["target"] == summary.get("target", "ko") == target
        and meta["recognition"] == summary["recognition"] == case["recognition"]
        and meta["bilingual"] is (case["recognition"] == "auto")
        and meta["policy"] == summary["policy"] == arm["policy"]
        and meta["translator"] == summary["translator"] == mt["translator"]
        and meta["translation"] == translators[mt["translator"]]
        and asr_matches(meta, asr["adapter"])
        and meta["microphone_track"] is None
        and meta["microphone_looped"] is False
        and summary.get("microphone_samples") is None
        and summary.get("microphone_audio") is None
        and meta["evaluation_qwen_model"] == str(asr["path"])
        and meta["evaluation_hy_model"] == str(mt["path"])
        and type(meta["speaker_labels_enabled"]) is bool,
        "Replay profile differs from requested trial",
    )
    audio = summary["audio"]
    # The native ring pads its final millisecond. Keep the decoded duration
    # unpadded for RTF and sustained recording thresholds.
    padding = -case["samples"] % 16
    ring_samples = case["samples"] + padding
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
            unsigned(summary["audio_samples"]) != case["samples"]
            or unsigned(summary["padding_samples"]) != padding
            or unsigned(audio["produced_samples"]) != ring_samples
            or unsigned(audio["consumed_samples"]) != ring_samples
        ),
    )
    if meta.get("evaluator") in EVALUATORS.values():
        counts["verified_replays"] = 1
        counts["evaluator_" + meta["evaluator"].replace("-", "_")] = 1
    labeled = bool(case["turns"] and "speaker" in case["turns"][0])
    pinned = "speaker" in models
    if uncontrolled_experiments(meta) or (meta["speaker_labels_enabled"] and not pinned):
        counts["uncontrolled_experiments"] = 1
    if labeled and not pinned:
        counts["missing_speaker_model"] = 1
    timing, quiet, samples, backlog, latest = ReplayTiming(), {}, defaultdict(list), [], {}
    if (elapsed := verify_translator(mt, meta)) is not None:
        samples["translation_verify"].append(elapsed)
    stable = it.stable_final(observe(events, target, counts, timing, quiet, backlog, latest))
    if (pinned or labeled) and (counts["speaker_notices"] or (pinned and not meta["speaker_labels_enabled"])):
        counts["speaker_failures"] = 1
    if "asr_decode_us" not in counts:
        counts["missing_asr_compute"] += 1
    rows = [it.normalize_caption(row, target) for row in lines(directory / "captions.jsonl")]
    require(
        len(latest) == len(rows) == unsigned(summary["caption_count"])
        and latest == {row["id"]: caption_state(row) for row in rows},
        "Retained captions differ from event journal",
    )
    if pinned and not labeled and not any(speaker_id(row) for row in rows):
        counts["missing_speaker_labels"] = 1
    timed_starts = []
    for row in rows:
        require(
            type(row["final_input"]) is bool
            and type(row["start_ms"]) is int
            and max(0, row["start_ms"]) < unsigned(row["end_ms"]),
            "Invalid retained caption",
        )
        key, start = row["id"], max(0, row["start_ms"])
        timing.sample(row, start, samples)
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
        if completed(row) and all(
            samples[k][-1] is not None for k in ("first_source", "first_target", "stable_from_voice")
        ):
            timed_starts.append(start)
    # Do not extrapolate drift from short clips or skip a silent endpoint.
    duration = case["samples"] / 16
    if duration >= 600000:
        windows = ((0, 300000), (duration - 300000, duration))
        start, end = [distribution([n for t, n in backlog if a <= t < b])["p95_ms"] for a, b in windows]
        if start is not None and end is not None:
            counts.update(backlog_trials=1, backlog_increases=int(end > start))
        else:
            counts["missing_backlog_window"] += 1
        # Idle health ticks alone do not establish sustained speech throughput.
        if all(
            any(a <= t < b for t in timed_starts)
            and any(
                a <= t["start_ms"] < b and has_script(t["text"], t.get("language", case["source"]))
                for t in case["turns"]
            )
            for a, b in windows
        ):
            counts["timed_endpoint_trials"] += 1
        for name in ("first_source", "first_target"):
            early, late = [
                distribution([v for r, v in zip(rows, samples[name], strict=True) if a <= max(0, r["start_ms"]) < b])
                for a, b in windows
            ]
            for percentile in ("p50_ms", "p95_ms"):
                a, b = early[percentile], late[percentile]
                samples[name + "_drift_" + percentile[:-3]].append(b - a if a is not None and b is not None else None)
    return result(case, "meeting", rows, counts, samples), rows
