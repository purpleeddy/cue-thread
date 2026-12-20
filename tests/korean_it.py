"""Check Korean IT meeting replays without sending any audio to a service."""

import argparse
import hashlib
import subprocess
import wave
import json
import re
from pathlib import Path

MANIFEST = Path(__file__).with_name("fixtures") / "korean_it.json"


# These are targeted alarms, not a general translation accuracy metric.
# Keep both input and output checks: a good transcript can still be mistranslated.
RULES = {
    "6y_lR3yjg7k": {
        "idle": (r"아이들\s*상태|idle", r"\bidle\b"),
        "cores": (r"(?:십이|(?<![\d.,])12)[ -]*(?:코어|cores?\b)", r"\b(?:12|twelve)[ -]*cores?\b"),
        "memory": (
            r"(?:백이십팔|(?<!\d)128)\s*(?:기가|gb)",
            r"\b(?:128|one hundred (?:and )?twenty[ -]eight)[ -]*(?:gb|gigabytes?|gigs?)\b",
        ),
        "duration": (r"(?:십오|(?<!\d)15)\s*분", r"\b(?:15|fifteen)[ -]*min(?:ute)?s?\b"),
    },
    "G7yn-oqYcUA": {
        "qa": (r"QA|큐에이", r"\bqa\b|quality assurance"),
        "lag": (r"렉|래그|지연|버벅", r"\b(?:lag|delay|stutter|slowdown)"),
        "repaints": (r"리페인트.{0,20}500", r"repaint.{0,30}\b500\b|\b500\b.{0,30}repaint"),
    },
    "7lOahOMThrA": {
        "cloudflare": (r"클라우드\s*플레어|cloudflare", r"\bcloudflare\b"),
        "lambda": (r"람다|lambda", r"\blambda\b"),
        "active-active": (r"(?:액티브|active)[ -]*(?:액티브|active)", r"\bactive[ -]active\b"),
    },
    "rxurfKT2lD8": {
        "service-mesh": (r"서비스\s*[매메]시|service mesh", r"\bservice[ -]mesh\b"),
        "low-correlation": (r"상관관계가\s*낮", r"lowest correlation|weakest correlation|correlation (?:is|was) (?:the )?(?:lowest|weakest)"),
        "metrics": (r"메트릭|매트릭|metrics?", r"\bmetrics?\b"),
    },
    "5OUS8uEwpR8": {
        "device-environment": (r"디바이스\s*환경|기기\s*환경", r"device (?:environment|landscape|ecosystem|configuration)"),
    },
    "UhnERp2AYRo": {
        "delay": (r"(?:오|5)\s*분", r"\b(?:5|five)[ -]*minutes?\b"),
        "baemin": (r"배민|baemin", r"bae[ -]?min"),
    },
    "NKbmLyWlVpg": {
        "outage": (r"장애", r"\b(?:outage|incident|failure|disruption|fault|service interruption)"),
    },
    "trAtxluzj-g": {
        "soa": (r"서비스\s*지향", r"service[ -]oriented architecture"),
    },
    "HI0fPiZpniY": {
        "instances": (r"인스턴스\s*(?:열|10)\s*대", r"\b(?:10|ten)[ -]*instances?\b"),
        "hour": (r"(?:한|1)\s*시간", r"\b(?:1|one|an)[ -]*hour\b"),
    },
}


def check_case(case, rows):
    if case["reference"] == "music":
        return {"no-captions": not rows}
    checks = {
        "complete": bool(rows) and all(
            row["status"] == "final" and row["target_text"].strip() for row in rows
        ),
        "no-hangul": not any(re.search("[가-힣]", row["target_text"]) for row in rows),
    }
    for label, patterns in RULES[case["id"]].items():
        for field, pattern in zip(("source_text", "target_text"), patterns, strict=True):
            checks[f"{label}/{field}"] = any(
                re.search(pattern, row[field], re.I) for row in rows
            )
    return checks


def verify_audio(path, case):
    frames = case["duration_ms"] * 16
    with wave.open(str(path)) as wav:
        if (wav.getframerate(), wav.getnchannels(), wav.getsampwidth(), wav.getnframes()) != (
            16000, 1, 2, frames
        ):
            raise ValueError(f"{path}: expected 16 kHz mono PCM16 and {frames} frames")
        pcm = wav.readframes(frames)
    if len(pcm) != frames * 2 or hashlib.sha256(pcm).hexdigest() != case["pcm_sha256"]:
        raise ValueError(f"{path}: wrong PCM excerpt")


