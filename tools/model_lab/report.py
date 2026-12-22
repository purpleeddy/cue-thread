"""Pooled metrics and within-pair regressions. Never change product defaults."""

import hashlib
import json
import secrets
import unicodedata
from collections import Counter, defaultdict

from .manifest import digest, load, require
from .score import distribution, overlap

LIMITS = {
    "first_source_p95_max_ms": 1500,
    "first_target_p95_under_ms": 3600,
    "stable_from_voice_p95_under_ms": 1600,
    "asr_rtf_under": 0.8,
    "sustained_minutes": 30,
    "sustained_recordings_per_direction": 3,
    "reviewed_per_direction": 300,
    "critical_per_direction": 100,
}
FAILURES = (
    "trial_errors",
    "empty_trials",
    "empty_source",
    "replacement_chars",
    "candidate_replacement_chars",
    "dropped",
    "audio_overwrites",
    "unavailable_reads",
    "unavailable_samples",
    "pending_translations",
    "pending_speakers",
    "missing_speaker_model",
    "missing_speaker_labels",
    "speaker_failures",
    "translation_errors",
    "replay_errors",
    "incomplete_audio",
    "backlog_increases",
    "untranslated",
    "pending",
)


def ratio(a, b):
    return a / b if b else None


def sustained_pair(case, pair):
    """Require a complete paired replay with queue observations at both ends."""
    failures = (*FAILURES, "uncertain", "missing_reference_turns", "unreferenced_trials")
    return case["samples"] >= LIMITS["sustained_minutes"] * 60 * 16000 and all(
        counts.get("rows")
        and counts.get("backlog_trials")
        and counts.get("reference_turns")
        and counts.get("covered_turns") == counts["reference_turns"]
        and not any(counts.get(k) for k in failures)
        for counts in (t["counts"] for t in pair)
    )


def pooled(profile, trials):
    counts, samples, checks = Counter(), defaultdict(list), defaultdict(Counter)
    for trial in trials:
        counts.update(trial["counts"])
        counts["empty_trials"] += int(not trial["counts"].get("rows"))
        for key, values in trial["samples"].items():
            samples[key].extend(values)
        for key, ok in trial["checks"].items():
            checks[key.rsplit("/", 1)[0]].update(hits=int(ok), total=1)
    rates = {
        "coverage": ratio(counts["final"], counts["rows"]),
        "turn_coverage": ratio(counts["covered_turns"], counts["reference_turns"]),
        "wer": ratio(counts["wer_edits"], counts["wer_units"]),
        "cer": ratio(counts["cer_edits"], counts["cer_units"]),
        "der": ratio(
            counts["missed_ms"] + counts["confusion_ms"] + counts["false_alarm_ms"], counts["reference_speaker_ms"]
        ),
        "target_revisions_per_row": ratio(counts["target_revisions"], counts["rows"]),
    }
    if "elapsed_ms" in counts:
        rates["asr_rtf"] = ratio(counts["elapsed_ms"] * 16, counts["audio_samples"])
    if "asr_decode_us" in counts:
        rates["asr_compute_rtf"] = ratio(counts["asr_decode_us"] * 16, counts["audio_samples"] * 1000)
    return {
        "profile": profile,
        "trials": len(trials),
        "counts": dict(counts),
        "rates": rates,
        "checks": dict(checks),
        "latency_ms": {k: distribution(v) for k, v in samples.items()},
    }


def compare(plan, cases, pairs):
    a, b = [pooled(profile, [pair[i] for pair in pairs]) for i, profile in enumerate(plan["arms"])]
    metrics = a["latency_ms"].keys() | b["latency_ms"].keys()
    deltas = {}
    for key in sorted(metrics):
        changes = []
        for left, right in pairs:
            x, y = [distribution(r["samples"].get(key, []))["p50_ms"] for r in (left, right)]
            changes.append(y - x if x is not None and y is not None else None)
        deltas[key] = distribution(changes)
    compared = losses = gains = 0
    for old, new in pairs:
        if old["counts"].get("trial_errors") or new["counts"].get("trial_errors"):
            continue
        for key in old["checks"].keys() & new["checks"].keys():
            before, after = old["checks"][key], new["checks"][key]
            compared += 1
            losses += before and not after
            gains += after and not before
    case = cases[0]
    return {
        "stage": plan["stage"],
        "experiment": plan["candidate"],
        "axes": plan["axes"],
        "direction": case["source"] + "-" + case["target"],
        "recognition": case["recognition"],
        "condition": case["condition"],
        "cases": len(cases),
        "baseline": a,
        "candidate": b,
        "paired": {
            "pairs": len(pairs),
            "check_comparisons": compared,
            "check_losses": losses if compared else None,
            "check_gains": gains if compared else None,
            "median_deltas_ms": deltas,
        },
    }


