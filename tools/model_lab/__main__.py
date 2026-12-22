"""Compare pinned local models through the CueThread private CLI."""

import argparse
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import wave
from collections import defaultdict
from itertools import product
from pathlib import Path
from tempfile import TemporaryDirectory

from . import manifest as spec
from . import report, score

INVALID = (
    OSError,
    ValueError,
    KeyError,
    TypeError,
    AttributeError,
    EOFError,
    wave.Error,
    re.error,
    StopIteration,
    OverflowError,
)


def trial(binary, stage, case, models, arm, env, folder):
    out = folder / "result"
    flags = ["--target", case["target"]]
    if "asr" in arm:
        flags += ["--recognition", case["recognition"], "--qwen-model", models[arm["asr"]]["path"]]
    if "mt" in arm:
        mt = models[arm["mt"]]
        flags += ["--hy-model", mt["path"]]
        if mt["translator"] != "hy":
            flags += ["--translator", mt["translator"]]
    data = b""
    if stage == "asr":
        pcm = folder / "audio.pcm"
        pcm.write_bytes(spec.read_pcm(case))
        args = ["--probe-asr"]
        data = (json.dumps({"id": "clip", "pcm": str(pcm)}) + "\n").encode()
    elif stage == "mt":
        turns = folder / "turns.jsonl"
        with turns.open("w", encoding="utf-8") as stream:
            for turn in case["turns"]:
                stream.write(json.dumps({k: turn[k] for k in ("start_ms", "end_ms", "text")}) + "\n")
        args = ["--eval-translate", turns, "--out", out]
    else:
        audio = folder / "audio.wav"
        with wave.open(str(audio), "wb") as stream:
            stream.setparams((1, 2, 16000, 0, "NONE", ""))
            stream.writeframes(spec.read_pcm(case))
        args = ["--eval-meeting", audio, "--out", out, "--stop-at-eof"]
        if arm["policy"] != "baseline":
            flags += ["--policy", arm["policy"]]
    process = None
    try:
        process = subprocess.run(
            [binary, *args, *flags],
            env=env,
            input=data,
            check=False,
            stdout=subprocess.PIPE if stage == "asr" else subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=300 + case.get("samples", 0) / 16000,
        )
        if stage == "asr":
            measured, rows = score.asr(case, spec.parse(process.stdout))
        elif stage == "mt":
            measured, rows = score.mt(case, score.lines(out), native=True)
        else:
            measured, rows = score.meeting(case, out, models, arm)
        if process.returncode:
            measured["counts"]["trial_errors"] = 1
        return measured, rows
    except subprocess.TimeoutExpired:
        reason = "timeout"
    except INVALID:
        reason = "invalid_output" if process and not process.returncode else "process_failed"
    return {"counts": dict(trial_errors=1, **{reason: 1}), "samples": {}, "checks": {}}, []


def benchmark(args, plans, models, cases):
    binary = args.binary.resolve(strict=True)
    binary_sha = spec.digest(binary)
    groups = defaultdict(list)
    for case in cases:
        groups[case["source"], case["target"], case["condition"], case["recognition"]].append(case)
    cards, blind = [], {}
    sustained = defaultdict(set)
    with TemporaryDirectory() as work:
        home = Path(work).resolve()
        env = {k: v for k, v in os.environ.items() if not k.startswith("CUETHREAD_")}
        env.update(CUETHREAD_MODEL_HOME=str(home), CUETHREAD_SPEAKER_HOME=str(home / "legacy"))
        if "speaker" in models:
            directory = home / "components/speaker"
            directory.mkdir(parents=True)
            shutil.copyfile(models["speaker"]["path"], directory / models["speaker"]["path"].name)
        for plan, group in product(plans, groups.values()):
            pairs = []
            for case, i in product(group, range(args.cycles * 2)):
                pair, rows = [None, None], [None, None]
                for side in (1, 0) if i % 2 else (0, 1):
                    with TemporaryDirectory(dir=home) as scratch:
                        pair[side], rows[side] = trial(
                            binary, plan["stage"], case, models, plan["arms"][side], env, Path(scratch)
                        )
                pairs.append(pair)
                if plan["stage"] == "meeting" and report.sustained_pair(case, pair):
                    sustained[plan["candidate"], case["source"] + "-" + case["target"]].add(case["group"])
                if (
                    args.blind
                    and not i
                    and plan["stage"] != "asr"
                    and not any(t["counts"].get("trial_errors") for t in pair)
                ):
                    report.add_blind(blind, case, plan, rows)
            cards.append(report.compare(plan, group, pairs))
    for card in cards:
        if card["stage"] == "meeting":
            card["sustained_recordings"] = len(sustained[card["experiment"], card["direction"]])
    spec.verify_models(models)
    spec.require(spec.digest(binary) == binary_sha, "Binary changed during the benchmark")
    spec.require(spec.digest(args.manifest) == args.manifest_sha, "Manifest changed during the benchmark")
    result = {
        "schema": 1,
        "split": args.split,
        "cycles": args.cycles,
        "order": "ABBA",
        "automatic_checks": "proxies_only",
        "promotion": "manual_only",
        "system": platform.system(),
        "architecture": platform.machine(),
        "binary_sha256": binary_sha,
        "manifest_sha256": args.manifest_sha,
        "models": {
            k: {
                "role": m["role"],
                "sha256": sorted(m["files"].values()),
                "translator": m["translator"] if m["role"] == "mt" else None,
            }
            for k, m in models.items()
        },
        "limits": report.LIMITS,
        "scorecards": cards,
    }
    report.write(args.out, result, blind)
    return int(any(c[side]["counts"].get("trial_errors") for c in cards for side in ("baseline", "candidate")))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for command in ("check", "run"):
        cmd = commands.add_parser(command)
        cmd.add_argument("manifest", type=Path)
        cmd.add_argument("--pins", type=Path)
        cmd.add_argument("--stage", choices=(*spec.AXES, "all"), default="all")
        cmd.add_argument("--split", choices=spec.SPLITS, default="development")
        cmd.add_argument("--cycles", type=int, default=1)
        if command == "run":
            cmd.add_argument("--binary", type=Path, required=True)
            cmd.add_argument("--out", type=Path, required=True)
            cmd.add_argument("--blind", action="store_true", help="Export private text for human review")
    review = commands.add_parser("review")
    review.add_argument("run", type=Path)
    review.add_argument("--ratings", type=Path, required=True)
    review.add_argument("--out", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "review":
            result = report.review(args.run, args.ratings)
            args.out.mkdir(mode=0o700, parents=True)
            report.write(args.out, result)
            return 0
        spec.require(args.cycles > 0, "Expected a positive cycle count")
        args.manifest_sha = spec.digest(args.manifest)
        plans, models, cases = spec.prepare(args.manifest, args.stage, args.split, args.pins)
        print(
            json.dumps(
                {
                    "split": args.split,
                    "cases": len(cases),
                    "plans": plans,
                    "processes": len(plans) * len(cases) * args.cycles * 4,
                }
            ),
            flush=True,
        )
        if args.command == "check":
            return 0
        args.out.mkdir(mode=0o700, parents=True)
        return benchmark(args, plans, models, cases)
    except spec.Invalid as error:
        print(error, file=sys.stderr)
    except INVALID as error:
        print(f"{type(error).__name__}: check input schema, local files and fresh output directory", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
