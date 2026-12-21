"""Codex Live public test suite. Offline unless capture is explicitly requested."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import statistics
import sys
import subprocess
import tempfile
import wave

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
CASES = json.loads((HERE / "fixtures" / "live_public.json").read_text())
CARGO = ["cargo", "test", "--locked", "--features", "private-cli", "-j2"]


def read_pcm(case, directory):
    path = directory / (case["id"] + ".wav")
    with wave.open(str(path)) as wav:
        if (wav.getnchannels(), wav.getsampwidth(), wav.getframerate()) != (1, 2, 16000):
            raise ValueError(f"Expected mono PCM16 at 16 kHz: {path}")
        audio = wav.readframes(18 * 16000)
    if len(audio) != 576000 or hashlib.sha256(audio).hexdigest() != case["sha256"]:
        raise ValueError(f"Unexpected public audio: {path}")
    return audio


def run_test(name, target, **env):
    result = subprocess.run(
        [*CARGO, name, "--", "--ignored", "--nocapture"], cwd=ROOT,
        env={**os.environ, "CUETHREAD_LIVE_TARGET": target, **env},
        text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    )
    if result.returncode or "1 passed; 0 failed" not in result.stdout:
        raise RuntimeError(result.stdout[-2000:])
    return result.stdout


def capture(cases, audio, logs):
    # Preflight the entire selection before opening any subscription sessions.
    clips = [(c, read_pcm(c, audio)) for c in cases]
    logs.mkdir(parents=True, exist_ok=False, mode=0o700)
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "public.pcm"
        for case, pcm in clips:
            print(f"Sending public clip {case['id']} to Codex Live", file=sys.stderr, flush=True)
            path.write_bytes(pcm)
            tmp_log = logs / (case["id"] + ".partial")
            run_test("public_live_replay", case["target"], CUETHREAD_PUBLIC_PCM=str(path),
                     CUETHREAD_PUBLIC_TRACE=str(tmp_log))
            tmp_log.rename(tmp_log.with_suffix(".log"))


def startup_phases(event):
    """Non-overlapping wall times. Codec import overlaps the account request."""
    m = event.get("startup_ms")
    if m is None:
        return {}
    total = event.get("connect_ms")
    names = ("initialized", "imports", "account", "thread", "offer", "accepted",
             "answer", "remote", "connected")
    if (not isinstance(m, dict) or set(m) != set(names)
            or any(type(t) is not int or t < 0 for t in [total, *m.values()])):
        raise ValueError("Invalid startup timing")
    # The SDP notification and the start acknowledgment can arrive in either order.
    first, last = sorted((m["answer"], m["accepted"]))
    if not (m["initialized"] <= m["imports"] <= m["account"] <= m["thread"]
            <= m["offer"] <= first <= last <= m["remote"] <= m["connected"] <= total):
        raise ValueError("Invalid startup order")
    return dict(host=total - m["connected"], initialize=m["initialized"],
                imports=m["imports"] - m["initialized"],
                account_wait=m["account"] - m["imports"],
                thread=m["thread"] - m["account"], offer=m["offer"] - m["thread"],
                first_response=first - m["offer"], wait_for_answer=m["answer"] - first,
                wait_for_ack=m["accepted"] - first, apply_answer=m["remote"] - last,
                connect=m["connected"] - m["remote"])


def replay(cases, logs):
    traces = {}
    for target in ("en", "ko"):
        paths = [logs / (c["id"] + ".log") for c in cases if c["target"] == target]
        if not paths:
            continue
        if any(not p.is_file() or os.pathsep in str(p) for p in paths):
            raise ValueError(f"Missing or invalid trace path in {logs}")
        output = run_test("replay_public_transcripts", target,
                          CUETHREAD_LIVE_LOGS=os.pathsep.join(map(str, paths)))
        for line in output.splitlines():
            if line.startswith("LIVE "):
                record = json.loads(line[5:])
                traces[record["file"]] = record
    items = []
    for case in cases:
        name = case["id"] + ".log"
        item = score(case, traces[name])
        with (logs / name).open(encoding="utf-8") as events:
            lines = events.readlines()
        if lines:
            ready = json.loads(lines[0].split(" ", 1)[1])
            item["startup_phases_ms"] = startup_phases(ready)
            lead = ready.get("selection_ms")
            if lead is not None:
                if type(lead) is not int or lead < 0:
                    raise ValueError("Invalid selection time")
                item["selection_ms"] = lead
        source = retained_cues(case, item["checks"], lines, role="user")
        target = retained_cues(case, item["checks"], lines)
        item.update(source_cues_ms=source, target_cues_ms=target,
                    cue_lag_ms={name: target[name] - t
                                if t is not None and target[name] is not None else None
                                for name, t in source.items()})
        items.append(item)
    return items


def retained_cues(case, checks, events, role="assistant"):
    """Receipt of a unique transcript cue that survives final corrections."""
    patterns = {k: re.compile(pair[int(role == "assistant")], re.I) for k, pair in case["checks"].items()
                if checks[k] in ("same", "split")}
    since = {}
    committed = draft = last_done = ""
    for line in events:
        sec, payload = line.split(" ", 1)
        event = json.loads(payload)
        if event.get("role") != role:
            continue
        if event["event"] == "delta":
            draft += event["text"]
        elif event["event"] == "done":
            final = event["text"].strip()
            if not draft and final == last_done:
                continue
            committed += (final or draft.strip()) + " "
            draft, last_done = "", final
        else:
            continue
        text = committed + draft
        for key, pattern in patterns.items():
            hits = pattern.finditer(text)
            hit = next(hits, None)
            if hit is None or next(hits, None) is not None:
                since.pop(key, None)
                continue
            # Finals often insert spaces within Korean phrases and units.
            # If the regex still matches, this is not a newly arrived cue.
            token = "".join(hit[0].casefold().split())
            if key not in since or since[key][0] != token:
                since[key] = (token, round(float(sec) * 1000))
    return {key: since[key][1] if key in since else None for key in checks}


def score(case, record):
    rows = [pair[2:] for pair in record["rows"]]
    checks = {}
    for label, (original, translated) in case["checks"].items():
        src = {i for i, (a, _) in enumerate(rows) if re.search(original, a, re.I)}
        dst = {i for i, (_, b) in enumerate(rows) if re.search(translated, b, re.I)}
        checks[label] = ("missing_both" if not src and not dst else
                         "missing_source" if not src else "missing_target" if not dst else
                         "ambiguous" if len(src) > 1 or len(dst) > 1 else
                         "same" if src == dst else "split")
    # Flag for review, never suppress output. Proper nouns can be legitimate.
    wrong_script = (r"[가-힣]" if case["target"] == "en" else
                    r"\b(?:[A-Za-z]+\s+){3}[A-Za-z]+\b")
    connect = record.get("connect_ms")
    arrival = [connect + t if connect is not None and t is not None else None
               for t in record["received_ms"]]
    return dict(id=case["id"], target=case["target"], checks=checks,
                connect_ms=connect, from_start_ms=arrival,
                first_ms=record["first_ms"], received_ms=record["received_ms"],
                events=record["events"],
                moved=record["moved"], rows=len(rows),
                unpaired=sum(not a or not b for a, b in rows),
                longest=max((len(a) for a, _ in rows), default=0),
                script_review=any(re.search(wrong_script, b) for _, b in rows))


def distribution(raw):
    values = sorted(v for v in raw if v is not None)
    return dict(median=statistics.median(values) if values else None,
                p95=values[math.ceil(.95 * len(values))-1] if values else None,
                missing=len(raw)-len(values))


def cue_summary(items):
    """Signed receipt gap, not speech-to-caption latency. Word order can reverse."""
    lags, first, last, growth = [], [], [], []
    for item in items:
        source, lag = item["source_cues_ms"], item["cue_lag_ms"]
        lags.extend(lag.values())
        # Compare only distinct source timestamps within the same clip.
        # Simultaneous matches at either end have no intrinsic ordering.
        times = [source[k] for k, v in lag.items() if v is not None]
        if len(set(times)) < 2:
            first.append(None)
            last.append(None)
            growth.append(None)
            continue
        for at, output in ((min(times), first), (max(times), last)):
            output.append(statistics.median(v for k, v in lag.items()
                                            if v is not None and source[k] == at))
        growth.append(last[-1] - first[-1])
    return dict(checks=len(lags), pairs=sum(x is not None for x in lags),
                all_ms=distribution(lags), first_ms=distribution(first),
                last_ms=distribution(last), last_minus_first_ms=distribution(growth))


def summarize(items):
    def latency(index=None, goal=None, key="received_ms"):
        raw = [x[key] if index is None else x[key][index] for x in items]
        stats = distribution(raw)
        if goal is not None:
            stats["within_goal"] = sum(v is not None and v <= goal for v in raw)
        return stats

    checks = [(k, v) for x in items for k, v in x["checks"].items()]
    numbers = [v for k, v in checks if k.startswith("#")]
    summary = dict(clips=len(items), source_ms=latency(0, 1000), target_ms=latency(1, 2000),
                   connect_ms=latency(key="connect_ms"),
                   from_start_source_ms=latency(0, key="from_start_ms"),
                   from_start_target_ms=latency(1, key="from_start_ms"),
                   first_caption_ms=latency(1, 2000, "first_ms"),
                   checks=len(checks), same=sum(v == "same" for _, v in checks),
                   split=sum(v == "split" for _, v in checks),
                   ambiguous=sum(v == "ambiguous" for _, v in checks),
                   missing=sum(v.startswith("missing") for _, v in checks),
                   number_checks=len(numbers), number_pairs=sum(v in ("same", "split") for v in numbers),
                   script_review=[x["id"] for x in items if x["script_review"]],
                   **{key: sum(x[key] for x in items) for key in ("events", "rows", "unpaired", "moved")})
    timings = [x.get("startup_phases_ms", {}) for x in items]
    if any(timings):
        summary["startup_phases_ms"] = {
            k: distribution([m.get(k) for m in timings]) for k in sorted(set().union(*timings))}
    if all("cue_lag_ms" in x for x in items):
        summary["cue_lag"] = cue_summary(items)
    return summary


def paired_latency(values):
    """Use the same clips for both medians. Missing timestamps aren't zero."""
    pairs = [(old, new) for old, new in values if old is not None and new is not None]
    changes = [new - old for old, new in pairs]
    return dict(pairs=len(pairs), excluded=len(values) - len(pairs),
                baseline_ms=statistics.median(a for a, _ in pairs) if pairs else None,
                candidate_ms=statistics.median(b for _, b in pairs) if pairs else None,
                median_delta_ms=statistics.median(changes) if pairs else None,
                faster=sum(d < 0 for d in changes), slower=sum(d > 0 for d in changes),
                tied=changes.count(0))


