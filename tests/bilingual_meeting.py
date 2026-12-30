"""Verify public clips offline, optionally replay and compare two local builds.

Supply four directories of <id>.wav in public, fresh, it, round4 order.
Use the public and fresh groups from fixtures/meeting-public.json, then
it_generalization.json and it_round4.json. Extract the given start_ms and
duration_ms from youtube.com/watch?v=<video> (Korean videos use id) as
16 kHz mono PCM16 WAV. Checksums cover raw samples, excluding headers.
Add --committee DIRECTORY for 16 Korean legislative meeting excerpts.
Their keyword checks are provisional ASR-derived signals, not transcripts.
Verification alone never runs inference. Use --lab-cases N to print the
first N verified development clips per suite as a local model lab cases array.
Use --results DIR --binary APP to replay serially, then another results
directory with --baseline DIR to gate changes. Re-score by omitting --binary.
Keep holdout separate. Checks are targeted alarms, not human quality scores.
"""
import argparse
from collections import Counter
import json
from pathlib import Path
import re
import subprocess

import it_generalization as it

FIXTURES = Path(__file__).resolve().parent / "fixtures"
SUITES = ("public", "fresh", "it", "round4")


def suite(split, committee=False):
    cases = [dict(c, target="ko", kind="meeting")
             for c in json.loads((FIXTURES / "meeting-public.json").read_text())]
    for name, filename in (("it", "it_generalization.json"), ("round4", "it_round4.json")):
        for item in json.loads((FIXTURES / filename).read_text()):
            kind = next((label for suffix, label in (
                ("회의", "meeting"), ("패널", "panel"), ("대담", "discussion")
            ) if item["category"].endswith(suffix)), None)
            if kind:
                cases.append(dict(item, suite=name, target="en", kind=kind, video=item["id"]))
    if committee:
        cases.extend(dict(c, target="en", kind="meeting")
                     for c in json.loads((FIXTURES / "meeting-committee.json").read_text()))
    for case in cases:
        if len(case["checks"]) < 2 or any(
                len(pair) != 2 or any(re.search(p, "", re.I) for p in pair)
                for pair in case["checks"]):
            raise ValueError(f"Invalid checks for {case['video']}")
    for field in ("video", "pcm_sha256"):
        if len({c[field] for c in cases}) != len(cases):
            raise ValueError(f"Duplicate {field}")
    return [c for c in cases if split == "all" or c["split"] == split]


def score(cases, folder):
    runs = {}
    for case in cases:
        key = case["suite"] + "/" + case["id"]
        run = it.inspect(case, folder / key, target=case["target"])
        if not run["timing"] or any(first is None for first, _ in run["timing"]):
            run["failures"].append("missing_first_latency")
        runs[key] = run
    return runs


def outcomes(runs):
    checks = {f"{key}/{label}": ok for key, run in runs.items()
              for label, ok in run["checks"].items()}
    counts = {}
    for metric in ("source_text", "target_text", "aligned"):
        values = [ok for run in runs.values() for label, ok in run["checks"].items()
                  if label.startswith(metric + "/")]
        counts[metric] = dict(hits=sum(values), total=len(values))
    return dict(counts=counts,
                misses=[key for key, ok in checks.items() if not ok],
                latency_ms=it.latency(runs))


def report(cases, args):
    result = {}
    for target, direction in (("ko", "en-ko"), ("en", "ko-en")):
        group = [c for c in cases if c["target"] == target]
        if not group:
            continue
        entry = result[direction] = dict(videos=Counter(c["kind"] for c in group),
                                         audio_ms=sum(c["duration_ms"] for c in group))
        if not args.results:
            continue
        current = score(group, args.results)
        entry["candidate"] = outcomes(current)
        if args.baseline:
            baseline = score(group, args.baseline)
            if any(r["failures"] for r in baseline.values()):
                raise ValueError(f"Unusable baseline for {direction}")
            comparison = it.compare(baseline, current, {"p50": args.p50, "p95": args.p95})
            entry["baseline"] = outcomes(baseline)
            for field in ("failures", "gains", "budgets_ms"):
                entry[field] = comparison[field]
        else:
            entry["failures"] = [f"{key}/{reason}" for key, run in current.items()
                                 for reason in run["failures"]]
    return result


def lab_case(case, path):
    source = "en" if case["target"] == "ko" else "ko"
    return {
        "id": case["suite"] + "-" + case["id"], "group": case["video"],
        "condition": "technology" if case["suite"] in ("it", "round4") else "meeting",
        "split": case["split"], "source": source, "target": case["target"], "recognition": "auto",
        "audio": str(path), "pcm_sha256": case["pcm_sha256"], "checks": case["checks"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in SUITES:
        parser.add_argument(name, type=Path)
    parser.add_argument("--committee", type=Path, help="Additional Korean committee WAV directory")
    parser.add_argument("--split", choices=["development", "holdout", "all"], default="development")
    parser.add_argument("--only", choices=(*SUITES, "committee"), help="Run one fixture group")
    parser.add_argument("--lab-cases", type=int, metavar="N",
                        help="Export N development cases per suite for tools.model_lab")
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--qwen-model", type=Path)
    parser.add_argument("--hy-model", type=Path)
    parser.add_argument("--results", type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--p50", type=int, default=100, help="Allowed median increase (ms)")
    parser.add_argument("--p95", type=int, default=200, help="Allowed p95 increase (ms)")
    args = parser.parse_args()
    if (args.binary or args.baseline) and not args.results:
        parser.error("--binary and --baseline require --results")
    if min(args.p50, args.p95) < 0:
        parser.error("Expected nonnegative latency budgets")
    cases = suite(args.split, committee=args.committee is not None)
    if args.only:
        cases = [c for c in cases if c["suite"] == args.only]
        if not cases:
            parser.error("No cases for that split and group. Check --committee and --split.")
    if args.lab_cases is not None:
        if args.lab_cases < 1 or args.split != "development" or args.results:
            parser.error("--lab-cases requires a positive count and development clips without replay or scoring")
        names = (*SUITES, "committee") if args.committee else SUITES
        groups = [[c for c in cases if c["suite"] == name] for name in ([args.only] if args.only else names)]
        if any(len(group) < args.lab_cases for group in groups):
            parser.error("Not enough development clips in every requested suite")
        cases = [case for group in groups for case in group[:args.lab_cases]]
    models = []
    for flag, path in (("--qwen-model", args.qwen_model), ("--hy-model", args.hy_model)):
        if path:
            if not args.binary or not path.exists():
                parser.error(f"{flag} requires --binary and a local model")
            models.extend([flag, path.resolve()])
    clips = [(c, (getattr(args, c["suite"]) / (c["id"] + ".wav")).resolve()) for c in cases]
    for case, path in clips:
        it.verify_audio(path, case)
    if args.lab_cases is not None:
        print(json.dumps([lab_case(case, path) for case, path in clips], ensure_ascii=False, indent=2))
        return 0
    if args.binary:
        args.results.mkdir(mode=0o700, parents=True, exist_ok=False)
        for case, path in clips:
            folder = args.results / case["suite"] / case["id"]
            folder.parent.mkdir(exist_ok=True)
            subprocess.run([args.binary.resolve(), "--eval-meeting", path, "--target", case["target"],
                            "--recognition", "auto", "--out", folder.resolve(), "--stop-at-eof", *models], check=True)
    result = report(cases, args)
    print(json.dumps(dict(split=args.split, directions=result), indent=2))
    return int(any(r.get("failures") for r in result.values()))


if __name__ == "__main__":
    raise SystemExit(main())
