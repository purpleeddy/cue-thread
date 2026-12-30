"""Reproduce one fixed comparison in the model picker. Never edit the catalog."""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from . import clips, manifest, runtime, score
from .__main__ import INVALID, trial
from .manifest import require

# A new recording, transcript or acceptance rule needs its own comparison set.
SPEECH = "d676a701aa89c6c6de4b00c89fa0bdd3ce35b3a9325fcbbe3ce6697aece9d516"
SPEECH_EN = "282b375fb9ffc5762f0139ff3736522a39a537147dec5a801d965405d9dda199"
MEETING = "df096d3dfbe643366d012212f1392ff5b611b8d9311c98c791fa048ae7013a3b"


def digest(fields):
    return hashlib.sha256(json.dumps(fields, ensure_ascii=False, separators=(",", ":")).encode()).hexdigest()


def artifact_digest(part):
    files = sorted((f["path"], f["size"], f["sha256"]) for f in part["files"])
    return digest([part["adapter"], part.get("checkpoint"), files])


def english_cases(cases):
    # Validate the full input before filtering so extra or reordered clips cannot disappear.
    rows = list(cases)
    require(
        clips.corpus_digest(rows) in (SPEECH, SPEECH_EN),
        "Expected the full reference or its English clips in reference order",
    )
    return [row for row in rows if row["source"] == "en"]


def speech(binary, path, inputs, *, fixed_english=False):
    outputs = {}
    cases = clips.clips(inputs)
    recognition = "en" if fixed_english else "auto"
    if fixed_english:
        cases = english_cases(cases)

    def transcribe(lang, batch):
        # A CPU-only Whisper run can take minutes on short clips. Only extend
        # the watchdog for the fixed reference. The worker measures its own time.
        timeout_floor = 90 * len(batch) if fixed_english else 0
        for result in clips.native(binary, path, lang, batch, recognition=recognition, timeout_floor=timeout_floor):
            row = clips.Transcript(*result)
            outputs.setdefault(lang, []).append(row.text)
            yield row

    report = clips.summarize(cases, transcribe, batch_size=10, recognition=recognition)
    expected = SPEECH_EN if fixed_english else SPEECH
    require(report["corpus"] == expected, "Expected speech recordings in reference order")
    for lang, values in outputs.items():
        report["scores"][lang]["output_sha256"] = digest(values)
    return report["scores"], not clips.incomplete(report)


def fixtures():
    rows = {}
    for source, filename in (("en", "meeting.json"), ("ko", "meeting-en.json")):
        cases = manifest.load(manifest.ROOT / "tests/fixtures" / filename)
        rows[source] = [case for case in cases if not case.get("context")]
    fields = [[[r["text"], r["expect"], r.get("reject")] for r in cases] for cases in rows.values()]
    require(digest(fields) == MEETING, "The meeting-en-ko-v1 sentences or checks have changed")
    return rows


def passed(check, row):
    text = row["target_text"]
    return bool(
        row["status"] == "final"
        and "\ufffd" not in text
        and re.search(check["expect"], text)
        and not (check.get("reject") and re.search(check["reject"], text))
    )


def translation(binary, name, model):
    scores = {}
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CUETHREAD_", "DYLD_", "LD_"))}
    for source, checks in fixtures().items():
        # A one-minute gap clears translation context between independent fixtures.
        turns = [{"text": r["text"], "start_ms": i * 60000, "end_ms": i * 60000 + 3500} for i, r in enumerate(checks)]
        case = {"source": source, "target": "ko" if source == "en" else "en", "turns": turns, "checks": []}
        with TemporaryDirectory() as temp:
            home = Path(temp)
            env.update(CUETHREAD_MODEL_HOME=str(home / "models"), CUETHREAD_SPEAKER_HOME=str(home / "legacy"))
            result, rows = trial(binary, "mt", case, {name: model}, {"mt": name}, env, home)
        counts = result["counts"]
        require(not counts.get("trial_errors"), "Invalid or incomplete translation run")
        scores[source] = {
            "n": len(checks),
            "matches": sum(passed(c, r) for c, r in zip(checks, rows, strict=True)),
            "output_sha256": digest([[r["target_text"], r["status"]] for r in rows]),
            "untranslated": counts["untranslated"],
            "replacement_chars": counts["replacement_chars"],
            "reviews": counts["uncertain"],
            "latency_ms": score.distribution(result["samples"]["translation"]),
        }
    return scores, not any(row["untranslated"] or row["replacement_chars"] for row in scores.values())


