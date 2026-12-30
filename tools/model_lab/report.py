"""Pooled metrics and within-pair regressions. Never change product defaults."""

import hashlib
import json
import secrets
import unicodedata
from collections import Counter, defaultdict

from .manifest import digest, expectation, load, require, valid_hash
from .score import distribution, has_script, overlap

LIMITS = {
    "first_source_p95_max_ms": 1500,
    "first_target_p95_under_ms": 3600,
    "stable_from_voice_p95_under_ms": 1600,
    "asr_rtf_under": 0.8,
    "sustained_minutes": 30,
    "sustained_recordings_per_direction": 3,
    "reviewed_per_direction": 300,
    "critical_per_direction": 100,
    "term_attribution_version": 1,
}
TIMINGS = {
    "first_source": "first_source_p95_max_ms",
    "first_target": "first_target_p95_under_ms",
    "stable_from_voice": "stable_from_voice_p95_under_ms",
}
# Stage timings are diagnostic. A passthrough can display without a dispatch.
MEETING_TIMINGS = (
    *TIMINGS,
    "first_asr",
    "first_candidate",
    "first_dispatch",
    "eligible_wait",
    "dispatch_to_result",
    "first_translated",
    "first_sustained_translation",
)
QUALITY = {
    "wer": ("wer_units", ("wer_edits",)),
    "cer": ("cer_units", ("cer_edits",)),
    "code_switch_cer": ("code_switch_cer_units", ("code_switch_cer_edits",)),
    "der": ("reference_speaker_ms", ("missed_ms", "confusion_ms", "false_alarm_ms")),
}
TRANSLATIONS = ("en-ko", "ko-en")
PASSTHROUGH = ("en-en", "ko-ko")
MIXED = ("mixed-en", "mixed-ko")
FAILURES = (
    "trial_errors",
    "uncontrolled_experiments",
    "empty_trials",
    "empty_source",
    "replacement_chars",
    "candidate_replacement_chars",
    "source_repetition_rows",
    "target_repetition_rows",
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
    "missing_backlog_window",
    "missing_asr_compute",
    "ambiguous_caption_rows",
    "unmatched_caption_rows",
    "term_source_missing",
    "term_source_incomplete",
    "target_check_failures",
    "unassessed_target_rows",
    "untranslated",
    "pending",
)


def ratio(a, b):
    return a / b if b else None


def sustained_pair(case, pair):
    """Require a complete paired replay with timed speech and queues at both ends."""
    failures = (*FAILURES, "uncertain", "missing_reference_turns", "unreferenced_trials")
    return case["samples"] >= LIMITS["sustained_minutes"] * 60 * 16000 and all(
        counts.get("rows")
        and counts.get("backlog_trials")
        and counts.get("timed_endpoint_trials")
        and counts.get("reference_turns")
        and counts.get("covered_turns") == counts["reference_turns"]
        and counts.get("passthrough") == counts.get("exact_passthrough")
        and not any(counts.get(k) for k in failures)
        for counts in (t["counts"] for t in pair)
    )


def same_sources(left, right):
    """Compare what was translated before discarding the text of both replays."""
    return (
        bool(left)
        and len(left) == len(right)
        and all(
            a["source_text"] and all(a[k] == b[k] for k in ("start_ms", "end_ms", "source_text"))
            for a, b in zip(left, right, strict=True)
        )
    )


def matched_mt_inputs(card):
    """An isolated translator comparison needs identical source rows in every pair."""
    paired = card["paired"]
    matched = paired.get("matching_source_pairs")
    return (
        type(matched) is int
        and 0 < matched == paired["pairs"]
        and card["baseline"]["counts"].get("rows") == card["candidate"]["counts"].get("rows")
        and all(
            evidence.get("improvements") == evidence.get("regressions") == 0
            for metric, evidence in paired.get("quality", {}).items()
            if metric != "der"
        )
    )


def pooled_rates(counts):
    rates = {
        "coverage": ratio(counts["final"], counts["rows"]),
        "turn_coverage": ratio(counts["covered_turns"], counts["reference_turns"]),
        "target_revisions_per_row": ratio(counts["target_revisions"], counts["rows"]),
    }
    for key, (units, errors) in QUALITY.items():
        rates[key] = ratio(sum(counts[k] for k in errors), counts[units])
    if "elapsed_ms" in counts:
        rates["asr_rtf"] = ratio(counts["elapsed_ms"] * 16, counts["audio_samples"])
    if "asr_decode_us" in counts:
        rates["asr_compute_rtf"] = ratio(counts["asr_decode_us"] * 16, counts["audio_samples"] * 1000)
    return rates