def blockers(card):
    stage, a, b = card["stage"], card["baseline"], card["candidate"]
    counts = Counter(b["counts"])
    issues = [key for key in FAILURES if counts[key]]
    if any(a["counts"].get(k) for k in FAILURES):
        issues.append("invalid_baseline")
    if card["paired"]["check_losses"] is None or not a["checks"] or not b["checks"]:
        issues.append("no_checks")
    elif card["paired"]["check_losses"]:
        issues.append("check_regression")
    if card["direction"] in ("en-en", "ko-ko"):
        issues.append("passthrough_only")
    if counts["exact_passthrough"] != counts["passthrough"]:
        issues.append("changed_passthrough")
    if counts["uncertain"]:
        issues.append("uncertain")
    for key in ("wer", "cer", "der"):
        x, y = a["rates"][key], b["rates"][key]
        if x is not None and (y is None or y > x):
            issues.append(key + "_regression")
    if stage != "mt":
        x, y = a["rates"]["turn_coverage"], b["rates"]["turn_coverage"]
        if counts["unreferenced_trials"] or y is None or not (counts["wer_units"] or counts["cer_units"]):
            issues.append("no_asr_reference")
        if counts["missing_reference_turns"] or (y is not None and y < 1):
            issues.append("missing_reference_turns")
        if x is not None and (y is None or y < x):
            issues.append("turn_coverage_regression")
    if stage == "asr" and (b["rates"].get("asr_rtf") is None or b["rates"]["asr_rtf"] >= LIMITS["asr_rtf_under"]):
        issues.append("asr_rtf")
    if stage == "meeting":
        if card.get("sustained_recordings", 0) < LIMITS["sustained_recordings_per_direction"]:
            issues.append("insufficient_sustained_recordings")
        if not counts["backlog_trials"]:
            issues.append("no_backlog_window")
        if b["rates"].get("asr_compute_rtf", 1) >= LIMITS["asr_rtf_under"]:
            issues.append("asr_compute_rtf")
        for metric, limit in (
            ("first_source", "first_source_p95_max_ms"),
            ("first_target", "first_target_p95_under_ms"),
            ("stable_from_voice", "stable_from_voice_p95_under_ms"),
        ):
            latency = b["latency_ms"].get(metric, {})
            p95 = latency.get("p95_ms")
            if p95 is None or (p95 > LIMITS[limit] if metric == "first_source" else p95 >= LIMITS[limit]):
                issues.append(metric)
            if latency.get("missing"):
                issues.append(metric + "_missing")
    return issues


def screen(report):
    for card in report["scorecards"]:
        issues = blockers(card)
        if report["split"] != "holdout":
            issues.append("not_holdout")
        if card["stage"] != "meeting":
            issues.append("isolated_stage")
        reviews = card.get("direction_review", {})
        reviewed = reviews.get("reviewed", 0)
        comparisons = reviews.get("comparisons", reviewed)
        if (
            not reviewed
            or comparisons < reviewed
            or sum(reviews.get(k, 0) for k in ("wins", "losses", "ties")) != comparisons
        ):
            issues.append("semantics_unassessed")
        if reviews.get("losses", 0) > reviews.get("wins", 0):
            issues.append("blind_review_regression")
        if reviewed < LIMITS["reviewed_per_direction"]:
            issues.append("insufficient_reviews")
        if reviews.get("critical", 0) < LIMITS["critical_per_direction"]:
            issues.append("insufficient_critical_reviews")
        if reviews.get("new_critical_errors"):
            issues.append("new_critical_errors")
        card["eligibility"] = {"blockers": issues, "ready_for_manual_review": not issues}


def normalized_reference(text):
    return " ".join(unicodedata.normalize("NFKC", text).casefold().split())


def add_blind(blind, case, plan, pair):
    """Sample each distinct pair of outputs for a reference, before randomizing sides."""
    for turn in case["turns"]:
        direction = case["source"] + "-" + case["target"]
        options = [
            [{"source": r["source_text"], "target": r["target_text"]} for r in rows if overlap(turn, r)]
            for rows in pair
        ]
        identity = (
            plan["candidate"],
            plan["stage"],
            direction,
            normalized_reference(turn["text"]),
            tuple(tuple((r["source"], r["target"]) for r in option) for option in options),
        )
        if identity in blind:
            blind[identity][1]["critical"] |= turn.get("critical") is True
            continue
        side = secrets.randbelow(2)
        key = {
            "experiment": plan["candidate"],
            "stage": plan["stage"],
            "direction": direction,
            "critical": turn.get("critical") is True,
            "candidate": ("left", "right")[side],
        }
        task = {
            "id": secrets.token_hex(12),
            "direction": direction,
            "reference": turn["text"],
            "left": options[1 - side],
            "right": options[side],
            "winner": None,
            "left_critical": None,
            "right_critical": None,
        }
        key["task_sha256"] = task_digest(task)
        blind[identity] = (task, key)