def measure(args):
    part = manifest.CATALOG[args.name]
    model = manifest.model(args.name, args.component.absolute(), Path.cwd())
    role = model["role"]
    fixed_english = getattr(args, "fixed_english", False)
    require(role in ("asr", "mt") and bool(args.clips) == (role == "asr"), "Only ASR requires --clips")
    require(not fixed_english or role == "asr", "--fixed-english requires ASR")
    require(args.environment.strip() and args.environment.isprintable(), "Specify the measurement hardware")
    files = runtime.snapshot(args.binary)
    runtime.require_adapter(files, part["adapter"])
    binary = args.binary.resolve(strict=True)
    manifest.verify_models({args.name: model})
    if role == "asr":
        scores, complete = speech(binary, model["path"], args.clips, fixed_english=fixed_english)
        reference, corpus = ("speech-en-fixed-v1", SPEECH_EN) if fixed_english else ("speech-en-ko-v1", SPEECH)
        field = "error_percent"
    else:
        scores, complete = translation(binary, args.name, model)
        reference, corpus, field = "meeting-en-ko-v1", MEETING, "matches"
    manifest.verify_models({args.name: model})
    require(runtime.snapshot(args.binary) == files, "Runtime changed during measurement")
    result = {
        "component": args.name,
        "binary_sha256": files["executable"],
        "runtime_files": files,
        "runtime_sha256": runtime.fingerprint(files),
        "corpus": corpus,
        "scores": scores,
        "release": False,
    }
    if complete:
        languages = ("en",) if fixed_english else ("en", "ko")
        result["benchmark"] = {
            "metric": role,
            "values": [scores[lang][field] for lang in languages],
            "totals": [scores[lang]["n"] for lang in languages],
            "environment": args.environment.strip(),
            "reference": reference,
            "artifact_sha256": artifact_digest(part),
            "runtime_sha256": result["runtime_sha256"],
        }
    return result


def repeat_status(first, second):
    if "benchmark" not in first or "benchmark" not in second:
        return "incomplete"
    if any(first[k] != second[k] for k in ("component", "corpus", "runtime_sha256")):
        return "setup_changed"
    if first["benchmark"] != second["benchmark"]:
        return "score_changed"
    languages = {"en"} if first["benchmark"]["reference"] == "speech-en-fixed-v1" else {"en", "ko"}
    if any(run["scores"].keys() != languages for run in (first, second)):
        return "incomplete"
    for lang in languages:
        a, b = (run["scores"][lang]["output_sha256"] for run in (first, second))
        if not manifest.valid_hash(a) or a != b:
            return "output_changed"
    return "verified"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("name", choices=sorted(manifest.CATALOG.keys() - {"speaker"}))
    parser.add_argument("component", type=Path, help="Installed ASR directory or GGUF file")
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--environment", required=True, help="Hardware label, e.g. Apple M4 Pro")
    parser.add_argument("--clips", type=Path, help="Ordered speech reference clips (ASR only)")
    parser.add_argument(
        "--fixed-english",
        action="store_true",
        help="Fix ASR to English with Korean target. Supply the full reference or its 120 English clips",
    )
    parser.add_argument("--repeat", action="store_true", help="Require two complete runs with identical outputs")
    try:
        args = parser.parse_args(argv)
        result = measure(args)
        if args.repeat:
            second = measure(args)
            status = repeat_status(result, second)
            if status != "verified":
                result.pop("benchmark", None)
            result["repeat"] = {
                "status": status,
                "scores": second["scores"],
                "runtime_sha256": second["runtime_sha256"],
            }
    except manifest.Invalid as error:
        print(error, file=sys.stderr)
        return 2
    except subprocess.TimeoutExpired as error:
        print(f"Reference worker timed out after {error.timeout:.0f} seconds.", file=sys.stderr)
        return 2
    except subprocess.CalledProcessError as error:
        print(f"Reference worker exited with status {error.returncode}. No score recorded.", file=sys.stderr)
        return 2
    except (*INVALID, subprocess.SubprocessError):
        print("Check the local binary, component and reference inputs.", file=sys.stderr)
        return 2
    print(json.dumps(result, ensure_ascii=False, allow_nan=False))
    return int("benchmark" not in result)


if __name__ == "__main__":
    raise SystemExit(main())