def pooled(profile, trials):
    counts, samples, checks = Counter(), defaultdict(list), defaultdict(Counter)
    for trial in trials:
        counts.update(trial["counts"])
        counts["empty_trials"] += int(not trial["counts"].get("rows"))
        for metric, (units, _) in QUALITY.items():
            if trial["counts"].get(units):
                counts[metric + "_trials"] += 1
        for key, values in trial["samples"].items():
            samples[key].extend(values)
        for key, ok in trial["checks"].items():
            checks[key.rsplit("/", 1)[0]].update(hits=int(ok), total=1)
    return {
        "profile": profile,
        "trials": len(trials),
        "counts": dict(counts),
        "rates": pooled_rates(counts),
        "checks": dict(checks),
        "latency_ms": {k: distribution(v) for k, v in samples.items()},
    }


def paired_quality(pairs):
    """Equal references let us compare integer edits or error durations directly."""
    quality = {}
    for metric, (units, errors) in QUALITY.items():
        comparisons = improvements = regressions = missing = 0
        for left, right in pairs:
            a, b = left["counts"], right["counts"]
            if not a.get(units) and not b.get(units):
                continue  # This pair has no reference for this metric.
            if a.get(units) != b.get(units) or any(k not in a or k not in b for k in errors):
                missing += 1
                continue
            change = sum(b[k] - a[k] for k in errors)
            comparisons += 1
            improvements += change < 0
            regressions += change > 0
        if comparisons or missing:
            quality[metric] = {
                "comparisons": comparisons,
                "improvements": improvements,
                "regressions": regressions,
                "missing": missing,
            }
    return quality


def compare(plan, cases, pairs):
    a, b = [pooled(profile, [pair[i] for pair in pairs]) for i, profile in enumerate(plan["arms"])]
    metrics = a["latency_ms"].keys() | b["latency_ms"].keys()
    deltas, tails = {}, {}
    for key in sorted(metrics):
        changes, p95 = [], []
        for left, right in pairs:
            x, y = [distribution(r["samples"].get(key, [])) for r in (left, right)]
            for observations, percentile in ((changes, "p50_ms"), (p95, "p95_ms")):
                before, after = x[percentile], y[percentile]
                observations.append(after - before if before is not None and after is not None else None)
        deltas[key] = distribution(changes)
        if key in MEETING_TIMINGS:
            tails[key] = distribution(p95)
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
        "recording_groups": len({c["group"] for c in cases if c.get("group")}),
        "distinct_references": len({normalized_reference(t["text"]) for c in cases for t in c["turns"]}),
        "turn_bound_terms": sum("turn" in r and r["kind"] == "term" for c in cases for r in c["checks"]),
        "speaker_labeled_cases": sum(bool(c["turns"] and "speaker" in c["turns"][0]) for c in cases),
        "multi_speaker_cases": sum(len({t.get("speaker") for t in c["turns"]}) > 1 for c in cases),
        "baseline": a,
        "candidate": b,
        "paired": {
            "pairs": len(pairs),
            "check_comparisons": compared,
            "check_losses": losses if compared else None,
            "check_gains": gains if compared else None,
            "median_deltas_ms": deltas,
            "p95_deltas_ms": tails,
            "quality": paired_quality(pairs),
        },
    }


