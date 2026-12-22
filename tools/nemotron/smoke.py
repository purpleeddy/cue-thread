"""Exercise an explicit local checkpoint on two development fixtures, offline."""

import argparse
from base64 import b64encode
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
import wave


FIXTURES = Path(__file__).resolve().parents[2] / "tests/fixtures"
RATE = 16_000


def fixture(path, manifest, identifier, suite=None):
    rows = json.loads((FIXTURES / manifest).read_text(encoding="utf-8"))
    (row,) = (r for r in rows if r["id"] == identifier and r.get("suite") == suite)
    with wave.open(str(path)) as wav:
        assert (wav.getnchannels(), wav.getframerate(), wav.getsampwidth()) == (1, RATE, 2)
        pcm = wav.readframes(wav.getnframes())
    assert row["split"] == "development" and hashlib.sha256(pcm).hexdigest() == row["pcm_sha256"]
    # The English development fixture is 36 seconds. Only its first
    # source check falls in the 12 seconds used for this two-lane smoke.
    checks = row["checks"][:1] if suite == "fresh" else row["checks"]
    return pcm[:12 * RATE * 2], [pair[0] for pair in checks]


def smoke(binary, model, clips):
    command = [str(binary.resolve()), "--recognizer", "qwen", str(model.absolute())]
    if sys.platform == "darwin":
        command[:0] = ["/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)(deny network*)"]
    start = time.monotonic()
    with subprocess.Popen(
        command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8",
        env=dict(os.environ, CUETHREAD_BILINGUAL="1", CUETHREAD_FIXED_KOREAN="0"),
    ) as worker:
        hello = json.loads(worker.stdout.readline())
        assert hello == {"ready": True}, hello
        loaded = time.monotonic()
        rid = 0

        def request(op, channel, error=False, **kwargs):
            nonlocal rid
            rid += 1
            frame = dict(id=rid, op=op, channel=channel, **kwargs)
            print(json.dumps(frame), file=worker.stdin, flush=True)
            result = json.loads(worker.stdout.readline())
            assert result["id"] == rid and ("error" in result) == error, result
            return result

        for lane in (0, 1):
            request("stream_start", lane)
        oversized = b64encode(bytes((RATE + 1) * 2)).decode()
        request("stream_append", 0, error=True, pcm_s16le=oversized, finish=False)
        request("stream_append", 0, pcm_s16le="AAA=", finish=False)
        request("stream_discard", 0)
        request("stream_append", 0, error=True, pcm_s16le="", finish=True)
        request("stream_start", 0)
        started = time.monotonic()
        first_ms = [None, None]
        step = RATE // 5 * 2
        for offset in range(0, len(clips[0][0]), step):
            for lane, (pcm, _) in enumerate(clips):
                data = b64encode(pcm[offset:offset + step]).decode()
                reply = request("stream_append", lane, pcm_s16le=data, finish=False, behind=lane == 1)
                assert not reply["is_final"] and not reply["windowed"]
                assert 0 <= reply["pending_samples"] < RATE
                if reply["text"] and first_ms[lane] is None:
                    first_ms[lane] = (offset + step) * 1000 // (2 * RATE)
        final = []
        for lane, (_, checks) in enumerate(clips):
            reply = request("stream_append", lane, pcm_s16le="", finish=True)
            assert first_ms[lane] is not None
            assert reply["is_final"] and reply["pending_samples"] == 0
            text = reply["text"]
            assert text and text == reply["stable_text"] and not reply["rejected"]
            assert re.search(r"[A-Za-z]" if lane == 0 else r"[가-힣]", text)
            final.append(dict(first_audio_ms=first_ms[lane], text=text,
                              anchors=[bool(re.search(c, text, re.I)) for c in checks]))
            request("stream_append", lane, error=True, pcm_s16le="", finish=True)
        elapsed = time.monotonic() - started
        # Verify the one-shot path independently of the timed streaming run.
        # A live but empty lane must remain empty across this separate decode.
        request("stream_start", 1)
        audio = b64encode(clips[0][0]).decode()
        single = request("recognize", 0, pcm_s16le=audio)
        assert single["text"] == final[0]["text"]
        empty = request("stream_append", 1, pcm_s16le="", finish=True)
        assert empty["rejected"] and not empty["text"] and empty["pending_samples"] == 0
        worker.stdin.close()
        status = worker.wait(timeout=10)
        assert status == 0
    duration = sum(len(pcm) for pcm, _ in clips) / (2 * RATE)
    print(json.dumps(dict(model=model.name, load_seconds=round(loaded - start, 3),
                          audio_seconds=duration, decode_seconds=round(elapsed, 3),
                          rtf=round(elapsed / duration, 3), lanes=final), ensure_ascii=False))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("binary", "model", "english", "korean"):
        parser.add_argument(arg, type=Path)
    args = parser.parse_args()
    smoke(args.binary, args.model, (
        fixture(args.english, "meeting-public.json", "01", "fresh"),
        fixture(args.korean, "it_generalization.json", "TkYm33_9ZoQ"),
    ))
