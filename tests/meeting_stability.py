"""Check a continuous, real-time meeting replay and its resource trace."""
import argparse
import json
import math
from pathlib import Path
import re
import statistics

from korean_it import check_summary


def rows(path):
    with path.open() as stream:
        for line in stream:
            yield json.loads(line)


def resource_blocks(samples, seconds, interval):
    if min(seconds, interval) <= 0:
        raise ValueError("Invalid duration or interval")
    last = 0
    blocks = {}
    metric = None
    for row in samples:
        rss = "rss_kib" in row
        name = "rss" if rss else "footprint"
        if (metric and name != metric) or (rss and "footprint_kib_sum" in row):
            raise ValueError("Mixed memory measurements")
        metric = name
        if rss:
            row = dict(elapsed_ms=round(row["elapsed_s"] * 1000),
                       cpu_percent_1core=row["cpu"], memory=row["rss_kib"])
        else:
            row = dict(row, memory=row["footprint_kib_sum"])
        t = row["elapsed_ms"]
        if t <= last or t - last > interval * 2500:
            raise ValueError("Resource samples out of order or missing")
        last = t
        if t > seconds * 1000:
            break
        if not all(isinstance(row[k], (float, int)) and math.isfinite(row[k]) and row[k] >= 0
                   for k in ("cpu_percent_1core", "memory")):
            raise ValueError("Invalid resource reading")
        blocks.setdefault((t - 1) // 300000, []).append(row)
    if not blocks or last < seconds * 1000 - interval * 2500:
        raise ValueError("Truncated resource trace")
    result = []
    for index, group in blocks.items():
        mib = [r["memory"] / 1024 for r in group]
        result.append(dict(start_s=index * 300, samples=len(group),
                           cpu_1core_mean=round(statistics.mean(r["cpu_percent_1core"] for r in group), 1),
                           **{f"{metric}_mib_median": round(statistics.median(mib), 1),
                              f"{metric}_mib_peak": round(max(mib), 1)}))
    return result


def distribution(values):
    # Match the nearest-rank calculation in eval_replay/latency.rs.
    data = sorted(v for v in values if v is not None)
    return dict(count=len(data), missing=len(values) - len(data),
                p50_ms=data[math.ceil(len(data) * .50) - 1] if data else None,
                p95_ms=data[math.ceil(len(data) * .95) - 1] if data else None)


def track_report(audio, samples, captions, seconds, fields):
    if (samples != seconds * 16000 or audio["produced_samples"] != samples
            or audio["consumed_samples"] != samples or audio["overwritten_unconsumed_samples"]
            or audio["unavailable_reads"] or audio.get("unavailable_requested_samples")
            or audio.get("lag_ms")):
        raise ValueError("Incomplete track or audio loss")
    blocks = [dict(start_s=t, captions=0) for t in range(0, seconds, 300)]
    drift = {}
    for label, field in fields.items():
        waits = [[] for _ in blocks]
        for caption in captions:
            start = max(0, caption["start_ms"])
            if start >= seconds * 1000:
                raise ValueError("Caption outside replay")
            wall = caption["timing"][field]
            waits[start // 300000].append(wall - start if wall is not None and wall >= start else None)
        for block, group in zip(blocks, waits):
            block["captions"] = len(group)
            block[label] = distribution(group)
        # Keep the actual endpoints, including silent or unmeasured blocks.
        drift[label] = {}
        for key in ("p50_ms", "p95_ms"):
            first, last = blocks[0][label][key], blocks[-1][label][key]
            drift[label][key] = (last - first if len(blocks) > 1
                                 and first is not None and last is not None else None)
    return dict(samples=samples, captions=len(captions), max_lag_ms=audio["max_lag_ms"],
                blocks=blocks, last_minus_first=drift)


def inspect(folder, resources, seconds, interval):
    summary = json.loads((folder / "summary.json").read_text())
    check_summary(summary, seconds * 1000)
    meta = next(rows(folder / "events.jsonl"))
    # Historical Korean-target summaries omit target and use language-specific keys.
    target = summary.get("target", "ko")
    if (meta["measurement"] != "production_path_paced" or meta["speed"] != 1
            or not meta["stop_at_eof"] or summary["padding_samples"] or not summary["asr_drained"]
            or target not in ("en", "ko") or meta["target"] != target
            or summary["recognition"] not in ("auto", "en", "ko")
            or meta["recognition"] != summary["recognition"]):
        raise ValueError("Expected complete, unpadded real-time replay with matching languages")
    captions = list(rows(folder / "captions.jsonl"))
    if (not captions or len(captions) != summary["caption_count"]
            or len({c["id"] for c in captions}) != len(captions)):
        raise ValueError("Missing or duplicate captions or count mismatch")
    tracks = {"system": ("audio", "audio_samples")}
    dual = meta.get("microphone_track") is not None
    if any((summary.get(k) is not None) != dual for k in ("microphone_audio", "microphone_samples")):
        raise ValueError("Inconsistent microphone track")
    if dual:
        tracks["microphone"] = ("microphone_audio", "microphone_samples")
    if any(c["source"] not in tracks for c in captions):
        raise ValueError("Unexpected caption track")
    src, dst = ("source", "target") if target == "en" else ("english", "korean")
    fields = dict(first_source=f"first_{src}_wall_ms", first_target=f"first_{dst}_wall_ms")
    reports = {name: track_report(summary[a], summary[n],
                                  [c for c in captions if c["source"] == name], seconds, fields)
               for name, (a, n) in tracks.items()}
    latency = summary["caption_latency"]
    coverage = latency["coverage"]
    final = latency[f"final_{dst}"]["count"]
    if (coverage["retained"] != len(captions)
            or coverage["final_input"] != sum(c["final_input"] for c in captions)
            or final + sum(coverage[k] for k in ("pending", "uncertain", "untranslated"))
            != coverage["final_input"]
            or latency[f"final_{dst}_from_last_voice"]["count"] > final):
        raise ValueError("Inconsistent caption coverage")
    for label, role in (("first_source", src), ("first_target", dst)):
        count = sum(b[label]["count"] for r in reports.values() for b in r["blocks"])
        early = coverage[f"first_{role}_before_start"]
        never = coverage[f"never_{dst}"] if role == dst else 0
        if count != latency[f"first_{role}"]["count"] or count + early + never != len(captions):
            raise ValueError("Inconsistent first display count")
    text = "target_text" if target == "en" else "korean"
    unfinished = sum(not c["final_input"] or c["status"] != "final" or not c[text].strip()
                     for c in captions)
    hangul = sum(bool(re.search("[가-힣ㄱ-ㅎㅏ-ㅣᄀ-ᇿ]", c[text])) for c in captions)
    # Product names or numbers can legitimately lack Hangul in a Korean caption.
    missing = [name for name, r in reports.items() if not r["captions"]]
    passed = not (unfinished or missing or final != len(captions) or coverage[f"never_{dst}"]
                  or (target == "en" and hangul))
    return dict(passed=passed, target=target, captions=len(captions), unfinished=unfinished,
                hangul=hangul, max_lag_ms=max(r["max_lag_ms"] for r in reports.values()),
                wall_ms=summary["wall_ms"], tracks=reports, missing_tracks=missing,
                latency=latency, blocks=resource_blocks(rows(resources), seconds, interval))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("resources", type=Path)
    parser.add_argument("--seconds", type=int, default=1800)
    parser.add_argument("--interval", type=int, default=5)
    args = parser.parse_args()
    report = inspect(**vars(args))
    print(json.dumps(report, indent=2))
    raise SystemExit(0 if report["passed"] else 1)
