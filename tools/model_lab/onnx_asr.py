"""Screen pinned CPU recognizers on isolated clips without enabling them in the app."""

import argparse
import json
import subprocess
import sys
import time
import wave
from contextlib import contextmanager
from pathlib import Path

from . import sherpa
from .clips import clips, incomplete, summarize
from .manifest import RESEARCH, ROOT, Invalid, require
from .pool import verify


@contextmanager
def recognizer(name, root, threads, sdk):
    require(1 <= threads <= 8, "Choose 1 to 8 threads")
    require(RESEARCH.get(name, {}).get("route") == "onnx", "Unknown ONNX checkpoint")
    verify(root, name)
    folder = root / RESEARCH[name]["path"]
    if name == "cohere2nano":
        from . import cohere_probe

        with cohere_probe.probe(sdk, folder, threads) as transcribe:
            yield transcribe, cohere_probe.VERSION
        return
    require(sdk is None, "--cohere-sdk is only for Cohere v2")
    sdk = sherpa.stable()
    config = {"provider": "cpu", "num_threads": threads}
    engine = sdk.OfflineRecognizer
    if name == "sensevoiceint8":
        model = engine.from_sense_voice(
            model=str(folder / "model.int8.onnx"),
            tokens=str(folder / "tokens.txt"),
            language="auto",
            use_itn=True,
            **config,
        )
    elif name == "qwen06int8":
        model = engine.from_qwen3_asr(
            conv_frontend=str(folder / "conv_frontend.onnx"),
            encoder=str(folder / "encoder.int8.onnx"),
            decoder=str(folder / "decoder.int8.onnx"),
            tokenizer=str(folder / "tokenizer"),
            **config,
        )
    else:
        raise Invalid("No CPU adapter for this model")

    def transcribe(samples):
        stream = model.create_stream()
        stream.accept_waveform(16000, samples)
        model.decode_stream(stream)
        return stream.result.text

    yield transcribe, sdk.__version__


def decode(engine, pcm):
    import numpy

    samples = numpy.frombuffer(pcm, dtype="<i2").astype(numpy.float32) / 32768
    start = time.perf_counter()
    return engine(samples), time.perf_counter() - start


def screen(engine, cases):
    return summarize(cases, lambda lang, batch: (decode(engine, pcm) for pcm in batch))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("name", choices=[k for k, v in RESEARCH.items() if v["route"] == "onnx"])
    parser.add_argument("clips", type=Path)
    parser.add_argument("--root", type=Path, default=ROOT / ".local/model-lab")
    parser.add_argument("--threads", type=int, default=2)
    parser.add_argument("--cohere-sdk", type=Path)
    args = parser.parse_args(argv)
    try:
        with recognizer(args.name, args.root, args.threads, args.cohere_sdk) as (
            engine,
            runtime,
        ):
            report = screen(engine, clips(args.clips))
        report.update(
            mode="final_only",
            model_sha256=sorted(RESEARCH[args.name]["files"].values()),
            candidate=args.name,
            revision=RESEARCH[args.name]["revision"],
            runtime=runtime,
            threads=args.threads,
            provider="cpu",
        )
        print(json.dumps(report))
        return int(incomplete(report))
    except Invalid as error:
        print(error, file=sys.stderr)
    except (
        OSError,
        ValueError,
        ImportError,
        TypeError,
        AttributeError,
        KeyError,
        RuntimeError,
        subprocess.SubprocessError,
        EOFError,
        wave.Error,
    ):
        print(
            "Check the offline environment, local assets and clip manifest",
            file=sys.stderr,
        )
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
