"""Prepare one unsigned catalog entry from a reviewed, reproducible holdout."""

import argparse
import json
import sys
from pathlib import Path

from . import report, runtime
from .manifest import EVALUATORS, RESEARCH, WHISPER_VARIANTS, Invalid, digest, load, require, valid_hash
from .matrix import TARGETS, check_comparison, same_target


def entry(data, experiment, evidence):
    require(
        data["schema"] == 2
        and data["split"] == "holdout"
        and data["promotion"] == "manual_only"
        and data["order"] == "ABBA"
        and data["limits"] == report.LIMITS
        and not data.get("lab_adapters")
        and all(valid_hash(v) for v in (data["binary_sha256"], data["manifest_sha256"], evidence)),
        "Expected a reviewed native holdout from the current lab",
    )
    runtime.verify_report(data)
    report.screen(data)
    require(data["experiment_readiness"][experiment]["ready_for_manual_review"], "Incomplete or regressed evidence")
    arch = data["architecture"].lower()
    target = data["system"], "x86_64" if arch == "amd64" else arch
    system = next((s for s, host in TARGETS.items() if host == target), None)
    require(system, "Unsupported evaluation platform")
    cards = report.required_meetings(data, (c for c in data["scorecards"] if c["experiment"] == experiment))
    require(cards and all(same_target(c, system) for c in cards), "Missing or mismatched replay build target")
    # The readiness screen requires the same two profiles in every condition.
    control, trial = (cards[0][k]["profile"] for k in ("baseline", "candidate"))
    name, mt = trial["asr"], trial["mt"]
    require(
        name in WHISPER_VARIANTS
        and control["asr"] in ("wsmall", "turbo")
        and control["mt"] == mt
        and mt in ("hy18q4", "hy18q8")
        and control["policy"] == trial["policy"] == "baseline"
        and all(c["axes"] == ["asr"] for c in cards),
        "Only isolated native Whisper comparisons are supported",
    )
    check_comparison(data, (control["asr"], mt), (name, mt))
    model, variant = RESEARCH[name], WHISPER_VARIANTS[name]
    filename = f"ggml-{variant['checkpoint']}-{variant['precision'].lower()}.bin"
    require(
        model["route"] == "asr"
        and model["adapter"] == "whisper"
        and model["source"] == f"ggerganov/whisper.cpp/{filename}",
        "Wrong checkpoint for the release adapter",
    )
    return {
        "model": name,
        "translator": mt,
        "platform": EVALUATORS[system],
        "evidence_sha256": evidence,
        **{k: model[k] for k in ("revision", "sha256", "size")},
    }


def draft(run, ratings, reviewed, experiment):
    # Neither a manually edited readiness flag nor the original, unreviewed
    # scorecard is sufficient. Recompute the review and match the exact report.
    data = report.review(run, ratings)
    evidence = digest(reviewed)
    row = entry(data, experiment, evidence)
    require(data == load(reviewed) and evidence == digest(reviewed), "Reviewed report does not match")
    return row


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--ratings", type=Path, required=True)
    parser.add_argument("--reviewed", type=Path, required=True)
    parser.add_argument("--experiment", required=True)
    args = parser.parse_args(argv)
    try:
        row = draft(args.run, args.ratings, args.reviewed, args.experiment)
        print(json.dumps({"signed": False, "entry": row}, sort_keys=True))
        return 0
    except Invalid as error:
        print(error, file=sys.stderr)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, IndexError, OverflowError):
        print("Check the original run, ratings, reviewed report and experiment", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
