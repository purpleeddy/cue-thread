"""Score clipped AMI replays offline, including simultaneous speech, with no collar.

python3 tests/speaker_quality.py REFERENCES RUN [--baseline BASE_RUN]
REFERENCES contains manifest.json and <id>.ref / <id>.asr.jsonl.
RUN and BASE_RUN contain <id>/summary.json, <id>/events.jsonl and <id>/captions.jsonl.
Comparisons fail on any clip with increased DER, confusion time, false alarm time,
English WER or cpWER.

fixed_caption_min_errors_ms is a diagnostic floor for the DER numerator with
one reference speaker or no label per final system caption. It is null when
captions overlap and does not participate in comparisons.
"""
import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import re
import unicodedata

from korean_it import check_summary, verify_audio


def interval(row):
    return (row.get("source_start_ms", row["start_ms"]),
            row.get("source_end_ms", row["end_ms"]))


def best_match(weights, refs, outputs):
    # AMI has four reference speakers. Keep the highest overlap for each
    # subset assigned so far, allowing surplus output profiles to go unused.
    states = {0: (0, {})}
    for output in sorted(outputs):
        updated = states.copy()
        for mask, (score, mapping) in states.items():
            for index, ref in enumerate(sorted(refs)):
                bit = 1 << index
                gain = weights[ref, output]
                if gain and not mask & bit and score + gain > updated.get(mask | bit, (0,))[0]:
                    updated[mask | bit] = score + gain, {**mapping, output: ref}
        states = updated
    return max(states.values(), key=lambda item: item[0])


def _speaker_intervals(reference, captions, duration):
    """Yield each interval's duration and distinct active speaker IDs on each side."""
    events = defaultdict(list)
    for side, rows in enumerate((reference, captions)):
        for row in rows:
            label = row["speaker"]
            if isinstance(label, dict):
                label = label["id"]
            if label is None and side == 1:
                continue
            if label is None or label == "":
                raise ValueError("Missing speaker label")
            start, end = interval(row)
            if start >= end:
                raise ValueError("Invalid segment duration")
            start, end = max(0, start), min(duration, end)
            if start < end:
                events[start].append((side, str(label), 1))
                events[end].append((side, str(label), -1))

    active = [Counter(), Counter()]
    previous = 0
    for time, changes in sorted(events.items()):
        if time > previous:
            yield time - previous, tuple(active[0]), tuple(active[1])
        for side, label, delta in changes:
            active[side][label] += delta
            if not active[side][label]:
                del active[side][label]
        previous = time


def fixed_caption_min_errors_ms(reference, captions, duration):
    """Minimum DER error time if only the label of each caption may change."""
    # Give even unlabeled captions a unique ID so duplicate or overlapping
    # output intervals cannot disappear behind a shared speaker label.
    indexed = (dict(start_ms=start, end_ms=end, speaker=i)
               for i, (start, end) in enumerate(map(interval, captions)) if start < end)
    matches = defaultdict(Counter)
    silence = Counter()
    total = 0
    for dt, ref, out in _speaker_intervals(reference, indexed, duration):
        if len(out) > 1:
            return None
        total += dt * len(ref)
        if out:
            caption = out[0]
            if not ref:
                silence[caption] += dt
            for speaker in ref:
                matches[caption][speaker] += dt
    # With no labels every speaker is missed. Naming one saves their overlap
    # but adds false alarms during silence. Leave the caption blank if cheaper.
    return total - sum(max(0, max(times.values()) - silence[caption])
                       for caption, times in matches.items())


def diarize(reference, captions, duration):
    refs, outputs = set(), set()
    weights = Counter()
    total = missed = false_alarm = overlap = 0
    for dt, ref, out in _speaker_intervals(reference, captions, duration):
        refs.update(ref)
        outputs.update(out)
        total += dt * len(ref)
        overlap += dt * (len(ref) > 1)
        missed += dt * max(0, len(ref) - len(out))
        false_alarm += dt * max(0, len(out) - len(ref))
        for a in ref:
            for b in out:
                weights[a, b] += dt
    if not total:
        raise ValueError("Empty speaker reference")
    correct, mapping = best_match(weights, refs, outputs)
    confusion = total - missed - correct
    return dict(reference_speaker_ms=total, correct_speaker_ms=correct,
                missed_ms=missed, confusion_ms=confusion, false_alarm_ms=false_alarm,
                overlap_ms=overlap, reference_profiles=len(refs), output_profiles=len(outputs),
                mapping=mapping, der_percent=round(100 * (total - correct + false_alarm) / total, 2),
                speaker_classification_percent=round(100 * correct / total, 2),
                label_coverage_percent=round(100 * (total - missed) / total, 2))


def words(rows, key, duration):
    result = []
    for row in sorted(rows, key=interval):
        if 0 <= sum(interval(row)) < 2 * duration:
            text = unicodedata.normalize("NFKC", row[key]).casefold().replace("’", "'")
            text = re.sub(r"(?<=\d),(?=\d{3}\b)", "", text)
            result.extend(re.findall(r"\d+\.\d+|\w+(?:'\w+)*", text))
    return result


