#!/usr/bin/env python3
"""Opt-in real model regression/CPU benchmark using public official test clips.

No microphone, application interaction, recording, or audio playback. Downloads
the named public fixtures to memory and sends only those fixtures to the private
installed worker. Never run this check against meeting audio.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import io
import itertools
import json
import math
import os
import selectors
import statistics
import subprocess
import time
import urllib.request
import wave
from pathlib import Path

FIXTURES = {
    "fangjun-sr-1.wav": "33c24061180224d2350143ee19e3af031446995c676bd25996325d34bb20a4d5",
    "fangjun-sr-2.wav": "c9209ff0cc83cb3c30b3efb376cec6df93f33ceb0f3c1a8eb28fced7a8d08409",
    "fangjun-sr-3.wav": "5a5f2fc98cb95cde4e457c31349dcbd5cf7ec2567528aac11487aa3884795bd8",
    "leijun-sr-1.wav": "160a3d9bf5dd5038da8191b4430e1f3f751461613ae9489401b6b35a61b488ad",
    "leijun-sr-2.wav": "37a759c036f2520d143708dfe46d45901b38a0a6e621b52d6f1aef2c000d7fe0",
    "liudehua-sr-1.wav": "f39ebb7357d537009a9b7e59a6c9c0199f2204fcffb3c2d9d829a6961813eca1",
    "liudehua-sr-2.wav": "0f0afddb99d381a23c899f464864f692dc21190cebbd4edf4ff695e10a107c9c",
    "fangjun-test-sr-1.wav": "9175e523081bf6a630ce72a55b05f92148eaafaf58cbbbe743686cd81c50848e",
    "fangjun-test-sr-2.wav": "c55912144a28817a67d5eac806e5952ffcd29b82db3925f46d33df4c5f038907",
    "leijun-test-sr-1.wav": "36cda04ee4d10e38095de73b77c99e8e7c54347232967a9cde4cf54f7d496bab",
    "leijun-test-sr-2.wav": "84b85e7413b5348303a95bd78813e4d669b4dc70fa5a99990b9860ca6fda91e8",
    "leijun-test-sr-3.wav": "ef026f55e457780fc066b0f5d22d944e102690b2d77c7c0536e8d84f55a034a8",
    "liudehua-test-sr-1.wav": "a855706ad8e8253e341e3f65892c66d7dfb4bdc83675bcf38b863f2f8d167553",
    "liudehua-test-sr-2.wav": "2c9ba09e7fe9deca8bea0b67776c39665cad3a1036e7a8d3407d1e45e2ede23a",
}
BASE_URL = "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/"


def cosine(a, b):
    return sum(x * y for x, y in zip(a, b)) / math.sqrt(sum(x * x for x in a) * sum(x * x for x in b))


def read_result(process, timeout=30):
    with selectors.DefaultSelector() as selector:
        selector.register(process.stdout, selectors.EVENT_READ)
        if not selector.select(timeout):
            raise TimeoutError("Speaker worker response timed out")
    line = process.stdout.readline(24_001)
    if not line or len(line) > 24_000 or not line.endswith(b"\n"):
        raise RuntimeError("Invalid/broken worker output")
    return json.loads(line)


def main(root, seconds=12.0):
    if not 0.9 <= seconds <= 12:
        raise ValueError("Clip duration must be 0.9–12 seconds")
    manifest = json.loads((root / "active.json").read_bytes())
    release = root / "releases" / manifest["directory"]
    python = release / "runtime/bin/python3"
    worker = Path(__file__).resolve().with_name("speaker_worker.py")
    samples = {}
    for name, digest in FIXTURES.items():
        with urllib.request.urlopen(BASE_URL + name, timeout=30) as response:
            data = response.read(1_000_001)
        assert len(data) <= 1_000_000 and hashlib.sha256(data).hexdigest() == digest, name
        with wave.open(io.BytesIO(data)) as recording:
            assert (recording.getnchannels(), recording.getsampwidth(), recording.getframerate()) == (
                1,
                2,
                16_000,
            )
            samples[name] = recording.readframes(min(recording.getnframes(), int(seconds * 16_000)))
    started = time.monotonic()
    process = subprocess.Popen(
        [str(python), "-I", "-u", str(worker), "--model", str(release / manifest["model"])],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    try:
        hello = read_result(process)
        assert hello.get("ready") is True, hello
        cold_seconds = time.monotonic() - started
        vectors, latencies = {}, []
        request_id = 0

        def request(pcm):
            nonlocal request_id
            request_id += 1
            process.stdin.write(
                json.dumps(
                    {"id": request_id, "pcm_s16le": base64.b64encode(pcm).decode("ascii")}
                ).encode()
                + b"\n"
            )
            process.stdin.flush()
            result = read_result(process, timeout=5)
            assert result.get("id") == request_id, result
            return result

        for name, pcm in samples.items():
            started = time.monotonic()
            vector = request(pcm).get("embedding")
            elapsed = time.monotonic() - started
            assert vector and len(vector) == 256 and all(math.isfinite(x) for x in vector), name
            vectors[name] = vector
            latencies.append(elapsed)
        same, different = [], []
        for (a, av), (b, bv) in itertools.combinations(vectors.items(), 2):
            (same if a.split("-")[0] == b.split("-")[0] else different).append(cosine(av, bv))
        reference = {name: vector for name, vector in vectors.items() if "-test-" not in name}
        heldout = []
        for name, vector in vectors.items():
            if "-test-" in name:
                match = max(reference, key=lambda key: cosine(vector, reference[key]))
                heldout.append(name.split("-")[0] == match.split("-")[0])
        for invalid in (b"\0" * (2 * 16_000), b"\0" * 100):
            assert request(invalid).get("rejected") is True
        repeated = request(samples["fangjun-sr-1.wav"])["embedding"]
        assert cosine(repeated, vectors["fangjun-sr-1.wav"]) > 0.99999
        report = {
            "fixture_source": BASE_URL,
            "speakers": 3,
            "clips": len(samples),
            "max_clip_seconds": seconds,
            "cold_load_seconds": round(cold_seconds, 4),
            "median_embed_seconds": round(statistics.median(latencies), 4),
            "max_embed_seconds": round(max(latencies), 4),
            "same_cosine_range": [round(min(same), 4), round(max(same), 4)],
            "different_cosine_range": [round(min(different), 4), round(max(different), 4)],
            "heldout_correct": sum(heldout),
            "heldout_total": len(heldout),
            "runtime_survives_invalid_input": True,
        }
        print(json.dumps(report, indent=2), flush=True)
        assert min(same) > max(different), "Genuine/impostor scores overlap on the official fixtures"
        assert all(heldout), "Public held-out fixture identification failed"
    finally:
        process.kill()
        process.wait(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(
            os.environ.get(
                "CUETHREAD_SPEAKER_HOME",
                str(Path.home() / "Library/Application Support/CueThread/SpeakerModels"),
            )
        ),
    )
    parser.add_argument("--seconds", type=float, default=12.0)
    args = parser.parse_args()
    main(args.root, args.seconds)