def blockers(card):
    stage, a, b = card["stage"], card["baseline"], card["candidate"]
    counts = Counter(b["counts"])
    issues = [key for key in FAILURES if counts[key]]
    # Archived scores cannot be checked again after captions have been discarded.
    if any(
        c.get("final")
        and (
            (stage != "mt" and type(c.get("source_repetition_rows")) is not int)
            or (stage != "asr" and type(c.get("target_repetition_rows")) is not int)
        )
        for c in (a["counts"], b["counts"])
    ):
        issues.append("repetition_unmeasured")
    if any(a["counts"].get(k) for k in FAILURES):
        issues.append("invalid_baseline")
    if card["paired"]["check_losses"] is None or not a["checks"] or not b["checks"]:
        issues.append("no_checks")
    elif card["paired"]["check_losses"]:
        issues.append("check_regression")
    if card["direction"] in PASSTHROUGH:
        issues.append("passthrough_only")
    if counts["exact_passthrough"] != counts["passthrough"]:
        issues.append("changed_passthrough")
    if counts["uncertain"]:
        issues.append("uncertain")
    for key in QUALITY:
        x, y = a["rates"].get(key), b["rates"].get(key)
        if x is None and y is None:
            continue
        paired = card["paired"].get("quality", {}).get(key, {})
        if not paired.get("comparisons") or paired.get("missing") != 0 or "regressions" not in paired:
            issues.append(key + "_missing")
        if paired.get("regressions") or (x is not None and (y is None or y > x)):
            issues.append(key + "_regression")
    if stage != "mt":
        x, y = a["rates"]["turn_coverage"], b["rates"]["turn_coverage"]
        if (
            counts["unreferenced_trials"]
            or y is None
            or not (counts["wer_units"] or counts["cer_units"] or counts["code_switch_cer_units"])
        ):
            issues.append("no_asr_reference")
        if counts["missing_reference_turns"] or (y is not None and y < 1):
            issues.append("missing_reference_turns")
        if x is not None and (y is None or y < x):
            issues.append("turn_coverage_regression")
    if stage == "asr" and (b["rates"].get("asr_rtf") is None or b["rates"]["asr_rtf"] >= LIMITS["asr_rtf_under"]):
        issues.append("asr_rtf")
    if stage == "meeting":
        if card["axes"] == ["mt"] and not matched_mt_inputs(card):
            issues.append("unpaired_mt_sources")
        if card["direction"] in TRANSLATIONS and (
            card.get("sustained_recordings", 0) < LIMITS["sustained_recordings_per_direction"]
        ):
            issues.append("insufficient_sustained_recordings")
        if b["rates"].get("asr_compute_rtf", 1) >= LIMITS["asr_rtf_under"]:
            issues.append("asr_compute_rtf")
        for metric, limit in TIMINGS.items():
            latency = b["latency_ms"].get(metric, {})
            baseline = a["latency_ms"].get(metric, {})
            paired = card["paired"].get("p95_deltas_ms", {}).get(metric, {})
            p95 = latency.get("p95_ms")
            if p95 is None or (p95 > LIMITS[limit] if metric == "first_source" else p95 >= LIMITS[limit]):
                issues.append(metric)
            if (
                latency.get("missing")
                or latency.get("count") != counts["rows"]
                or baseline.get("missing")
                or baseline.get("count") != a["counts"].get("rows")
                or baseline.get("p95_ms") is None
                or not complete_distribution(paired, card["paired"]["pairs"], signed=True)
            ):
                issues.append(metric + "_missing")
            elif (p95 is not None and p95 > baseline["p95_ms"]) or paired["p95_ms"] > 0:
                issues.append(metric + "_regression")
    return issues


def screen(report):
    experiments = defaultdict(list)
    for card in report["scorecards"]:
        experiments[card["experiment"]].append(card)
        issues = blockers(card)
        if report["split"] != "holdout":
            issues.append("not_holdout")
        elif card["stage"] == "meeting" and report.get("limits") != LIMITS:
            # Review can still display an older run, but cannot rescore discarded captions.
            issues.append("outdated_limits")
        if card["stage"] != "meeting":
            issues.append("isolated_stage")
        reviews = card.get("direction_review", {})
        reviewed = reviews.get("reviewed", 0)
        comparisons = reviews.get("comparisons", 0)
        if (
            not reviewed
            or not valid_hash(report.get("assignment_sha256"))
            or reviews.get("first_pair_only")
            or comparisons < reviewed
            or not 0 <= reviews.get("critical", -1) <= reviewed
            or not 0 <= reviews.get("new_critical_errors", -1) <= comparisons
            or sum(reviews.get(k, 0) for k in ("wins", "losses", "ties")) != comparisons
        ):
            issues.append("semantics_unassessed")
        if reviews.get("losses", 0) > reviews.get("wins", 0):
            issues.append("blind_review_regression")
        if card["direction"] in TRANSLATIONS:
            if reviewed < LIMITS["reviewed_per_direction"]:
                issues.append("insufficient_reviews")
            if reviews.get("critical", 0) < LIMITS["critical_per_direction"]:
                issues.append("insufficient_critical_reviews")
        if reviews.get("new_critical_errors"):
            issues.append("new_critical_errors")
        card["eligibility"] = {"blockers": issues, "ready_for_manual_review": not issues}
    report["experiment_readiness"] = {name: readiness(report, cards) for name, cards in experiments.items()}


