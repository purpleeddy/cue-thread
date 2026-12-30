"""Screen development clips once per configuration. Never produce a qualification report."""

import argparse
import json
import sys
import time
from pathlib import Path

from . import manifest as spec
from . import report, runtime
from .__main__ import INVALID, runner, trial_alerts
from .manifest import require


def select(cases, numbers, all_cases):
    if numbers:
        require(all(1 <= n <= len(cases) for n in numbers), "Unknown development case number")
        return list(dict.fromkeys(numbers))
    if all_cases:
        return list(range(1, len(cases) + 1))
    shortest = {}
    for n, case in enumerate(cases, 1):
        key = case["source"], case["target"], case["condition"], case["recognition"]
        cost = case.get("samples") or sum(len(t["text"]) for t in case["turns"])
        if key not in shortest or cost < shortest[key][0]:
            shortest[key] = cost, n
    return sorted(n for _, n in shortest.values())


def screen(binary, stage, profiles, models, cases, numbers, *, row_times=False):
    results = {name: [] for name in profiles}
    with runner(binary, models) as (run, files, _):
        for n in numbers:
            for name, arm in profiles.items():
                measured, _ = run(stage, cases[n - 1], arm)
                counts = measured["counts"]
                event = {"case": n, "profile": name, "rows": counts.get("rows", 0)}
                if row_times:
                    event["first_sustained_translation_ms"] = measured.get("samples", {}).get(
                        "first_sustained_translation", []
                    )
                if issues := trial_alerts(counts):
                    event["alerts"] = issues
                misses = sum(not hit for hit in measured["checks"].values())
                if misses:
                    event["missed_checks"] = misses
                print(json.dumps(event), file=sys.stderr, flush=True)
                require(not counts.get("trial_errors"), "Trial failed. Check the selected runtime and model files")
                if stage == "meeting":
                    require(
                        counts.get("verified_replays") == 1
                        and not any(
                            counts.get(k) for k in ("uncontrolled_experiments", "replay_errors", "incomplete_audio")
                        ),
                        "Incomplete or uncontrolled meeting replay",
                    )
                results[name].append(measured)
    summary = {}
    for name, rows in results.items():
        pooled = report.pooled(profiles[name], rows)
        summary[name] = {key: pooled[key] for key in ("counts", "checks", "rates")}
        if stage == "meeting":
            summary[name]["latency_ms"] = {
                key: pooled["latency_ms"][key] for key in report.MEETING_TIMINGS if key in pooled["latency_ms"]
            }
    return {"runtime_sha256": runtime.fingerprint(files), "results": summary}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--pins", type=Path)
    parser.add_argument("--stage", choices=spec.AXES, default="asr")
    parser.add_argument("--candidate", action="append", help="Experiment label, repeatable")
    subset = parser.add_mutually_exclusive_group()
    subset.add_argument("--case", type=int, action="append", help="One-based development case number, repeatable")
    subset.add_argument("--all-cases", action="store_true")
    parser.add_argument("--binary", type=Path, help="Omit to preview the workload without starting a model")
    parser.add_argument(
        "--row-times", action="store_true", help="Include per-caption translation delays in meeting progress"
    )
    args = parser.parse_args(argv)
    try:
        require(not args.row_times or args.stage == "meeting", "--row-times requires --stage meeting")
        started = time.monotonic()
        stamp = spec.digest(args.manifest)
        plans, models, cases = spec.prepare(
            args.manifest, args.stage, "development", args.pins, candidates=args.candidate
        )
        choices = {p["candidate"]: p["arms"][1] for p in plans}
        names = args.candidate or choices
        require(set(names) <= choices.keys(), "Unknown candidate for this stage")
        profiles = {"baseline": plans[0]["arms"][0], **choices}
        numbers = select(cases, args.case, args.all_cases)
        summary = {
            "mode": "development_screen",
            "stage": args.stage,
            "cases": numbers,
            "profiles": profiles,
            "processes": len(numbers) * len(profiles),
            "full_processes": 4 * len(plans) * len(cases),
            "paced_seconds": sum(cases[n - 1]["samples"] for n in numbers) * len(profiles) / 16000
            if args.stage == "meeting"
            else 0,
            "manifest_sha256": stamp,
        }
        if args.binary:
            print(json.dumps(summary), file=sys.stderr, flush=True)
            summary.update(screen(args.binary, args.stage, profiles, models, cases, numbers, row_times=args.row_times))
            summary["wall_seconds"] = round(time.monotonic() - started, 2)
        require(spec.digest(args.manifest) == stamp, "Manifest changed during screening")
        print(json.dumps(summary, allow_nan=False))
        return 0
    except spec.Invalid as error:
        print(error, file=sys.stderr)
    except INVALID as error:
        print(f"{type(error).__name__}: check manifest, local files and runtime", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