def check_summary(summary, duration_ms):
    if not summary["completed"] or summary["audio_ms"] != duration_ms:
        raise ValueError("Incomplete replay or wrong duration")
    for field in ("asr_error", "decode_error", "caption_dropped", "stop_timed_out",
                  "pending_translations", "pending_speakers", "speaker_notice"):
        if summary[field]:
            raise ValueError(f"Unusable replay: {field}")
    audio = summary["audio"]
    if audio["overwritten_unconsumed_samples"] or audio["unavailable_reads"]:
        raise ValueError("Audio loss during replay")


def music_preview(events, intervals):
    return any(
        event["event"] == "caption" and event.get("visibility") == "ui_tick"
        and event.get("target_text", "").strip()
        and any(start < event["source_end_ms"] <= end for start, end in intervals)
        for event in events
    )


def check_music_transition(audio, folder):
    """Verify the composite described in ARCHITECTURE.md, including temporary UI text."""
    verify_audio(audio, {
        "duration_ms": 29090,
        "pcm_sha256": "c9322621100a8587dd49a8d515466f11ff1cc51407b1cfcfd69e3e657e98a1f5",
    })
    summary = json.loads((folder / "summary.json").read_text())
    check_summary(summary, 29090)
    if summary["target"] != "en" or summary["recognition"] != "auto":
        raise ValueError("Expected automatic recognition and English output")
    with (folder / "events.jsonl").open() as events:
        preview = music_preview(map(json.loads, events), [(0, 5200), (13240, 18440)])
    rows = [json.loads(line) for line in (folder / "captions.jsonl").read_text().splitlines()]
    if len(rows) != summary["caption_count"]:
        raise ValueError("Caption count mismatch")
    hardware = check_case({"id": "6y_lR3yjg7k", "reference": "manual"}, rows)
    return {
        "no-music-preview": not preview,
        "no-music-final": not any(
            row["end_ms"] <= 5200 or 13240 < row["end_ms"] <= 18440 for row in rows
        ),
        "english-preserved": any(
            "Wikimedia" in row["target_text"] and row["source_text"] == row["target_text"]
            for row in rows
        ),
        **{k: v for k, v in hardware.items() if not k.startswith("idle/")},
    }


def score(audio, results, binary=None):
    report = {}
    cases = json.loads(MANIFEST.read_text())
    for case in cases:
        verify_audio(audio / (case["id"] + ".wav"), case)
    if binary:
        results.mkdir(mode=0o700, parents=True, exist_ok=False)
    for case in cases:
        key = case["id"]
        folder = results / key
        if binary:
            subprocess.run([
                binary.resolve(), "--eval-meeting", (audio / f"{key}.wav").resolve(),
                "--target", "en", "--recognition", "auto", "--stop-at-eof",
                "--out", folder.resolve(),
            ], check=True)
        summary = json.loads((folder / "summary.json").read_text())
        check_summary(summary, case["duration_ms"])
        if summary["target"] != "en" or summary["recognition"] != "auto":
            raise ValueError(f"{key}: expected automatic recognition and English captions")
        rows = [json.loads(line) for line in (folder / "captions.jsonl").read_text().splitlines()]
        if len(rows) != summary["caption_count"]:
            raise ValueError(f"{key}: caption count mismatch")
        report[key] = check_case(case, rows)
        if case["reference"] == "music":
            with (folder / "events.jsonl").open() as events:
                report[key]["no-preview"] = not music_preview(
                    map(json.loads, events), [(0, case["duration_ms"])]
                )
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audio", type=Path)
    parser.add_argument("results", type=Path)
    parser.add_argument("--strict", action="store_true", help="Fail if any alarm fires")
    parser.add_argument("--binary", type=Path, help="Replay into a new results directory")
    parser.add_argument("--transition", nargs=2, type=Path, metavar=("WAV", "RESULTS"),
                        help="Also check an existing music/English/music/Korean replay")
    args = parser.parse_args()
    report = score(args.audio, args.results, args.binary)
    if args.transition:
        report["transition"] = check_music_transition(*args.transition)
    print(json.dumps(report, indent=2))
    if args.strict and not all(all(case.values()) for case in report.values()):
        raise SystemExit(1)