def measured(value):
    return type(value) in (int, float) and 0 <= value < float("inf")


def complete_distribution(values, expected, *, signed=False):
    median, tail = values.get("p50_ms"), values.get("p95_ms")
    return (
        type(values.get("count")) is int
        and values["count"] == expected
        and values.get("missing") == 0
        and all(type(n) in (int, float) and measured(abs(n) if signed else n) for n in (median, tail))
        and median <= tail
    )


def consistent_checks(before, after, paired):
    """A paired gain or loss must account for the same checks in both arms."""
    if before.keys() != after.keys():
        return False
    total = old = new = 0
    for key, left in before.items():
        right = after[key]
        n, a, b = left["total"], left["hits"], right["hits"]
        if not all(type(x) is int for x in (n, a, b, right["total"])) or not (
            n == right["total"] and n > 0 and 0 <= a <= n and 0 <= b <= n
        ):
            return False
        total += n
        old += a
        new += b
    gains, losses = paired["check_gains"], paired["check_losses"]
    if paired["check_comparisons"] != total:
        return False
    if not total:
        return gains is None and losses is None
    return (
        type(gains) is int
        and type(losses) is int
        and 0 <= gains <= min(new, total - old)
        and 0 <= losses <= min(old, total - new)
        and new - old == gains - losses
    )


def consistent_replay(card, cycles):
    """Reject incomplete or contradictory paired evidence before using a saved result."""
    if type(cycles) is not int or cycles <= 0 or type(card["cases"]) is not int or card["cases"] <= 0:
        return False
    pairs = 2 * cycles * card["cases"]
    paired = card["paired"]
    a, b = card["baseline"], card["candidate"]
    if (
        paired["pairs"] != pairs
        or a["counts"].get("audio_samples") != b["counts"].get("audio_samples")
        or not consistent_checks(a["checks"], b["checks"], paired)
    ):
        return False
    for field in ("median_deltas_ms", "p95_deltas_ms"):
        if any(not complete_distribution(paired.get(field, {}).get(k, {}), pairs, signed=True) for k in TIMINGS):
            return False
    for arm in (a, b):
        counts = Counter(arm["counts"])
        if (
            arm["trials"] != pairs
            or counts["verified_replays"] != pairs
            or counts["rows"] < pairs
            or counts["rows"] != counts["final"]
            or not all(type(counts[k]) is int and counts[k] > 0 for k in ("audio_samples", "asr_decode_us"))
            or any(not measured(n) for n in counts.values())
            or arm["rates"] != pooled_rates(counts)
        ):
            return False
        for key in TIMINGS:
            latency = arm["latency_ms"].get(key, {})
            if not complete_distribution(latency, counts["rows"]):
                return False

    primary = {"en": "wer", "ko": "cer"}.get(card["direction"].split("-")[0])
    left, right = a["counts"], b["counts"]
    for metric, field in (
        ("wer", "en_reference_turns"),
        ("cer", "ko_reference_turns"),
        ("code_switch_cer", "code_switch_turns"),
    ):
        if left.get(field) != right.get(field) or (left.get(field) and not left.get(QUALITY[metric][0])):
            return False
    for metric, (units, errors) in QUALITY.items():
        if metric != primary and not left.get(units) and not right.get(units):
            continue
        evidence = paired.get("quality", {}).get(metric, {})
        n = evidence.get("comparisons", 0)
        if (
            not left.get(units)
            or left[units] != right.get(units)
            or any(k not in left or k not in right for k in errors)
            or type(n) is not int
            or not 0 < n <= pairs
            or n % (cycles * 2)
            or (metric == primary and n != pairs)
            or n != left.get(metric + "_trials")
            or n != right.get(metric + "_trials")
            or evidence.get("missing") != 0
            or not all(type(evidence.get(k)) is int and evidence[k] >= 0 for k in ("improvements", "regressions"))
            or evidence["improvements"] + evidence["regressions"] > n
        ):
            return False
        before = sum(left[k] for k in errors)
        after = sum(right[k] for k in errors)
        wins, losses = evidence["improvements"], evidence["regressions"]
        if (
            wins > before
            or losses > after
            or (not losses and before - after < wins)
            or (not wins and after - before < losses)
        ):
            return False
    return True