def task_digest(task):
    # Reviewers may reorder items and fill in the three answers only.
    fields = [task[name] for name in ("id", "direction", "reference", "left", "right")]
    return hashlib.sha256(json.dumps(fields, sort_keys=True).encode()).hexdigest()


def review(directory, ratings):
    key = load(directory / "private-key.json")
    require(key["report_sha256"] == digest(directory / "report.json"), "Unmatched review key")
    require(key.get("sampling") == "distinct_outputs", "Older review sample needs a fresh blind export")
    report, marks = load(directory / "report.json"), load(ratings)
    require(
        marks and len(marks) == len({r["id"] for r in marks}) and {r["id"] for r in marks} == set(key["items"]),
        "Incomplete or duplicate reviews",
    )
    groups = defaultdict(Counter)
    references = defaultdict(dict)
    for mark in marks:
        answer = key["items"][mark["id"]]
        require(answer.get("task_sha256") == task_digest(mark), "Review text or side assignment changed")
        require(
            mark["winner"] in ("left", "right", "tie")
            and all(type(mark[s + "_critical"]) is bool for s in ("left", "right")),
            "Every item needs a winner and critical error flags",
        )
        group = answer["experiment"], answer["stage"], answer["direction"]
        stats = groups[group]
        reference = normalized_reference(mark["reference"])
        references[group][reference] = references[group].get(reference, False) or answer["critical"]
        side = answer["candidate"]
        other = "left" if side == "right" else "right"
        stats.update(
            comparisons=1,
            wins=int(mark["winner"] == side),
            losses=int(mark["winner"] == other),
            ties=int(mark["winner"] == "tie"),
            new_critical_errors=int(mark[side + "_critical"] and not mark[other + "_critical"]),
        )
    for card in report["scorecards"]:
        group = card["experiment"], card["stage"], card["direction"]
        unique = references[group]
        card["direction_review"] = dict(groups[group], reviewed=len(unique), critical=sum(unique.values()))
    return report


def write(directory, report, blind=None):
    screen(report)

    def save(name, data):
        with (directory / name).open("x", encoding="utf-8") as stream:
            json.dump(data, stream, ensure_ascii=False, allow_nan=False, indent=2, sort_keys=True)
            stream.write("\n")

    save("report.json", report)
    if blind:
        tasks = list(blind.values())
        secrets.SystemRandom().shuffle(tasks)
        save(
            "private-key.json",
            {
                "report_sha256": digest(directory / "report.json"),
                "sampling": "distinct_outputs",
                "items": {t["id"]: k for t, k in tasks},
            },
        )
        save("blind.json", [task for task, _ in tasks])
    platform = report["system"] + " " + report["architecture"]
    lines = [
        "# Model lab",
        "",
        "Automatic checks are proxies. Only a human can approve a change.",
        "",
        f"Split `{report['split']}` · {report['cycles']} ABBA cycle(s) · {platform}",
        "",
    ]
    for card in report["scorecards"]:
        lines.append(
            "## " + " / ".join(card[k] for k in ("stage", "experiment", "direction", "condition", "recognition"))
        )
        lines.extend(["", "| Metric | Baseline | Candidate |", "|---|---:|---:|"])
        sides = []
        for arm in (card["baseline"], card["candidate"]):
            values = {"Profile": " / ".join(arm["profile"].values()), "Trials": arm["trials"]}
            values.update({k: f"{v:.4f}" for k, v in arm["rates"].items() if v is not None})
            values.update({k: f"{v['hits']}/{v['total']}" for k, v in arm["checks"].items()})
            for k, v in arm["latency_ms"].items():
                quantiles = f"{v['p50_ms']} / {v['p95_ms']}" if v["count"] else "—"
                values[f"{k} P50 / P95 (ms)"] = f"{quantiles} (n={v['count']}, missing={v['missing']})"
            values.update(arm["counts"])
            sides.append(values)
        a, b = sides
        for name in dict.fromkeys([*a, *b]):
            lines.append(f"| {name} | {a.get(name, '—')} | {b.get(name, '—')} |")
        paired = card["paired"]
        checks = (
            "No checks."
            if "no_checks" in card["eligibility"]["blockers"]
            else (f"Checks lost {paired['check_losses']}, gained {paired['check_gains']}.")
        )
        lines.extend(["", f"{paired['pairs']} pairs. {checks}"])
        if "sustained_recordings" in card:
            lines.append(f"Sustained recordings per direction · {card['sustained_recordings']}")
        if "direction_review" in card:
            lines.append(
                "Blind reviews per direction · " + ", ".join(f"{k} {v}" for k, v in card["direction_review"].items())
            )
        issues = card["eligibility"]["blockers"]
        if "semantics_unassessed" in issues:
            lines.append("Semantic quality is unassessed. Promotion is withheld.")
        state = "Manual review blockers · " + ", ".join(issues) if issues else "Ready for manual review."
        lines.extend(["", state, ""])
    (directory / "report.md").write_text("\n".join(lines), encoding="utf-8")
