"""Compare two trusted local ct_whisper libraries with the same model, offline.

Run python3 tests/native/whisper_parity.py --baseline OLD --candidate NEW --model MODEL.
Use the unmodified 1.8.3 bridge as OLD. Each ABBA pass reuses one context for all
bundled clips. Run previews between full decodes to catch stale attention padding.
When available, the upstream diagnostics also check encoder reuse. Pass
--same-encoder when both libraries already reuse the encoder.
"""
import argparse
from array import array
from concurrent.futures import ProcessPoolExecutor
import ctypes as c
from multiprocessing import get_context
from pathlib import Path
import re
from statistics import median
from time import perf_counter_ns


def cases():
    def clip(suffix):
        path = Path(__file__).resolve().parents[2] / "support" / f"sample{suffix}.pcm"
        return array("f", (n / 32768 for n in array("h", path.read_bytes())))

    en, ko, en2, ko2 = map(clip, ("", "-ko-1", "-en-2", "-ko-2"))
    yield "warmup", "auto", en
    for name, audio in (("en1", en), ("ko1", ko), ("en2", en2), ("ko2", ko2)):
        yield name, "auto", audio
    yield "partial", "auto", ko[:19963]
    yield "longer", "auto", ko[:48765]
    yield "repeat", "auto", ko
    yield "mixed", "auto", en2 + ko2
    yield "silence", "auto", en[-6000:]  # Existing trailing padding.
    yield "short", "auto", en[:1400]     # Below the transcription threshold.
    for name, audio in (("en1", en), ("ko1", ko), ("en2", en2), ("ko2", ko2)):
        yield name, name[:2], audio
    yield "forced-ko", "ko", en2
    yield "forced-en", "en", ko2
    yield "partial-en", "auto", en[:37543]
    yield "multiwindow", "auto", en + ko + en2 + ko2 + en + ko
    yield "after-multi", "auto", ko2


def check_preview(ctx, decode, preview, retry, small, segments, silence):
    clips = {name: audio for name, mode, audio in cases() if mode == "auto"}
    rate = 16000

    def call(fn, audio, expected=0, *extra):
        pcm = (c.c_float * len(audio)).from_buffer(audio)
        output = c.create_string_buffer(b"stale", 16001)
        status = fn(ctx, pcm, len(audio), b"en", output, len(output), *extra)
        if status != expected:
            raise ValueError(f"Expected status {expected}, got {status} for {len(audio)} samples")
        return output.value

    def fixed():
        text = call(decode, clips["en1"])
        probabilities = [silence(ctx, i) for i in range(segments(ctx))] if segments and silence else []
        return text, probabilities

    fresh = fixed()
    if not fresh[0]:
        raise ValueError("Empty reference for fixed recognition")
    if retry:
        call(retry, clips["en1"], -1, -1)
        call(retry, clips["en1"], -1, len(fresh[0]))
        call(retry, clips["en1"], 0, len(fresh[0]) - 1)
        if fixed() != fresh:
            raise ValueError("Retry changed fixed recognition or silence probability")
    for n in (1, 200, 201):
        for fn in (preview, decode):
            if call(fn, clips["en1"][:n]):
                raise ValueError(f"Unexpected transcript for {n} samples")
    for n in (5 * rate - 1, 12 * rate + 1):
        call(preview, clips["multiwindow"][:n])
    for audio in (clips["ko1"][:5 * rate], clips["multiwindow"][:12 * rate]):
        call(preview, audio, int(small))
        if small and fixed() != fresh:
            raise ValueError("Compact preview changed fixed recognition or silence probability")


