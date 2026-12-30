"""Prepare one public reply set for model_lab.quick --stage asr --all-cases."""

import hashlib
import json
import re
from pathlib import Path
from tempfile import TemporaryDirectory

from . import manifest as spec
from .manifest import require

FIXTURES = spec.ROOT / "tests/fixtures"
LANGUAGES = {"meeting-public": "en", "meeting-committee": "ko", "it_round4": "ko", "it_generalization": "ko"}


def excerpts(recordings, *, extended=False):
    require(type(extended) is bool, "Invalid reply set")
    group = "extended" if extended else "original"
    seen = set()
    for item in spec.load(FIXTURES / "short-replies.json")[group]:
        fixture, video = item["fixture"], item["video"]
        require(fixture in LANGUAGES and video in recordings, "Missing public reply fixture")
        sources = spec.load(FIXTURES / f"{fixture}.json")
        matches = [row for row in sources if row.get("video", row["id"]) == video]
        require(len(matches) == 1 and matches[0]["split"] == "development", "Expected one development recording")
        audio = spec.read_pcm({"audio": Path(recordings[video]), "pcm_sha256": matches[0]["pcm_sha256"]})
        for reply in item["replies"]:
            start, end = reply["start_ms"], reply["end_ms"]
            require(
                type(start) is int
                and type(end) is int
                and 0 <= start < end <= len(audio) // 32
                and 400 <= end - start <= 640,
                "Invalid short reply interval",
            )
            pcm = audio[start * 32 : end * 32]
            sha = hashlib.sha256(pcm).hexdigest()
            require(sha == reply["pcm_sha256"] and sha not in seen, "Changed or duplicate reply PCM")
            seen.add(sha)
            text = reply["text"]
            require(isinstance(text, str) and all(w.isalpha() for w in text.split(" ")), "Invalid reply reference")
            # Score the whole reply, allowing conventional spelling and punctuation.
            literal = r"[ \t]+".join(map(re.escape, text.split()))
            phrase = {"Okay": r"(?:OK(?:ay)?|O\.K\.)", "네네": r"네[\s,.!?…]*네"}.get(text, literal)
            yield pcm, {
                "id": f"{video}-{start}",
                "group": video,
                "split": "development",
                "condition": "short_reply_extended" if extended else "short_reply",
                "source": LANGUAGES[fixture],
                "target": "en",
                "recognition": "auto",
                "pcm_sha256": sha,
                "turns": [{"start_ms": 0, "end_ms": end - start, "text": text}],
                # ASR checks only the source field of the paired rule.
                "checks": [{"turn": 0, "source": rf"^\s*{phrase}[,.!?…]*\s*\Z", "target": r"\S"}],
            }
    require(len(seen) == (8 if extended else 9), "Incomplete short reply set")


def build(output, recordings, models, *, extended=False):
    """Use only the original nine or, with extended=True, only the eight extra replies."""
    output = Path(output)
    require(not output.exists(), "Choose a new directory for the short replies")
    data = {
        "models": {name: str(Path(models[name]).absolute()) for name in ("wsmall", "wsmallq8")},
        "baseline": {"asr": "wsmall"},
        "candidates": {"wsmallq8": {"asr": "wsmallq8"}},
        "cases": [],
    }
    with TemporaryDirectory(dir=output.parent) as tmp:
        folder = Path(tmp) / "replies"
        folder.mkdir(mode=0o700)
        for n, (pcm, case) in enumerate(excerpts(recordings, extended=extended), 1):
            case["audio"] = f"{n:02}.pcm"
            (folder / case["audio"]).write_bytes(pcm)
            data["cases"].append(case)
        (folder / "manifest.json").write_text(json.dumps(data, ensure_ascii=False) + "\n", encoding="utf-8")
        folder.rename(output)
    return output / "manifest.json"
