"""Compare pinned local models through the CueThread private CLI."""

import argparse
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import time
import wave
from collections import defaultdict
from contextlib import contextmanager
from itertools import product
from pathlib import Path
from tempfile import TemporaryDirectory

from . import manifest as spec
from . import report, runtime, score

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
        start = time.monotonic_ns()
        process = subprocess.run(
            [binary, *args, *flags],
            env=env,
            input=data,
            check=False,
            stdout=subprocess.PIPE if stage == "asr" else subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=300 + case.get("samples", 0) / 16000,
        )
        elapsed = (time.monotonic_ns() - start) // 1_000_000
        if stage == "asr":
            measured, rows = score.asr(case, spec.parse(process.stdout))
        elif stage == "mt":
            measured, rows = score.mt(case, score.lines(out), native=True, model=mt)
        else:
            measured, rows = score.meeting(case, out, models, arm)
        if process.returncode:
            measured["counts"]["trial_errors"] = 1
        measured["samples"]["process_wall"] = [elapsed]
        return measured, rows
    except subprocess.TimeoutExpired:
        reason = "timeout"
    except INVALID:
        reason = "invalid_output" if process and not process.returncode else "process_failed"
    return {"counts": dict(trial_errors=1, **{reason: 1}), "samples": {}, "checks": {}}, []


def trial_alerts(counts):
    # Use only counters. Clip names and text can identify a recording.
    fields = (
        "trial_errors",
        "replay_errors",
        "dropped",
        "asr_unconfirmed",
        "asr_filtered_tails",
        "asr_withdrawn",
        "uncertain",
        "untranslated",
        "source_repetition_rows",
        "target_repetition_rows",
        "source_draft_repetitions",
        "target_draft_repetitions",
        "source_other_script_displays",
        "target_other_script_displays",
        "source_han_only_rows",
        "target_han_only_rows",
    )
    return {key: counts[key] for key in fields if counts.get(key)}


def replay_alerts(pair):
    return {
        arm: issues
        for arm, measured in zip(("baseline", "candidate"), pair, strict=True)
        if (issues := trial_alerts(measured["counts"]))
    }


@contextmanager
def runner(path, models):
    """One isolated model store, a fresh process and output directory per trial."""
    files = runtime.snapshot(path)
    for model in models.values():
        if model["role"] == "speaker":
            runtime.require_adapter(files, "wespeaker")
        else:
            runtime.require_adapter(files, model["adapter"] if model["role"] == "asr" else model["translator"])
    binary = path.resolve(strict=True)
    adapter_versions = {}
    if any(m.get("lab_adapter") == "cohere2nano" for m in models.values()):
        from .cohere_probe import VERSION, verify_runtime

        adapter_versions["cohere2nano"] = {"sdk": VERSION, "adapter_sha256": verify_runtime(binary)}
    with TemporaryDirectory() as work:
        home = Path(work).resolve()
        env = {k: v for k, v in os.environ.items() if not k.startswith(("CUETHREAD_", "LD_", "DYLD_"))}
        env.update(CUETHREAD_MODEL_HOME=str(home), CUETHREAD_SPEAKER_HOME=str(home / "legacy"))
        if "speaker" in models:
            directory = home / "components/speaker"
            directory.mkdir(parents=True)
            shutil.copyfile(models["speaker"]["path"], directory / models["speaker"]["path"].name)

        def run(stage, case, arm):
            with TemporaryDirectory(dir=home) as scratch:
                return trial(binary, stage, case, models, arm, env, Path(scratch))

        yield run, files, adapter_versions
    spec.verify_models(models)
    if adapter_versions:
        spec.require(verify_runtime(binary) == adapter_versions["cohere2nano"]["adapter_sha256"], "Lab adapter changed")
    spec.require(runtime.snapshot(path) == files, "Runtime changed during the benchmark")


def benchmark(args, plans, models, cases):
    groups = defaultdict(list)
    for index, case in enumerate(cases):
        groups[case["source"], case["target"], case["condition"], case["recognition"]].append(index)
    cards, blind = [], {}
    completed = 0
    show_alerts = args.split == "development" and not args.blind
    sustained = defaultdict(set)
    with runner(args.binary, models) as (run, files, adapter_versions):
        args.out.mkdir(mode=0o700, parents=True)
        for plan, indices in product(plans, groups.values()):
            pairs = []
            matching = 0
            repeats = args.cycles * 2
            for index, i in product(indices, range(repeats)):
                case = cases[index]
                pair, rows = [None, None], [None, None]
                for side in (1, 0) if i % 2 else (0, 1):
                    pair[side], rows[side] = run(plan["stage"], case, plan["arms"][side])
                pairs.append(pair)
                completed += 2
                if args.progress:
                    event = {"stage": plan["stage"], "completed": completed}
                    if show_alerts and plan["stage"] == "meeting" and (alerts := replay_alerts(pair)):
                        event.update(case=index + 1, alerts=alerts)
                    print(json.dumps(event), file=sys.stderr, flush=True)
                if plan["stage"] == "meeting":
                    matching += report.same_sources(*rows)
                    if i == repeats - 1 and all(report.sustained_pair(case, p) for p in pairs[-repeats:]):
                        direction = case["source"] + "-" + case["target"]
                        sustained[plan["candidate"], direction, case["recognition"]].add(case["group"])
                if args.blind and plan["stage"] != "asr" and not any(t["counts"].get("trial_errors") for t in pair):
                    report.add_blind(blind, case, plan, rows)
            card = report.compare(plan, [cases[j] for j in indices], pairs)
            if plan["stage"] == "meeting":
                card["paired"]["matching_source_pairs"] = matching
            cards.append(card)
    for card in cards:
        if card["stage"] == "meeting":
            card["sustained_recordings"] = len(sustained[card["experiment"], card["direction"], card["recognition"]])
    spec.require(spec.digest(args.manifest) == args.manifest_sha, "Manifest changed during the benchmark")
    result = {
        "schema": 2,
        "input_tracks": 1,
        "split": args.split,
        "cycles": args.cycles,
        "order": "ABBA",
        "automatic_checks": "proxies_only",
        "promotion": "manual_only",
        "system": platform.system(),
        "architecture": platform.machine(),
        "binary_sha256": files["executable"],
        "runtime_files": files,
        "runtime_sha256": runtime.fingerprint(files),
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
    if adapter_versions:
        result["lab_adapters"] = adapter_versions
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
            cmd.add_argument(
                "--progress", action="store_true", help="Report pair progress and development replay alerts to stderr"
            )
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
        return benchmark(args, plans, models, cases)
    except spec.Invalid as error:
        print(error, file=sys.stderr)
    except INVALID as error:
        print(f"{type(error).__name__}: check input schema, local files and fresh output directory", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
