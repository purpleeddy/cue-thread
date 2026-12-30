"""Offline pairwise speaker diagnostics on pinned public excerpts.

Pass the stock ResNet34 file, a directory with WeSpeaker exports and
the release checksum.txt, then the three public fixture directories.
Run with one CPU thread. This does not run the app, label a timeline or
qualify a model for deployment.
"""

import argparse
import hashlib
import json
import math
import sys
import wave
from itertools import combinations
from pathlib import Path

from . import sherpa
from .manifest import CATALOG, Invalid, digest, label, load, parse, read_pcm, require

DIMENSION = 256
MATCH = 0.55  # src/speakers.rs MATCH_THRESHOLD only, without profile or margin logic
RELEASE = "speaker-recongition-models"
SOURCE = f"https://github.com/k2-fsa/sherpa-onnx/releases/download/{RELEASE}/checksum.txt"
CONTROL = CATALOG["speaker"]["files"][0]
WATCH = load(Path(__file__).with_name("watch.json"))["releases"][RELEASE]["assets"]
CHECKSUM = WATCH["checksum.txt"]["sha256"]
CAM = ("wespeaker_en_voxceleb_CAM++.onnx", "wespeaker_en_voxceleb_CAM++_LM.onnx")
RESNET = tuple(name for name in WATCH if name.startswith("wespeaker_en_voxceleb_resnet"))

# SHA-256 of each public manifest, which in turn pins its PCM and reference.
# AMI Mix-Headset manual 1.6.2, IS1009a 41.1–121.1 s and ES2004a 0–56 s,
# plus six LibriSpeech test-clean utterances from three recurring readers.
PUBLIC = {
    "ami": "d1fbca61ecf72543ceda2d7a4fdf37bb8f580edc1002dfb10c694b146cd7de20",
    "es": "b90570e5fcc86553ff3689c2cfc38d3adacce6301358bb9e141eb7ce7dfcab56",
    "clean": "58d041a998f84a8e1ccfc5c644768ed929ef472633a1858a44da45684a73751d",
}


def windows(rows):
    """Keep one 1.3–4 s window per turn, excluding every overlapping interval."""
    intervals = sorted((r["start_ms"], r["end_ms"], r["speaker"]) for r in rows)
    for i, (start, end, speaker) in enumerate(intervals):
        gaps = []
        cursor = start
        for j, (left, right, _) in enumerate(intervals):
            if j == i or right <= cursor or left >= end:
                continue
            if left > cursor:
                gaps.append((left - cursor, cursor))
            cursor = max(cursor, right)
        gaps.append((end - cursor, cursor))
        duration, offset = max(gaps, key=lambda gap: gap[0])
        if duration >= 1300:
            yield speaker, offset, offset + min(4000, duration)


def fixtures(folders):
    clips = {}
    for folder in folders:
        manifest = (folder / "manifest.json").read_bytes()
        sha = hashlib.sha256(manifest).hexdigest()
        require(sha in PUBLIC.values(), "Expected a pinned public speaker manifest")
        (case,) = parse(manifest)
        name = case["id"]
        require(PUBLIC[name] == sha and name not in clips, "Duplicate or mismatched excerpt")
        pcm = read_pcm({**case, "audio": folder / f"{name}.wav"})
        ref = (folder / f"{name}.ref").read_bytes()
        require(hashlib.sha256(ref).hexdigest() == case["ref_sha256"], "Reference SHA-256 mismatch")
        rows = [parse(line) for line in ref.splitlines()]
        clips[name] = [(label, pcm[a * 32 : b * 32]) for label, a, b in windows(rows)]
    require(clips.keys() == PUBLIC.keys(), "Supply all three public excerpts")
    return clips


def checksums(root):
    raw = (root / "checksum.txt").read_bytes()
    require(hashlib.sha256(raw).hexdigest() == CHECKSUM, "Unexpected release checksum list")
    return dict(line.split() for line in raw.decode().splitlines())


def verify(path, meta, sha):
    require(
        not path.is_symlink()
        and path.is_file()
        and path.stat().st_size == meta["size"]
        and sha == meta["sha256"]
        and digest(path) == sha,
        "Speaker model size or SHA-256 mismatch",
    )


def embedding(extractor, pcm):
    import numpy as np

    samples = np.frombuffer(pcm, dtype="<i2").astype(np.float32) / 32768
    require(14400 <= len(samples) <= 192000 and np.mean(samples**2) >= 0.0005**2, "Rejected PCM")
    stream = extractor.create_stream()
    stream.accept_waveform(16000, samples)
    stream.input_finished()
    require(extractor.is_ready(stream), "Speaker extractor rejected a public window")
    vector = np.asarray(extractor.compute(stream), dtype=np.float64)
    norm = np.linalg.norm(vector)
    require(vector.shape == (extractor.dim,) and math.isfinite(norm) and norm >= 1e-6, "Invalid embedding")
    return vector / norm


