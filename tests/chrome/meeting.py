"""Replay the desktop meeting fixtures through Chrome at normal playback speed."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import wave

from score import caption_history, confirmed_at, opening_times, timing

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from korean_it import check_case
from evaluation.meeting.meeting_score import edit_count, percentage, tokens
from evaluation.meeting.public_suite import MANIFESTS, verify_audio


def replay(args, case, audio, target):
    verify_audio(audio, case)
    with tempfile.TemporaryDirectory() as tmp, wave.open(str(audio)) as wav:
        pcm = Path(tmp, "sample.pcm")
        pcm.write_bytes(wav.readframes(wav.getnframes()))
        subprocess.run([
            "node", Path(__file__).with_name("replay.cjs"), args.profile, args.model, target, pcm,
        ], check=True, timeout=120 + case["duration_ms"] / 500, stdout=subprocess.DEVNULL,
            env={**os.environ, "ALLOW_EMPTY": "1"})
    data = json.loads((args.profile / f"replay-{target}.json").read_text())
    if data["audio_ms"] != case["duration_ms"]:
        raise ValueError("Incomplete audio replay")
    return data


def measure(data, case, target, folder):
    live, erased, remaining = caption_history(data["rows"])
    rows = [dict(h[-1], status="final" if h[-1]["final"] else "draft") for h in live.values()]
    first = next((r for r in data["rows"] if r.get("target_text")), None)
    first_per_row = []
    beyond_topic = []
    stable_lead = []
    confirmed = []
    for history in live.values():
        row = history[-1]
        if row["final"] and row["target_text"]:
            shown, body, stable = opening_times(history, target, row["start_ms"])
            first_per_row.append(shown)
            if body is not None:
                beyond_topic.append(body)
            if stable is not None:
                stable_lead.append(stable)
            confirmed.append(confirmed_at(history) - row["end_ms"])
    # Count each utterance once, even if its speaker was updated after the text.
    stats = {
        "id": case["id"], "rows": len(rows),
        "translated": sum(r["final"] and bool(r["target_text"]) for r in rows),
        "labeled": sum(bool(r.get("speaker_profile")) for r in rows),
        "first_ms": first["ms"] if first else None,
        "row_first_ms": first_per_row,
        "row_beyond_topic_ms": beyond_topic,
        "row_stable_lead_ms": stable_lead,
        "row_final_ms": confirmed,
        "erased_chars": erased,
        "final_chars": remaining,
        "drain_ms": data["elapsed_ms"] - data["audio_ms"],
        "speaker_failed": any(r["type"] == "speakerUnavailable" for r in data["rows"]),
    }
    if target == "en":
        stats["checks"] = check_case(case, rows)
        if case["reference"] == "music":
            stats["checks"]["no-preview"] = not any(
                r.get("source_text") or r.get("target_text") for r in data["rows"])
    else:
        reference = tokens((folder / (case["id"] + ".txt")).read_text())
        if not reference:
            raise ValueError("Missing English reference")
        heard = tokens(" ".join(row["source_text"] for row in rows))
        stats.update(words=len(reference), edits=edit_count(reference, heard))
    return stats


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", choices=["korean_it", "fresh10"])
    for name in ["audio", "profile", "model", "output"]:
        parser.add_argument(name, type=Path)
    parser.add_argument("--split", default="development", choices=["development", "holdout"])
    args = parser.parse_args()
    target = "en" if args.suite == "korean_it" else "ko"
    suffix = ".sample.wav" if target == "en" else ".wav"
    cases = [c for c in json.loads(MANIFESTS[args.suite].read_text()) if c["split"] == args.split]
    if not cases:
        parser.error("No clips in this split")
    args.output.mkdir(parents=True, exist_ok=False)
    results = []
    for case in cases:
        data = replay(args, case, args.audio / (case["id"] + suffix), target)
        (args.output / (case["id"] + ".json")).write_text(json.dumps(data, ensure_ascii=False))
        stats = measure(data, case, target, args.audio)
        results.append(stats)
        print(case["id"], stats["translated"], "/", stats["rows"], flush=True)
    speech = [s for s, c in zip(results, cases, strict=True) if c.get("reference") != "music"]
    summary = {
        "cases": results,
        "speech_rows": sum(x["rows"] for x in speech),
        "translated": sum(x["translated"] for x in speech),
        "labeled": sum(x["labeled"] for x in speech),
        "erased_per_100_chars": percentage(sum(x["erased_chars"] for x in speech),
                                           sum(x["final_chars"] for x in speech)),
        "first_ms": timing([x["first_ms"] for x in speech if x["first_ms"] is not None]),
        **{key: timing([n for x in speech for n in x[key]]) for key in
           ("row_first_ms", "row_beyond_topic_ms", "row_stable_lead_ms", "row_final_ms")},
        "drain_ms": timing([x["drain_ms"] for x in results]),
    }
    if target == "ko":
        summary["auto_caption_wer"] = percentage(sum(x["edits"] for x in results), sum(x["words"] for x in results))
    else:
        for field in ["source_text", "target_text"]:
            checks = [ok for x in results for k, ok in x["checks"].items() if k.endswith("/" + field)]
            summary[field] = [sum(checks), len(checks)]
    (args.output / "summary.json").write_text(json.dumps(summary, indent=2))
    print({key: value for key, value in summary.items() if key != "cases"})


if __name__ == "__main__":
    main()
