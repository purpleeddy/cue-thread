"""Compare timed Chrome replays. Never print caption or reference text."""
import argparse
import json
import math
import re
import statistics
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from evaluation.meeting.meeting_score import edit_count, percentage


def characters(text):
    return "".join(c for c in text.lower() if c.isalnum())


def units(text, lang):
    if lang == "ko":
        return characters(text)
    return re.findall(r"[a-z0-9]+(?:'[a-z]+)?", text.lower())


def timing(values):
    if not values:
        return None
    ordered = sorted(values)
    return {"n": len(values), "median": statistics.median(values), "p90": ordered[math.ceil(len(values) * .9) - 1]}


def erased_chars(before, after):
    """Count old characters outside the longest common subsequence."""
    if after.startswith(before):
        return 0
    if before.startswith(after):
        return len(before) - len(after)
    lengths = [0] * (len(after) + 1)
    for a in before:
        diagonal = 0
        for i, b in enumerate(after, 1):
            old = lengths[i]
            lengths[i] = diagonal + 1 if a == b else max(old, lengths[i - 1])
            diagonal = old
    return len(before) - lengths[-1]


def holds_translation(previous, event):
    return (not event["target_text"] and not event.get("clear_translation") and not event.get("final")
            and previous.get("start_ms") == event.get("start_ms"))


def caption_history(events):
    """Follow the panel's revision order, including drafts later withdrawn."""
    live, revisions, visible = {}, {}, {}
    erased = 0
    for event in events:
        if event["type"] not in ("caption", "remove"):
            continue
        key = str(event["id"])
        if "revision" in event:
            if event["revision"] <= revisions.get(key, -1):
                continue
            revisions[key] = event["revision"]
        if event["type"] == "remove":
            live.pop(key, None)
            erased += len(visible.pop(key, ""))
            continue
        history = live.setdefault(key, [])
        if not history or not holds_translation(history[-1], event):
            text = characters(event["target_text"])
            erased += erased_chars(visible.get(key, ""), text)
            visible[key] = text
        history.append(event)
    return live, erased, sum(len(visible[key]) for key, h in live.items() if h[-1]["final"])


def confirmed_at(history):
    return next(e["ms"] for e in history if e["final"] and e["target_text"])


def opening_times(history, target, start):
    """Measure a translated row without counting a later speaker update."""
    values = [e for e in history if e["target_text"]]
    first = values[0]["ms"] - start
    # The recognizer can also end a real utterance with an ellipsis.
    body = next((e["ms"] - start for e in values
                 if e.get("final") or not e["source_text"].endswith(("…", "..."))), None)
    # A briefly matching draft is not stable if the opening changes again.
    lead = units(values[-1]["target_text"], target)[:4 if target == "ko" else 2]
    stable = None
    if lead:
        for i in reversed(range(len(history))):
            event = history[i]
            if i and holds_translation(history[i - 1], event):
                continue
            if units(event["target_text"], target)[:len(lead)] != lead:
                break
            stable = event["ms"] - start
    return first, body, stable


def score(refs, events, language):
    target = "ko" if language == "en" else "en"
    errors = count = 0
    first, body, prefix, confirmed, updates = [], [], [], [], []
    buckets = [[] for _ in refs]
    live, _, _ = caption_history(events)
    for history in live.values():
        row = history[-1]
        overlap = [min(ref["end"], row["end_ms"]) - max(ref["start"], row["start_ms"]) for ref in refs]
        if max(overlap) > 0 and row["final"]:
            buckets[overlap.index(max(overlap))].append(history)

    for ref, group in zip(refs, buckets):
        group.sort(key=lambda h: h[-1]["start_ms"])
        # Spoken-number prompts use different written forms. Report ASR on public clips separately.
        if ref.get("group") != "synth":
            reference = units(ref["ref"], language)
            heard = units(" ".join(h[-1]["source_text"] for h in group), language)
            errors += edit_count(reference, heard)
            count += len(reference)
        if not group or any(not h[-1]["target_text"] for h in group):
            continue
        shown, complete, stable = opening_times(group[0], target, ref["start"])
        first.append(shown)
        if complete is not None:
            body.append(complete)
        if stable is not None:
            prefix.append(stable)
        confirmed.append(max(confirmed_at(h) for h in group) - ref["end"])
        values = [e["target_text"] for e in group[0] if e["target_text"]]
        updates.append(sum(a != b for a, b in zip(values, values[1:])))
    return {
        "turns": len(refs), "translated": len(confirmed),
        "first_ms": timing(first), "beyond_topic_ms": timing(body), "stable_lead_ms": timing(prefix),
        "final_from_end_ms": timing(confirmed), "changes": timing(updates),
        "public_asr": {"metric": "CER" if language == "ko" else "WER",
                       "errors": errors, "units": count, "percent": percentage(errors, count)}
    }


def score_clips(refs, rows):
    keys = [(x['id'], x['sha']) for x in refs]
    if not refs or len({x['id'] for x in refs}) != len(keys) or keys != [(x['id'], x['sha']) for x in rows]:
        raise ValueError('Expected the same recordings in the same order')
    if any(x['lang'] not in ('en', 'ko') for x in refs):
        raise ValueError('Expected en or ko for each reference')
    result = {}
    for lang in ('en', 'ko'):
        group = [(a, b) for a, b in zip(refs, rows, strict=True) if a['lang'] == lang]
        if not group:
            continue
        pairs = [(units(a['ref'], lang), units(b['result'], lang)) for a, b in group]
        errors = sum(edit_count(a, b) for a, b in pairs)
        count = sum(len(a) for a, _ in pairs)
        result[lang] = {
            'metric': 'CER' if lang == 'ko' else 'WER', 'errors': errors, 'units': count,
            'percent': percentage(errors, count), 'empty': sum(not b for _, b in pairs),
            'decode_ms': timing([b['ms'] for _, b in group])
        }
    return result


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("language", choices=["ko", "en", "clips"])
    cli.add_argument("reference", type=Path)
    cli.add_argument("replay", type=Path, nargs="+")
    args = cli.parse_args()
    references = json.loads(args.reference.read_text())
    for file in args.replay:
        data = json.loads(file.read_text())
        result = score_clips(references, data) if args.language == 'clips' else score(references, data["rows"], args.language)
        print(file.name, json.dumps(result, ensure_ascii=False))
