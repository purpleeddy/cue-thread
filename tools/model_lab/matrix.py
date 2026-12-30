"""Print an offline order of experiments for one target machine. Nothing runs or installs."""

import argparse
import json
import math
import sys
from pathlib import Path

from .manifest import (
    BASE_CATALOG,
    CATALOG,
    EVALUATORS,
    PORTABLE_CATALOG,
    RESEARCH,
    WHISPER_VARIANTS,
    Invalid,
    asr_adapter,
    asr_pins,
    load,
    require,
)
from .report import FAILURES, LIMITS, TIMINGS, TRANSLATIONS, consistent_replay, matched_mt_inputs
from .runtime import require_adapter, verify_report

# Planning floors only: total GiB, usable physical cores, Metal budget GiB.
# A band changes test coverage, never a profile's eligibility or performance.
TARGETS = {"windows": ("Windows", "x86_64"), "linux": ("Linux", "x86_64"), "macos": ("Darwin", "arm64")}
CPU = (
    (0, 1, 0),
    (6, 2, 0),
    (8, 4, 0),
    (9, 4, 0),
    (11, 6, 0),
    (15, 8, 0),
    (17, 10, 0),
    (22, 12, 0),
    (32, 12, 0),
    (48, 16, 0),
)
METAL = (
    (0, 1, 0),
    (3, 1, 3),
    (6, 2, 3),
    (8, 4, 3),
    (12, 4, 5),
    (12, 6, 5),
    (16, 8, 8),
    (24, 8, 8),
    (32, 10, 20),
    (48, 12, 32),
)

# First CPU / Metal band, exact catalog ID, control in the same runtime.
SMALL, TURBO = "wsmall_hy18q4", "turbo_hy18q4"
STEPS = (
    (2, 3, SMALL, None),
    (3, 4, TURBO, SMALL),
    (3, 4, "wsmall_hy18q8", SMALL),
    (4, 2, "light", None),
    (5, 5, "balanced", "light"),
    (None, 6, "qwen06lite_hy18q4", "light"),
    (6, 7, "efficient", "light"),
    (7, 7, "accurate", "efficient"),
    (None, 8, "qwen17lite_hy18q4", "efficient"),
    (9, 9, "advanced", "accurate"),
    (10, 10, "maximum", "advanced"),
)
# Alternative checkpoints are explicit, never chosen by inferred speed or accuracy.
GAPS = (
    ("whispertiny", SMALL, ("whisperbase",)),
    (SMALL, TURBO, tuple(WHISPER_VARIANTS)),
    ("qwen06lite_hy18q4", "light", ("qwen06mlx5", "qwen06mlx6")),
    ("qwen17lite_hy18q4", "efficient", ("qwen17mlx5", "qwen17mlx6")),
    (SMALL, "wsmall_hy18q8", ("hy18i1q6",)),
    ("light", "balanced", ("hy18i1q6",)),
    ("efficient", "accurate", ("hy18i1q6",)),
    ("accurate", "advanced", ("qwen17_hy7iq2",)),
)


def resource_band(system, arch, ram, cores, metal):
    def memory(value):
        return type(value) in (float, int) and 0 < value < 2**34 and math.isfinite(value)

    require(system in TARGETS and TARGETS[system][1] == arch, "Unsupported target system or architecture")
    require(memory(ram) and type(cores) is int and 0 < cores < 2**32, "Invalid total RAM or core count")
    if system == "macos":
        require(memory(metal) and metal <= ram, "Expected a positive Metal budget within shared RAM")
    else:
        require(metal is None, "Metal budget applies to Apple Silicon only")
    floors = METAL if system == "macos" else CPU
    return sum(ram >= r and cores >= c and (metal or 0) >= m for r, c, m in floors)


def profiles(system):
    overlay = PORTABLE_CATALOG if system != "macos" else {}
    substitutions = overlay.get("recognizers", {})
    return {
        p["id"]: (substitutions.get(p["qwen"], p)["qwen"], p["hy"])
        for p in BASE_CATALOG["profiles"]
        if p.get("access") != "experimental" and p["qwen"] not in overlay.get("exclude_recognizers", ())
    }


def timing_ok(arm, axis, source):
    counts = arm["counts"]
    ratio = arm["rates"]["asr_compute_rtf"]
    turns = counts.get("reference_turns")
    if (
        any(counts.get(k) for k in FAILURES)
        or not turns
        or any(
            counts.get(k) != turns
            for k in ("covered_turns", "language_labeled_turns", source + "_reference_turns", "translation_turns")
        )
        or counts.get("verified_target_rows") != counts["rows"]
        or counts["rows"] < turns
        or arm["rates"]["turn_coverage"] != 1
    ):
        return None
    ok = ratio < LIMITS["asr_rtf_under"]
    if axis == "mt" and not ok:
        return None
    for key, limit in TIMINGS.items():
        value = arm["latency_ms"][key]["p95_ms"]
        within = value <= LIMITS[limit] if key == "first_source" else value < LIMITS[limit]
        if axis == "mt" and key == "first_source" and not within:
            # A recognizer already over budget cannot isolate an MT gap.
            return None
        ok = ok and within
    return ok