def review_flags(before, after):
    """Report losses per clip. A gain elsewhere must not hide a lost cue."""
    flags = []
    for index, field in enumerate(("source", "target")):
        if after["received_ms"][index] is None:
            flags.append("missing_" + field)
    for name, prior in before["checks"].items():
        now = after["checks"][name]
        if prior == now:
            continue
        if (prior == "same" or now == "split"
                or (now.startswith("missing") and not prior.startswith("missing"))
                or (prior == "split" and now == "ambiguous")
                or (prior in ("missing_source", "missing_target") and now.startswith("missing"))):
            flags.append(f"{name}/{prior}_to_{now}")
    if after.get("script_review") and not before.get("script_review"):
        flags.append("script_review")
    if after.get("unpaired", 0) > before.get("unpaired", 0):
        flags.append("more_unpaired_rows")
    return flags


def compare(baseline, candidate):
    """Compare independent sessions by clip and language, never by file order."""
    def index(items):
        by_id = {(x["id"], x["target"]): x for x in items}
        if len(items) != len(by_id):
            raise ValueError("Duplicate clip in comparison")
        return by_id

    old, new = index(baseline), index(candidate)
    if not old or old.keys() != new.keys():
        raise ValueError("Both runs must cover the same clips and target languages")

    def group(keys):
        pairs = [(old[k], new[k]) for k in keys]
        result = {"clips": len(pairs),
                  "connect": paired_latency([(a["connect_ms"], b["connect_ms"]) for a, b in pairs])}
        for idx, field in enumerate(("source", "target")):
            for label, clock in ((field, "received_ms"), ("from_start_" + field, "from_start_ms")):
                result[label] = paired_latency([(a[clock][idx], b[clock][idx]) for a, b in pairs])
        changed = []
        for a, b in pairs:
            if a["checks"].keys() != b["checks"].keys():
                raise ValueError("Different checks for the same clip")
            for name, status in a["checks"].items():
                if status != b["checks"][name]:
                    changed.append(dict(id=a["id"], check=name, baseline=status,
                                        candidate=b["checks"][name]))
        result["changed_checks"] = changed
        result["needs_review"] = [dict(id=b["id"], reason=flag)
                                  for a, b in pairs for flag in review_flags(a, b)]
        for field in ("target_cues_ms", "cue_lag_ms"):
            if all(field in item for pair in pairs for item in pair):
                result[field.removesuffix("_ms")] = paired_latency([
                    (a[field][name], b[field][name])
                    for a, b in pairs for name in a["checks"]
                ])
        return result

    return {"all": group(old), **{target: group([k for k in old if k[1] == target])
                                  for target in sorted({k[1] for k in old})}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, help="directory of <id>.log traces")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--baseline", type=Path, metavar="DIR",
                      help="compare against an existing trace directory without sending audio")
    mode.add_argument("--send-public-audio", type=Path, metavar="DIR",
                        help="send verified <id>.wav clips to Codex Live using ChatGPT login")
    parser.add_argument("--only", nargs="+", choices=[c["id"] for c in CASES])
    args = parser.parse_args()
    cases = [c for c in CASES if not args.only or c["id"] in args.only]
    logs = args.logs.resolve()
    if args.send_public_audio:
        capture(cases, args.send_public_audio, logs)
    items = replay(cases, logs)
    totals = {k: summarize([x for x in items if x["target"] == k])
              for k in sorted({x["target"] for x in items})}
    result = dict(summary=totals, samples=items)
    if args.baseline:
        baseline = replay(cases, args.baseline.resolve())
        result["comparison"] = compare(baseline, items)
        result["baseline"] = {k: summarize([x for x in baseline if x["target"] == k])
                              for k in totals}
    print(json.dumps(result, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