def consistent_term_evidence(arm, expected):
    """Each annotated term has one outcome per replay. Unbound checks remain diagnostic."""
    counts = Counter(arm["counts"])
    aligned = counts["term_final_aligned"]
    final = aligned + counts["term_final_unaligned"]
    missing = counts["term_source_missing"] + counts["term_source_incomplete"]
    source = arm["checks"].get("term/source_text", {})
    paired = arm["checks"].get("term/aligned", {})
    unbound = source.get("total", 0) - expected
    return (
        final + missing == expected
        and source.get("total", 0) == paired.get("total", 0)
        and final <= source.get("hits", 0) <= final + unbound
        and aligned <= paired.get("hits", 0) <= aligned + unbound
    )


def consistent_coverage(cards, cycles):
    """Check direction-wide claims against the ABBA measurements in each condition."""
    if type(cycles) is not int or cycles <= 0:
        return False
    repeats = cycles * 2
    samples = LIMITS["sustained_minutes"] * 60 * 16000 * repeats
    references = comparisons = sustained = 0
    reviews = cards[0].get("direction_review", {})
    recordings = cards[0].get("sustained_recordings", 0)
    for card in cards:
        cases = card["cases"]
        groups = card.get("recording_groups", 0)
        distinct = card.get("distinct_references", 0)
        terms = card.get("turn_bound_terms")
        pairs = repeats * cases
        turns = card["baseline"]["counts"].get("reference_turns", 0)
        if (
            not consistent_replay(card, cycles)
            or type(terms) is not int
            or terms < 0
            or not 0 < groups <= cases
            or not 0 < distinct <= turns // repeats
            or turns % repeats
            or turns < pairs
            or card.get("direction_review", {}) != reviews
            or card.get("sustained_recordings", 0) != recordings
        ):
            return False
        possible_recordings = groups
        possible_references = distinct
        for side in ("baseline", "candidate"):
            arm = card[side]
            counts = arm["counts"]
            endpoints = counts.get("timed_endpoint_trials", 0)
            queues = counts.get("backlog_trials", 0)
            supported = sum(counts.get(k, 0) for k in ("en_reference_turns", "ko_reference_turns", "code_switch_turns"))
            if (
                counts.get("reference_turns") != turns
                or not consistent_term_evidence(arm, terms * repeats)
                or not 0 <= supported <= turns
                or supported % repeats
                or not 0 <= endpoints <= pairs
                or not 0 <= queues <= pairs
            ):
                return False
            possible_recordings = min(
                possible_recordings, endpoints // repeats, queues // repeats, counts.get("audio_samples", 0) // samples
            )
            possible_references = min(possible_references, supported // repeats)
        sustained += possible_recordings
        references += possible_references
        comparisons += turns
    return (
        0 <= recordings <= sustained
        and reviews.get("reviewed", 0) <= references
        and reviews.get("comparisons", 0) <= comparisons
    )


def needs_fixed_english(report):
    # The portable desktop ships fixed English input with Korean output.
    return report["split"] == "holdout" and report.get("system") in ("Windows", "Linux")


def required_meetings(report, cards):
    """Use the same evidence for readiness and native release checks."""
    portable = needs_fixed_english(report)
    return [
        c
        for c in cards
        if c["stage"] == "meeting"
        and (c["recognition"] == "auto" or (portable and c["recognition"] == "en" and c["direction"] == "en-ko"))
    ]


def meeting_blockers(report, meetings, directions):
    """Count recordings and reviews independently within one recognition mode."""
    issues = []
    for card in meetings:
        direction = card["direction"]
        # A standalone control cannot qualify a translator. It is still required
        # as evidence for the corresponding output language in this experiment.
        issues.extend(k for k in card["eligibility"]["blockers"] if k != "passthrough_only")
        for arm in (card["baseline"], card["candidate"]):
            counts = Counter(arm["counts"])
            turns = counts["reference_turns"]
            if not turns or turns != counts["language_labeled_turns"]:
                issues.append("missing_turn_languages")
            if turns != counts["covered_turns"] or turns != counts["translation_turns"] + counts["passthrough_turns"]:
                issues.append("incomplete_turn_evidence")
            if (
                counts["rows"] != counts["verified_target_rows"] + counts["exact_passthrough"]
                or counts["translation_turns"] > counts["verified_target_rows"]
                or counts["passthrough_turns"] > counts["exact_passthrough"]
            ):
                issues.append("incomplete_target_evidence")
            if direction in TRANSLATIONS and counts["translation_turns"] != turns:
                issues.append("missing_translation_evidence")
            if direction in PASSTHROUGH and counts["passthrough_turns"] != turns:
                issues.append("missing_passthrough_evidence")
    for direction in directions:
        group = [card for card in meetings if card["direction"] == direction]
        if not group:
            issues.append("missing_" + direction)
            continue
        if not consistent_coverage(group, report.get("cycles")):
            issues.append("inconsistent_coverage")
        if direction in TRANSLATIONS:
            for side in ("baseline", "candidate"):
                windows = sum(c[side]["counts"].get("backlog_trials", 0) for c in group)
                if windows < LIMITS["sustained_recordings_per_direction"] * 2 * report["cycles"]:
                    issues.append("no_backlog_window")
        fields = (
            ("bilingual_trials", "code_switch_turns") if direction in MIXED else (direction[:2] + "_reference_turns",)
        )
        for field in fields:
            if not any(all(c[arm]["counts"].get(field) for arm in ("baseline", "candidate")) for c in group):
                issues.append("missing_" + field + "_" + direction)
    return issues


def readiness(report, cards):
    """Screen one profile pair across all required conditions and recognition modes."""
    meetings = required_meetings(report, cards)
    auto = [c for c in meetings if c["recognition"] == "auto"]
    conditions = defaultdict(list)
    for card in auto:
        conditions[card["direction"]].append(card["condition"])
    issues = meeting_blockers(report, auto, (*TRANSLATIONS, *PASSTHROUGH, *MIXED))
    if report["split"] != "holdout":
        issues.append("not_holdout")
    if report.get("input_tracks") != 1:
        issues.append("unverified_input_scope")
    profiles = {
        tuple(tuple(sorted(card[side]["profile"].items())) for side in ("baseline", "candidate")) for card in meetings
    }
    if len(profiles) > 1:
        issues.append("inconsistent_profiles")
    portable = needs_fixed_english(report)
    if portable:
        fixed = [c for c in meetings if c["recognition"] == "en"]
        conditions["fixed_en-ko"] = [c["condition"] for c in fixed]
        if fixed and set(conditions["fixed_en-ko"]) != set(conditions.get("en-ko", ())):
            issues.append("fixed_en_condition_mismatch")
        issues.extend("fixed_en_" + issue for issue in meeting_blockers(report, fixed, ("en-ko",)))
    return {
        "recognition": "auto+en" if portable else "auto",
        "input_tracks": report.get("input_tracks"),
        "speaker_model": "speaker" in report.get("models", {}),
        "conditions": dict(conditions),
        "blockers": sorted(set(issues)),
        "ready_for_manual_review": not issues,
    }


def normalized_reference(text):
    return " ".join(unicodedata.normalize("NFKC", text).casefold().split())


def add_blind(blind, case, plan, pair):
    """Sample each distinct pair of outputs for a reference, before randomizing sides."""
    cohort = case["source"] + "-" + case["target"]
    for i, turn in enumerate(case["turns"]):
        direction = turn.get("language", case["source"]) + "-" + case["target"]
        expected = expectation(turn, case["source"], case["target"])
        options = [
            [
                {"source": r["source_text"], "target": r["target_text"]}
                for r in (rows[i : i + 1] if plan["stage"] == "mt" else rows)
                if overlap(turn, r)
            ]
            for rows in pair
        ]
        identity = (
            plan["candidate"],
            plan["stage"],
            case["recognition"],
            cohort,
            direction,
            expected,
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
            "recognition": case["recognition"],
            "direction": cohort,
            "critical": turn.get("critical") is True,
            "candidate": ("left", "right")[side],
        }
        task = {
            "id": secrets.token_hex(12),
            "direction": direction,
            "expected": expected,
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
    fields = [task[name] for name in ("id", "direction", "expected", "reference", "left", "right")]
    return hashlib.sha256(json.dumps(fields, sort_keys=True).encode()).hexdigest()


def assignment_digest(key):
    fields = [key["sampling"], key["items"]]
    return hashlib.sha256(json.dumps(fields, sort_keys=True).encode()).hexdigest()


def review(directory, ratings):
    key = load(directory / "private-key.json")
    require(key["report_sha256"] == digest(directory / "report.json"), "Unmatched review key")
    report, marks = load(directory / "report.json"), load(ratings)
    require(
        key.get("sampling") in ("distinct_outputs", "all_distinct_outputs") and report.get("schema") == 2,
        "Older review sample needs a fresh blind export",
    )
    if "assignment_sha256" in report:
        require(report["assignment_sha256"] == assignment_digest(key), "Review assignments changed")
    require(
        marks and len(marks) == len({r["id"] for r in marks}) and {r["id"] for r in marks} == set(key["items"]),
        "Incomplete or duplicate reviews",
    )
    groups = defaultdict(Counter)
    references = defaultdict(dict)
    cohorts = {(c["experiment"], c["stage"], c["recognition"], c["direction"]) for c in report["scorecards"]}
    for mark in marks:
        answer = key["items"][mark["id"]]
        require(answer.get("task_sha256") == task_digest(mark), "Review text or side assignment changed")
        require(
            mark["winner"] in ("left", "right", "tie")
            and all(type(mark[s + "_critical"]) is bool for s in ("left", "right")),
            "Every item needs a winner and critical error flags",
        )
        group = answer["experiment"], answer["stage"], answer["recognition"], answer["direction"]
        cohort, direction = answer["direction"], mark["direction"]
        require(
            group in cohorts
            and answer["candidate"] in ("left", "right")
            and type(answer["critical"]) is bool
            and direction in (*TRANSLATIONS, *PASSTHROUGH, *MIXED)
            and (cohort == direction or (cohort in MIXED and cohort[-2:] == direction[-2:])),
            "Review does not match its recording cohort",
        )
        stats = groups[group]
        if has_script(mark["reference"], mark["direction"].split("-")[0]):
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
        group = card["experiment"], card["stage"], card["recognition"], card["direction"]
        unique = references[group]
        card["direction_review"] = dict(groups[group], reviewed=len(unique), critical=sum(unique.values()))
        if key["sampling"] == "distinct_outputs":
            card["direction_review"]["first_pair_only"] = True
    return report


def write(directory, report, blind=None):
    if blind:
        tasks = list(blind.values())
        secrets.SystemRandom().shuffle(tasks)
        key = {"sampling": "all_distinct_outputs", "items": {t["id"]: k for t, k in tasks}}
        report["assignment_sha256"] = assignment_digest(key)
    screen(report)

    def save(name, data):
        with (directory / name).open("x", encoding="utf-8") as stream:
            json.dump(data, stream, ensure_ascii=False, allow_nan=False, indent=2, sort_keys=True)
            stream.write("\n")

    save("report.json", report)
    if blind:
        save("private-key.json", dict(key, report_sha256=digest(directory / "report.json")))
        save("blind.json", [task for task, _ in tasks])
    platform = report["system"] + " " + report["architecture"]
    lines = [
        "# Model lab",
        "",
        "Automatic checks are proxies. Only a human can approve a change.",
        "",
        f"Split `{report['split']}` · {report['cycles']} ABBA cycle(s) · {platform}",
        "",
        "## Experiment readiness",
        "",
        "Single-input meetings with automatic recognition and a separate fixed-English to Korean holdout."
        if needs_fixed_english(report)
        else "Single-input meetings with automatic language recognition. Individual cards cover narrower conditions.",
        "",
    ]
    for name, result in report["experiment_readiness"].items():
        blockers = result["blockers"]
        state = "Blocked by " + ", ".join(blockers) if blockers else "Ready for manual review"
        speaker = "with speaker model" if result["speaker_model"] else "without speaker model"
        lines.extend([f"**{name}** · {speaker} · {state}", ""])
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
        for metric, counts in paired.get("quality", {}).items():
            lines.append(
                f"{metric} · {counts['comparisons']} pairs, {counts['improvements']} improved, "
                f"{counts['regressions']} regressed, {counts['missing']} missing"
            )
        if card["stage"] == "meeting":
            lines.append(
                f"Speaker labels on {card['speaker_labeled_cases']}/{card['cases']} recordings, "
                f"including {card['multi_speaker_cases']} with multiple labeled speakers."
            )
            for metric, delta in paired["p95_deltas_ms"].items():
                value = delta["p95_ms"] if delta["count"] else "—"
                lines.append(f"{metric} · P95 of paired P95 changes (ms) · {value} (missing={delta['missing']})")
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