def run(library, model, candidate, kind):
    lib = c.CDLL(str(library))
    ptr, string, integer = c.c_void_p, c.c_char_p, c.c_int

    def bind(name, result, *args):
        fn = getattr(lib, name, None)
        if fn:
            fn.restype, fn.argtypes = result, args
        return fn

    load = bind("ct_load", ptr, string)
    signature = (integer, ptr, c.POINTER(c.c_float), integer, string, string, integer)
    decode = bind("ct_decode", *signature)
    preview = bind("ct_preview", *signature)
    retry = bind("ct_retry", *signature, integer)
    free = bind("ct_free", None, ptr)
    if not (load and decode and free) or (candidate and not preview):
        raise ValueError("Missing ct_whisper bridge functions")

    # Only the bridge functions are guaranteed to be exported on Windows.
    model_type = bind("whisper_model_type_readable", string, ptr)
    lang = bind("whisper_full_lang_id", integer, ptr)
    segments = bind("whisper_full_n_segments", integer, ptr)
    silence = bind("whisper_full_get_segment_no_speech_prob", c.c_float, ptr, integer)
    count = bind("whisper_full_n_tokens", integer, ptr, integer)
    token = bind("whisper_full_get_token_id", integer, ptr, integer, integer)
    prob = bind("whisper_full_get_token_p", c.c_float, ptr, integer, integer)
    callback = c.CFUNCTYPE(None, integer, string, ptr)
    log = bind("whisper_log_set", None, callback, ptr)
    reset = bind("whisper_reset_timings", None, ptr)
    show = bind("whisper_print_timings", None, ptr)
    timings = log and reset and show
    logs = []
    capture = callback(lambda level, text, data: logs.append(text))
    ctx = load(str(model).encode())
    if not ctx:
        raise ValueError("Could not load the model")
    results = {}
    try:
        if timings:
            log(capture, None)
        if candidate:
            if not model_type and kind is None:
                raise ValueError("Specify --kind small or --kind turbo for this library")
            small = model_type(ctx) == b"small" if model_type else kind == "small"
            if kind is not None and small != (kind == "small"):
                raise ValueError("Unexpected model type")
            check_preview(ctx, decode, preview, retry, small, segments, silence)
        for name, mode, audio in cases():
            pcm = (c.c_float * len(audio)).from_buffer(audio)
            output = c.create_string_buffer(16001)
            if candidate and name in ("en1", "ko1", "multiwindow"):
                n = min(len(audio), 12 * 16000)
                if preview(ctx, pcm, n, mode.encode(), output, len(output)) != int(small):
                    raise ValueError(f"Wrong preview mode for {mode}/{name}")
                output.value = b""
            if timings:
                reset(ctx)
            start = perf_counter_ns()
            code = decode(ctx, pcm, len(audio), mode.encode(), output, len(output))
            elapsed = (perf_counter_ns() - start) / 1e6
            if code or (name == "warmup" and not output.value):
                raise ValueError(f"Decode failed on {mode}/{name}")
            row = dict(ms=elapsed, text=output.value)
            if lang:
                row["language"] = lang(ctx)
            if segments and count:
                for key, fn in (("tokens", token), ("probabilities", prob)):
                    if fn:
                        row[key] = [[fn(ctx, s, t) for t in range(count(ctx, s))]
                                    for s in range(segments(ctx))]
            if timings:
                logs.clear()
                show(ctx)
                match = re.search(rb"encode time = .*? /\s*(\d+) runs", b"".join(logs))
                if not match:
                    raise ValueError("Missing encoder count in whisper timings")
                row["encodes"] = int(match[1])
            results[mode, name] = row
    finally:
        free(ctx)
    return results


def compare(a, b, b2, a2, *, same_encoder=False):
    fields = set.intersection(*(set(run["auto", "warmup"]) for run in (a, b, b2, a2)))
    print("Checked", ", ".join(sorted(fields - {"ms"})))
    for (mode, name), first in a.items():
        rows = [run[mode, name] for run in (a, b, b2, a2)]
        for field in fields - {"ms", "encodes"}:
            if any(row[field] != first[field] for row in rows):
                raise ValueError(f"{mode}/{name} changed {field}")
        if "encodes" in fields:
            saved = int(not same_encoder and mode == "auto" and name != "short")
            old = first["encodes"]
            if [r["encodes"] for r in rows] != [old, old - saved, old - saved, old]:
                raise ValueError(f"Unexpected encoder counts for {mode}/{name}")
    print(f"{2 * len(a)} paired decodes matched")
    for label in ("auto", "fixed"):
        def times(runs):
            return [row["ms"] for run in runs for (mode, name), row in run.items()
                    if (mode == "auto") == (label == "auto")
                    and name not in ("warmup", "short", "multiwindow")]
        old, new = times((a, a2)), times((b, b2))
        print(f"{label} warm median (n={len(old)}) {median(old):.1f} -> {median(new):.1f} ms")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("baseline", "candidate", "model"):
        parser.add_argument("--" + flag, type=Path, required=True)
    parser.add_argument("--kind", choices=("small", "turbo"), help="Required without upstream diagnostics")
    parser.add_argument("--same-encoder", action="store_true", help="Require identical encoder counts")
    args = parser.parse_args()
    for path in (args.baseline, args.candidate, args.model):
        if not path.is_file():
            parser.error(f"Expected a local file at {path}")
    if args.baseline.samefile(args.candidate):
        parser.error("Specify two different libraries")
    runs = []
    for library in (args.baseline, args.candidate, args.candidate, args.baseline):
        # Isolate native globals and unload the model before starting the next pass.
        with ProcessPoolExecutor(1, mp_context=get_context("spawn")) as pool:
            runs.append(pool.submit(run, library.resolve(), args.model.resolve(),
                                    library == args.candidate, args.kind).result())
    compare(*runs, same_encoder=args.same_encoder)


if __name__ == "__main__":
    main()