def pairs(examples):
    """Compare unordered pairs inside exactly one recording."""
    same, different = [], []
    for (a, x), (b, y) in combinations(examples, 2):
        score = math.fsum(i * j for i, j in zip(x, y, strict=True))
        (same if a == b else different).append(score)
    require(same and different, "Need repeated speakers and impostor pairs")
    return {
        "speakers": len({label for label, _ in examples}),
        "windows": len(examples),
        "same_pairs": len(same),
        "false_rejects": sum(s < MATCH for s in same),
        "min_same": min(same),
        "different_pairs": len(different),
        "false_accepts": sum(s >= MATCH for s in different),
        "max_different": max(different),
    }


def reader_windows(path):
    """Use both lengths on exactly the same set of isolated utterances."""
    groups, seen = {}, set()
    with path.open(encoding="utf-8") as inputs:
        for line in inputs:
            case = parse(line)
            require(case["split"] == "development", "Expected development audio")
            group, speaker = label(case["group"]), label(case["speaker"])
            pcm = read_pcm({**case, "audio": path.parent / case["audio"]})
            sha = case["pcm_sha256"]
            require(sha not in seen and len(pcm) >= 4 * 32000, "Duplicate or short utterance")
            seen.add(sha)
            for ms in (1500, 4000):
                start = len(pcm) // 4 * 2 - 16 * ms
                groups.setdefault(f"{group}_{ms}", []).append((speaker, pcm[start : start + 32 * ms]))
    require(groups, "Missing reader examples")
    return groups


def compare(extractor, examples):
    return pairs([(label, embedding(extractor, pcm)) for label, pcm in examples])


def evaluate(control, root, folders, *, resnet=False, readers=None):
    checks = checksums(root)
    clips = fixtures(folders)
    extra = reader_windows(readers) if readers else {}
    candidates = CAM + RESNET if resnet else CAM
    paths = {CONTROL["path"]: control, **{name: root / name for name in candidates}}
    excluded = {}
    for variant in ("titanet_small", "titanet_large"):
        name = f"nemo_en_{variant}.onnx"
        excluded[name] = {
            "sha256": checks[name],
            "documented_dimension": 192,
            "source": f"https://catalog.ngc.nvidia.com/orgs/nvidia/teams/nemo/models/{variant}",
            "reason": "Documented dimension incompatible with worker. No weights loaded.",
        }
    for name, path in paths.items():
        verify(path, CONTROL if name == CONTROL["path"] else WATCH[name], checks[name])

    sdk = sherpa.stable()
    measured = {}
    for name, path in paths.items():
        config = sdk.SpeakerEmbeddingExtractorConfig(model=str(path), num_threads=1, provider="cpu")
        extractor = sdk.SpeakerEmbeddingExtractor(config)
        require(extractor.dim == (512 if name in CAM else DIMENSION), "Unexpected dimension")
        measured[name] = {
            "sha256": checks[name],
            "dimension": extractor.dim,
            "dimension_matches": extractor.dim == DIMENSION,
            "released": name == CONTROL["path"],
            "recordings": {key: compare(extractor, clips[key]) for key in PUBLIC},
        }
        if extra:
            measured[name]["reader_controls"] = {key: compare(extractor, group) for key, group in extra.items()}
        del extractor
    return {
        "release": False,
        "metric": "Within-recording pair verification on reference windows, cosine >= threshold",
        "window": "First 1.3–4 s of the longest non-overlapping interval per annotated turn",
        "threshold": MATCH,
        "reader_manifest_sha256": digest(readers) if readers else None,
        "required_dimension": DIMENSION,
        "runtime": f"sherpa-onnx {sdk.__version__}, CPU, one thread",
        "weights": "WeSpeaker VoxCeleb, CC BY 4.0, converted by sherpa-onnx",
        "license_source": "https://github.com/wenet-e2e/wespeaker/blob/9ce7995648a281ba6ce6f4e7a33941672ef22779/docs/pretrained.md#model-license",
        "public_manifest_sha256": PUBLIC,
        "checksum_source": SOURCE,
        "checksum_sha256": CHECKSUM,
        "measured": measured,
        "excluded": excluded,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("control", type=Path)
    parser.add_argument("assets", type=Path)
    parser.add_argument("fixtures", type=Path, nargs=3)
    parser.add_argument("--resnet", action="store_true", help="Also compare pinned VoxCeleb ResNet LM exports")
    parser.add_argument("--readers", type=Path, help="Optional isolated public reader controls in JSONL")
    args = parser.parse_args(argv)
    try:
        result = evaluate(args.control, args.assets, args.fixtures, resnet=args.resnet, readers=args.readers)
        print(json.dumps(result, indent=2, allow_nan=False))
        return 0
    except Invalid as error:
        print(error, file=sys.stderr)
    except (OSError, ValueError, KeyError, ImportError, RuntimeError, wave.Error):
        print("Check local speaker assets, public excerpts and runtime", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
