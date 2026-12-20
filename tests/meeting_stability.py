"""Check a continuous, real-time Korean meeting replay and its resource trace."""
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
    for row in samples:
        t = row["elapsed_ms"]
        if t <= last or t - last > interval * 2500:
            raise ValueError("Resource samples out of order or missing")
        last = t
        if t > seconds * 1000:
            break
        if not all(isinstance(row[k], (float, int)) and math.isfinite(row[k]) and row[k] >= 0
                   for k in ("cpu_percent_1core", "footprint_kib_sum")):
            raise ValueError("Invalid resource reading")
        blocks.setdefault((t - 1) // 300000, []).append(row)
    if not blocks or last < seconds * 1000 - interval * 2500:
        raise ValueError("Truncated resource trace")
    result = []
    for index, group in blocks.items():
        mib = [r["footprint_kib_sum"] / 1024 for r in group]
        result.append(dict(start_s=index * 300, samples=len(group),
                           cpu_1core_mean=round(statistics.mean(r["cpu_percent_1core"] for r in group), 1),
                           footprint_mib_median=round(statistics.median(mib), 1),
                           footprint_mib_peak=round(max(mib), 1)))
    return result


def inspect(folder, resources, seconds, interval):
    summary = json.loads((folder / "summary.json").read_text())
    check_summary(summary, seconds * 1000)
    meta = next(rows(folder / "events.jsonl"))
    if (meta["measurement"] != "production_path_paced" or meta["speed"] != 1
            or not meta["stop_at_eof"] or summary["padding_samples"] or not summary["asr_drained"]
            or summary["recognition"] != "auto" or summary["target"] != "en"
            or any(summary["audio"][k] != seconds * 16000
                   for k in ("produced_samples", "consumed_samples"))):
        raise ValueError("Expected complete, unpadded real-time auto to English replay")
    captions = list(rows(folder / "captions.jsonl"))
    if not captions or len(captions) != summary["caption_count"]:
        raise ValueError("Missing captions or count mismatch")
    unfinished = sum(not c["final_input"] or c["status"] != "final" or not c["target_text"].strip()
                     for c in captions)
    hangul = sum(bool(re.search("[가-힣ㄱ-ㅎㅏ-ㅣᄀ-ᇿ]", c["target_text"])) for c in captions)
    return dict(passed=not (unfinished or hangul), captions=len(captions), unfinished=unfinished,
                hangul=hangul, max_lag_ms=summary["audio"]["max_lag_ms"], wall_ms=summary["wall_ms"],
                latency=summary["caption_latency"], blocks=resource_blocks(rows(resources), seconds, interval))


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