def check_pins(models, pair):
    for role, model in zip(("asr", "mt"), pair, strict=True):
        actual = models[model]
        pins = (
            sorted(f["sha256"] for f in CATALOG[model]["files"])
            if model in CATALOG
            else sorted(asr_pins(RESEARCH[model]).values())
        )
        translator = RESEARCH.get(model, {}).get("translator", "hy")
        require(
            actual["role"] == role
            and actual["sha256"] == pins
            and (role != "mt" or actual["translator"] == translator),
            "Report uses different model pins",
        )


def check_comparison(data, first, second):
    """Verify the files used by these two arms, independent of other experiments."""
    models = data["models"]
    adapters = set()
    for pair in (first, second):
        check_pins(models, pair)
        for name in pair:
            part = CATALOG[name] if name in CATALOG else RESEARCH[name]
            adapters.add(part["adapter"] if "adapter" in part else part["translator"])
    if "speaker" in models:
        speaker = models["speaker"]
        require(
            speaker["role"] == "speaker"
            and speaker["sha256"] == sorted(f["sha256"] for f in CATALOG["speaker"]["files"]),
            "Unrecognized speaker model",
        )
        adapters.add(CATALOG["speaker"]["adapter"])
    for adapter in sorted(adapters):
        require_adapter(data["runtime_files"], adapter, data["system"])


def same_target(card, system):
    # The Python launcher and the executable can have different build targets.
    expected = "evaluator_" + EVALUATORS[system].replace("-", "_")
    for arm in (card["baseline"], card["candidate"]):
        recorded = {key: n for key, n in arm["counts"].items() if key.startswith("evaluator_")}
        if not arm["trials"] or recorded != {expected: arm["trials"]}:
            return False
    return True


def meeting_route(system):
    # Plan optional checkpoints from the recognition mode the desktop actually uses.
    return ("auto", TRANSLATIONS) if system == "macos" else ("en", ("en-ko",))


def observed_gaps(data, system, pairs):
    """Use only within-card observations. The operator confirms the same physical PC."""
    target, arch = TARGETS[system]
    machine = data["architecture"].lower()
    require(
        data["schema"] == 2
        and data["split"] == "development"
        and data["order"] == "ABBA"
        and data["input_tracks"] == 1
        and data["system"] == target
        and ("x86_64" if machine == "amd64" else machine) == arch,
        "Expected a development meeting report from this target",
    )
    ids = {pair: name for name, pair in pairs.items()}
    brackets = {frozenset((a, b)) for a, b, _ in GAPS}
    recognition, directions = meeting_route(system)
    found = set()
    for card in data["scorecards"]:
        if (
            card["stage"] != "meeting"
            or card["recognition"] != recognition
            or card["direction"] not in directions
            or card["axes"] not in (["asr"], ["mt"])
            or not 2 <= card.get("recording_groups", 0) <= card["cases"]
            or card.get("distinct_references", 0) < 2
        ):
            continue
        left, right = card["baseline"], card["candidate"]
        if any(arm["profile"].get("policy") != "baseline" for arm in (left, right)):
            continue
        names = [ids.get((arm["profile"]["asr"], arm["profile"]["mt"])) for arm in (left, right)]
        if frozenset(names) not in brackets:
            continue
        first, second = (pairs[name] for name in names)
        axis = "asr" if first[1] == second[1] else "mt"
        if card["axes"] != [axis] or not consistent_replay(card, data["cycles"]) or not same_target(card, system):
            continue
        check_comparison(data, first, second)
        source = card["direction"][:2]
        timings = timing_ok(left, axis, source), timing_ok(right, axis, source)
        if timings not in ((True, False), (False, True)):
            continue
        # Compare the quality proxies on exactly the same inputs.
        fast, slow = (left, right) if timings[0] else (right, left)
        key = "wer" if source == "en" else "cer"
        paired = card["paired"]
        quality = paired["quality"][key]
        if axis == "asr":
            gains, losses = quality["improvements"], quality["regressions"]
            improved = fast["rates"][key] > slow["rates"][key]
        else:
            if not matched_mt_inputs(card):
                continue  # A recognition change would confound the MT comparison.
            gains, losses = paired["check_gains"], paired["check_losses"]
            fast_hits, slow_hits = [
                sum(v["hits"] for k, v in arm["checks"].items() if k.endswith("/aligned")) for arm in (fast, slow)
            ]
            improved = slow_hits > fast_hits
        if not timings[0]:
            gains, losses = losses, gains
        if improved and type(gains) is int and gains > 0 and losses == 0:
            found.add(frozenset(names))
    return found