def edit_count(expected, actual):
    previous = list(range(len(actual) + 1))
    for i, word in enumerate(expected, 1):
        current = [i]
        for j, candidate in enumerate(actual, 1):
            current.append(min(previous[j] + 1, current[-1] + 1,
                               previous[j - 1] + (word != candidate)))
        previous = current
    return previous[-1]


def speaker_streams(rows, field, duration):
    streams = defaultdict(list)
    for row in sorted(rows, key=interval):
        label = row.get("speaker")
        if isinstance(label, dict):
            label = label["id"]
        tokens = words([row], field, duration)
        if tokens:
            streams[None if label is None else str(label)].extend(tokens)
    return streams


def word_error(reference, captions, duration):
    expected = words(reference, "text", duration)
    actual = words(captions, "english", duration)
    refs = speaker_streams(reference, "text", duration)
    outputs = speaker_streams(captions, "english", duration)
    if not expected or None in refs:
        raise ValueError("Missing speaker or word reference")
    # Minimum-permutation concatenated WER. Start with all words deleted
    # and inserted. Match each speaker once to maximize edit savings.
    # Unlabeled words form a separate stream, so also report their count.
    streams = list(outputs.values())
    weights = {(key, i): len(a) + len(b) - edit_count(a, b)
               for key, a in refs.items() for i, b in enumerate(streams)}
    saved, _ = best_match(weights, refs, range(len(streams)))
    cp_edits = len(expected) + len(actual) - saved
    edits = edit_count(expected, actual)
    return dict(reference_words=len(expected), edits=edits,
                wer_percent=round(100 * edits / len(expected), 2),
                cp_edits=cp_edits, cpwer_percent=round(100 * cp_edits / len(expected), 2),
                unlabeled_words=len(outputs.get(None, [])), hypothesis_words=len(actual))


def score_clip(folder, run, clip):
    name, duration = clip["id"], clip["duration_ms"]

    def read_reference(extension, key):
        raw = (folder / f"{name}.{extension}").read_bytes()
        if hashlib.sha256(raw).hexdigest() != clip[key]:
            raise ValueError(f"{name} {extension} reference hash mismatch")
        return [json.loads(line) for line in raw.splitlines()]

    summary = json.loads((run / name / "summary.json").read_bytes())
    rows = [json.loads(line) for line in (run / name / "captions.jsonl").read_bytes().splitlines()]
    check_summary(summary, duration)
    audio = summary["audio"]
    frames = duration * 16
    if (summary["caption_count"] != len(rows) or not summary["asr_drained"]
            or summary["padding_samples"] or summary["audio_samples"] != frames
            or audio["produced_samples"] != frames or audio["consumed_samples"] != frames
            or audio["unavailable_requested_samples"]):
        raise ValueError(f"{name} incomplete replay")
    with (run / name / "events.jsonl").open() as events:
        meta = json.loads(events.readline())
    if (meta["event"] != "metadata" or meta["clip_start_ms"] != 0
            or meta["source_media_ms"] != 0 or meta["sample_rate"] != 16000
            or meta["channels"] != 1 or meta["sample_format"] != "s16le"):
        raise ValueError(f"{name} expected the complete mono 16 kHz PCM16 clip")
    verify_audio(meta["source_path"], clip)
    captions = [row for row in rows if row["source"] == "system" and row["final_input"]]
    if not any(row["english"].strip() for row in captions):
        raise ValueError(f"{name} no final system captions")
    reference = read_reference("ref", "ref_sha256")
    return dict(split=clip["split"],
                **diarize(reference, captions, duration),
                fixed_caption_min_errors_ms=fixed_caption_min_errors_ms(reference, captions, duration),
                **word_error(read_reference("asr.jsonl", "asr_sha256"), captions, duration))


def errors(score):
    return score["missed_ms"] + score["false_alarm_ms"] + score["confusion_ms"]


def evaluate(folder, run, baseline=None):
    clips = json.loads((folder / "manifest.json").read_bytes())
    if not clips or len({c["id"] for c in clips}) != len(clips):
        raise ValueError("Empty or duplicate clip list")
    scores, regressions = {}, []
    for clip in clips:
        name = clip["id"]
        current = scores[name] = score_clip(folder, run, clip)
        if baseline:
            before = score_clip(folder, baseline, clip)
            if errors(current) > errors(before):
                regressions.append(f"{name} DER")
            if current["confusion_ms"] > before["confusion_ms"]:
                regressions.append(f"{name} confusion_ms")
            if current["false_alarm_ms"] > before["false_alarm_ms"]:
                regressions.append(f"{name} false_alarm_ms")
            if current["edits"] > before["edits"]:
                regressions.append(f"{name} WER")
            if current["cp_edits"] > before["cp_edits"]:
                regressions.append(f"{name} cpWER")
    total = sum(score["reference_speaker_ms"] for score in scores.values())
    return dict(clips=scores, regressions=regressions,
                der_percent=round(100 * sum(map(errors, scores.values())) / total, 2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("references", type=Path)
    parser.add_argument("run", type=Path)
    parser.add_argument("--baseline", type=Path)
    args = parser.parse_args()
    report = evaluate(args.references, args.run, args.baseline)
    print(json.dumps(report, indent=2))
    raise SystemExit(bool(report["regressions"]))
