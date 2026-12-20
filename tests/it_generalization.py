"""Paired replay of the Korean IT suite. Never run the held-out split by default."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import subprocess

from korean_it import check_summary, verify_audio

MANIFEST = Path(__file__).with_name("fixtures") / "it_generalization.json"
FIELDS = ("source_text", "target_text")


def suite(split, manifest=MANIFEST):
    cases = json.loads(manifest.read_text())
    if (len(cases) != 20 or len({c["id"] for c in cases}) != 20
            or len({c["pcm_sha256"] for c in cases}) != 20
            or sum(c["split"] == "development" for c in cases) != 15
            or sum(c["split"] == "holdout" for c in cases) != 5):
        raise ValueError("Invalid split or duplicate samples")
    for case in cases:
        if not re.fullmatch(r"[\w-]{11}", case["id"]) or len(case["checks"]) != 2:
            raise ValueError("Malformed case")
        for source, target in case["checks"]:
            if any(re.search(pattern, "", re.I) for pattern in (source, target)):
                raise ValueError("Empty match")
    return [c for c in cases if c["split"] == split]


def checks(case, rows):
    result = {}
    for i, pair in enumerate(case["checks"]):
        for field, pattern in zip(FIELDS, pair, strict=True):
            result[f"{field}/{i}"] = any(re.search(pattern, row[field], re.I) for row in rows)
    return result


def signature(row):
    return row["source_text"], row["target_text"], row["end_ms"]


def stable_final(events):
    """Mirror eval_replay/latency.rs. A later correction begins a new interval."""
    stable = {}
    for event in events:
        if event["event"] == "caption_removed" and event["withdrawn"]:
            stable.pop(event["id"], None)
        if event["event"] != "caption":
            continue
        key = event["id"]
        if (not event["final_input"] or event["status"] != "final"
                or not event["target_text"].strip()):
            stable.pop(key, None)
        elif key not in stable or signature(event) != stable[key][0]:
            stable[key] = signature(event), event["wall_ms"]
    return stable


def inspect(case, folder):
    summary = json.loads((folder / "summary.json").read_text())
    check_summary(summary, case["duration_ms"])
    if (summary["target"], summary["recognition"]) != ("en", "auto"):
        raise ValueError("Expected automatic recognition and English output")
    with (folder / "events.jsonl").open() as stream:
        meta = json.loads(next(stream))
        stable = stable_final(map(json.loads, stream))
    if (not summary["asr_drained"] or summary["padding_samples"]
            or summary["audio"]["produced_samples"] != case["duration_ms"] * 16
            or summary["audio"]["consumed_samples"] != case["duration_ms"] * 16):
        raise ValueError("Audio incomplete or padded")
    if (meta["measurement"] != "production_path_paced" or not meta["stop_at_eof"]
            or meta["speed"] != 1 or meta["clip_start_ms"] != 0):
        raise ValueError("Wrong replay settings")
    verify_audio(Path(meta["source_path"]), case)
    rows = [json.loads(line) for line in (folder / "captions.jsonl").read_text().splitlines()]
    if len(rows) != summary["caption_count"]:
        raise ValueError("Wrong row count")
    failures = []
    if not rows or any(not r["final_input"] or r["status"] != "final" or not r["target_text"].strip() for r in rows):
        failures.append("missing_or_unfinished")
    if any(re.search("[가-힣ㄱ-ㅎㅏ-ㅣᄀ-ᇿ]", r["target_text"]) for r in rows):
        failures.append("hangul_in_output")
    if any(r["source_text"].isascii() and re.search("[A-Za-z]", r["source_text"])
           and r["source_text"] != r["target_text"] for r in rows):
        failures.append("passthrough_changed")
    timings = []
    for row in rows:
        t = row["timing"]
        if not row["target_text"].strip() or row["status"] != "final":
            continue
        pair, wall = stable[row["id"]]
        if pair != signature(row):
            raise ValueError("Final event and retained caption disagree")
        first = t["first_target_wall_ms"] - max(0, row["start_ms"])
        timings.append((first if first >= 0 else None, max(0, wall - max(0, row["end_ms"]))))
    profile = {k: v for k, v in meta.items() if k.endswith("_experiment") or k in (
        "asr", "translation", "evaluation_hy_model", "evaluation_qwen_model", "frame_ms",
        "speaker", "sample_rate", "microphone_track", "ui_tick_ms")}
    return dict(checks=checks(case, rows), failures=failures, timing=timings, profile=profile)


def latency(runs):
    pairs = [pair for item in runs.values() for pair in item["timing"]]
    result = {}
    for index, name in enumerate(("first", "final")):
        values = sorted(pair[index] for pair in pairs if pair[index] is not None)
        if values:
            result[name] = {f"p{p}": values[math.ceil(len(values)*p/100)-1] for p in (50, 95)}
            result[name]["count"] = len(values)
    return result


def compare(before, after, budgets):
    if not before or before.keys() != after.keys():
        raise ValueError("Mismatched cases")
    failures, gains = [], []
    for key, new in after.items():
        old = before[key]
        if old["profile"] != new["profile"] or old["checks"].keys() != new["checks"].keys():
            raise ValueError(f"{key}: different configuration")
        failures.extend(f"{key}/{reason}" for reason in new["failures"])
        for label, value in new["checks"].items():
            if value != old["checks"][label]:
                (gains if value else failures).append(f"{key}/{label}")
    left, right = latency(before), latency(after)
    for stage in left:
        for name, budget in budgets.items():
            if stage not in right or right[stage][name] > left[stage][name] + budget:
                failures.append(f"{stage}/{name}")
    return dict(passed=not failures, failures=failures, gains=gains, budgets_ms=budgets,
                timing_ms=[left, right], baseline=before, candidate=after)


def run(args):
    cases = suite(args.split, args.manifest)
    for c in cases:
        verify_audio(args.audio / (c["id"] + ".wav"), c)
    if args.binary:
        args.results.mkdir(parents=True, exist_ok=False)
        for c in cases:
            key = c["id"]
            subprocess.run([args.binary.resolve(), "--eval-meeting",
                            (args.audio / (key + ".wav")).resolve(), "--target", "en",
                            "--recognition", "auto", "--out", (args.results / key).resolve(),
                            "--stop-at-eof"], check=True)
    current = {c["id"]: inspect(c, args.results / c["id"]) for c in cases}
    if args.baseline:
        old = {c["id"]: inspect(c, args.baseline / c["id"]) for c in cases}
        report = compare(old, current, {"p50": args.p50, "p95": args.p95})
    else:
        report = dict(passed=all(not r["failures"] for r in current.values()), candidate=current)
    report["split"] = args.split
    report["manifest_sha256"] = hashlib.sha256(args.manifest.read_bytes()).hexdigest()
    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audio", type=Path)
    parser.add_argument("results", type=Path)
    parser.add_argument("--manifest", type=Path, default=MANIFEST)
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--split", choices=["development", "holdout"], default="development")
    parser.add_argument("--p50", type=int, default=100, help="Max median increase (ms)")
    parser.add_argument("--p95", type=int, default=200, help="Max p95 increase (ms)")
    options = parser.parse_args()
    if min(options.p50, options.p95) < 0:
        parser.error("Negative latency budget")
    raise SystemExit(run(options))