def plan(system, arch, ram, cores, metal=None, reports=()):
    band = resource_band(system, arch, ram, cores, metal)
    catalog = profiles(system)
    native, research_asr, research_mt = [], [], []
    anchors, seen = {}, set()

    def include(name, control, *, reason="anchor"):
        candidate = RESEARCH.get(name, {})
        if name in catalog:
            pair = catalog[name]
            runtime = CATALOG[pair[0]]["adapter"]
            destination = native
        elif candidate.get("route") == "mt":
            require(candidate.get("translator") in ("hy", "hyi1"), "An MT probe must keep the Hy translation adapter")
            pair = anchors[control][0], name
            runtime = CATALOG[pair[0]]["adapter"]
            destination = research_mt
        else:
            if candidate.get("route") != "asr" or candidate.get("english_only"):
                return
            runtime = candidate.get("adapter")
            require(runtime in ("qwen_mlx", "whisper"), "Unknown comparison adapter")
            asr_adapter(asr_pins(candidate), runtime)
            require(runtime != "qwen_mlx" or system == "macos", "MLX requires Apple Silicon")
            pair = name, anchors[control][1]
            destination = research_asr
        if pair in seen:
            return
        axis = None
        if control:
            base = anchors[control]
            require(
                CATALOG[base[0]]["adapter"] == runtime and ((pair[0] == base[0]) != (pair[1] == base[1])),
                "Comparison must change one component within a runtime",
            )
            axis = "asr" if base[0] != pair[0] else "mt"
        seen.add(pair)
        if reason == "anchor":
            anchors[name] = pair
        destination.append(
            {
                "profile": name if name in catalog else None,
                "asr": pair[0],
                "mt": pair[1],
                "runtime": runtime,
                "against": control,
                "axis": axis,
                "reason": reason,
            }
        )

    column = int(system == "macos")
    steps = [step for step in STEPS if step[column] and band >= step[column]]
    require(all(step[2] in catalog for step in steps), "Missing native comparison profile")
    # Give larger machines the Qwen experiments first while preserving the
    # dependency order inside each runtime.
    steps.sort(key=lambda step: step[column])
    if band >= 8:
        steps.sort(key=lambda step: CATALOG[catalog[step[2]][0]]["adapter"] == "whisper")
    for _, _, name, control in steps:
        include(name, control)
    if SMALL in anchors:
        include("whispertiny", SMALL)
    gaps = set()
    build = None
    for data in reports:
        measured = verify_report(data)
        require(build is None or build == measured, "Reports use different inference runtimes")
        build = measured
        gaps.update(observed_gaps(data, system, anchors))
    for low, high, probes in GAPS:
        if frozenset((low, high)) in gaps:
            for probe in probes:
                include(probe, high if low not in catalog else low, reason="paired_development_gap")
    recognition, directions = meeting_route(system)
    return {
        "planning_only": True,
        "target": {"system": system, "arch": arch, "ram_gib": ram, "cores": cores, "metal_gib": metal},
        "meeting": {"recognition": recognition, "directions": list(directions)},
        "resource_band": band,
        "native": native,
        "research_asr": research_asr,
        "research_mt": research_mt,
        "isolated_onnx_cpu": [name for name, entry in RESEARCH.items() if entry["route"] == "onnx"],
        "isolated_gguf_mt": [name for name, entry in RESEARCH.items() if entry["route"] == "mt"],
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--system", choices=TARGETS, required=True)
    parser.add_argument("--arch", choices=("x86_64", "arm64"), required=True)
    parser.add_argument("--ram-gib", type=float, required=True)
    parser.add_argument("--cores", type=int, required=True, help="Usable physical cores")
    parser.add_argument("--metal-gib", type=float)
    parser.add_argument(
        "--same-pc-report", action="append", type=Path, default=[], help="Paired development report.json"
    )
    args = parser.parse_args(argv)
    try:
        result = plan(
            args.system,
            args.arch,
            args.ram_gib,
            args.cores,
            args.metal_gib,
            (load(path) for path in args.same_pc_report),
        )
        print(json.dumps(result, indent=2, allow_nan=False))
        return 0
    except Invalid as error:
        print(error, file=sys.stderr)
    except (OSError, ValueError, KeyError, AttributeError, TypeError):
        print("Check the local reports and catalog", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
