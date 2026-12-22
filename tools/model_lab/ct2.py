"""Optional offline CPU MT research. Never imported by the normal benchmark or app."""

import argparse
import hashlib
import json
import os
import shutil
import sys
from pathlib import Path
from time import perf_counter

from .manifest import Invalid, digest, load, require
from .score import distribution, lines

# SHA-256 of [repository, revision, sorted (filename, size, LFS SHA-256 or Git blob ID)].
# API counters and other changing Hub metadata are deliberately excluded.
PINS = {
    "Helsinki-NLP/opus-mt-tc-big-en-ko": "00e7ccc9228d3bab568be2accc2392aa0c6b0044a32b3461225d8514f0d3ed5a",
    "Helsinki-NLP/opus-mt-tc-big-ko-en": "37f16c48c9be4754697a408601b93504e68d31996c257bfc9c3dc45113a7a32b",
    "facebook/m2m100_418M": "f41db18a241dfd82e3323ba0872970a16cbe8b19e6555d557db528f26a7dff8c",
}
M2M = "facebook/m2m100_418M"


def elapsed(start):
    return round((perf_counter() - start) * 1000, 3)


def verify_source(path):
    sidecar = path.with_suffix(".json")
    require(not path.is_symlink() and not sidecar.is_symlink(), "Expected local checkpoint and metadata")
    meta = load(sidecar)
    name = meta["id"]
    require(name in PINS and name.split("/")[1] == path.name, "Unsupported checkpoint")
    files = {"config.json", "generation_config.json", "special_tokens_map.json", "tokenizer_config.json", "vocab.json"}
    files.update(
        {"pytorch_model.bin", "sentencepiece.bpe.model"}
        if name == M2M
        else {"model.safetensors", "source.spm", "target.spm"}
    )
    pins = sorted(
        (s["rfilename"], s["size"], s.get("lfs", {}).get("sha256", s["blobId"]))
        for s in meta["siblings"]
        if s["rfilename"] in files
    )
    identity = json.dumps([name, meta["sha"], pins], separators=(",", ":")).encode()
    require(hashlib.sha256(identity).hexdigest() == PINS[name], "Checkpoint metadata does not match pinned revision")
    require({p.name for p in path.iterdir()} == files, "Incomplete checkpoint or unpinned local files")
    for filename, size, expected in pins:
        file = path / filename
        require(not file.is_symlink() and file.is_file() and file.stat().st_size == size, "Invalid model file")
        actual = (
            digest(file)
            if len(expected) == 64
            else hashlib.sha1(f"blob {size}\0".encode() + file.read_bytes(), usedforsecurity=False).hexdigest()
        )
        require(actual == expected, "Model or tokenizer hash mismatch")
    return name, meta["sha"]


def snapshot(path):
    result = {}
    for folder in ("model", "tokenizer"):
        directory = path / folder
        require(not directory.is_symlink(), "Unexpected link in converted checkpoint")
        for file in directory.iterdir():
            require(file.is_file() and not file.is_symlink(), "Unexpected entry in converted checkpoint")
            result[folder + "/" + file.name] = digest(file)
    return result


def convert(path, out):
    require(not out.resolve().is_relative_to(path.resolve()), "Keep outputs outside the source directory")
    name, revision = verify_source(path)
    import ctranslate2 as ct

    out.mkdir(mode=0o700, parents=True)
    converter = ct.converters.TransformersConverter(str(path.resolve()), trust_remote_code=False)
    start = perf_counter()
    converter.convert(str(out / "model"), quantization="int8")
    conversion_ms = elapsed(start)
    tokenizer = out / "tokenizer"
    tokenizer.mkdir()
    for file in path.iterdir():
        if file.name not in ("model.safetensors", "pytorch_model.bin"):
            shutil.copyfile(file, tokenizer / file.name)
    info = {
        "id": name,
        "revision": revision,
        "pin": PINS[name],
        "files": snapshot(out),
        "ctranslate2": ct.__version__,
        "conversion_ms": conversion_ms,
    }
    (out / "snapshot.json").write_text(json.dumps(info, indent=2) + "\n")
    return {"id": name, "conversion_ms": conversion_ms, "int8_bytes": (out / "model/model.bin").stat().st_size}


def translate(tokenizer, engine, turns, target, mode, beam):
    start = perf_counter()
    encoded = []
    unknown = 0
    for turn in turns:
        if mode == "source-ids":
            # Both pinned OPUS vocab.json files contain the *target* map.
            # CT2 uses those strings for both tables. Preserve source.spm IDs.
            ids = tokenizer.spm_source.encode(turn["text"], out_type=int) + [tokenizer.eos_token_id]
        else:
            ids = tokenizer.encode(turn["text"])
        require(len(ids) <= tokenizer.model_max_length, "Turn exceeds the source token limit")
        unknown += ids.count(tokenizer.unk_token_id)
        encoded.append(tokenizer.convert_ids_to_tokens(ids))
    prefix = [[tokenizer.get_lang_token(target)] for _ in turns] if mode == "m2m100" else None
    results = engine.translate_batch(encoded, target_prefix=prefix, beam_size=beam, max_decoding_length=512)
    texts = []
    for output in results:
        tokens = output.hypotheses[0]
        text = tokenizer.decode(tokenizer.convert_tokens_to_ids(tokens), skip_special_tokens=True).strip()
        texts.append((text, "length_limit" if len(tokens) >= 512 else None if text else "empty_output"))
    return texts, elapsed(start), unknown


def verify_bundle(path):
    require(not path.is_symlink() and not (path / "snapshot.json").is_symlink(), "Unexpected bundle link")
    info = load(path / "snapshot.json")
    name = info["id"]
    require(
        name in PINS and info["pin"] == PINS[name] and info["files"] == snapshot(path),
        "Converted checkpoint or tokenizer changed",
    )
    return info


def run(args):
    require(not args.out.resolve().is_relative_to(args.model.resolve()), "Keep outputs outside the converted model")
    info = verify_bundle(args.model)
    name = info["id"]
    source = "ko" if args.target == "en" else "en"
    require(name == M2M or name.endswith(f"-{source}-{args.target}"), "Wrong OPUS translation direction")
    turns = list(lines(args.input))
    require(
        turns
        and all(
            t.get("split", "development") == "development"
            and t["text"].strip()
            and type(t["start_ms"]) is int
            and type(t["end_ms"]) is int
            and 0 <= t["start_ms"] < t["end_ms"]
            for t in turns
        ),
        "Expected timed development turns",
    )
    args.out.mkdir(mode=0o700, parents=True)
    start = perf_counter()
    import ctranslate2 as ct
    from transformers import AutoTokenizer

    config = {"src_lang": source, "tgt_lang": args.target} if name == M2M else {}
    tokenizer = AutoTokenizer.from_pretrained(
        str(args.model.resolve() / "tokenizer"), trust_remote_code=False, local_files_only=True, **config
    )
    engine = ct.Translator(
        str(args.model / "model"), device="cpu", compute_type="int8", inter_threads=1, intra_threads=args.threads
    )
    startup_ms = elapsed(start)
    mode = "m2m100" if name == M2M else args.opus_input
    times, unknown, errors = [], 0, 0
    with (args.out / "results.jsonl").open("x", encoding="utf-8") as stream:
        for i in range(0, len(turns), args.batch_size):
            batch = turns[i : i + args.batch_size]
            outputs, ms, unk = translate(tokenizer, engine, batch, args.target, mode, args.beam)
            times.append(ms)
            unknown += unk
            for t, (text, error) in zip(batch, outputs, strict=True):
                errors += int(bool(error))
                row = {
                    "start_ms": t["start_ms"],
                    "end_ms": t["end_ms"],
                    "review": None,
                    "error": error,
                    "translation_ms": ms if args.batch_size == 1 else None,
                }
                if args.target == "ko":
                    row["korean"] = text
                    row["input"] = {"source_sha256": hashlib.sha256(t["text"].encode("utf-8")).hexdigest()}
                else:
                    row.update(target="en", source_text=t["text"], target_text=text)
                stream.write(json.dumps(row, ensure_ascii=False) + "\n")
    summary = {
        "research_only": True,
        "id": name,
        "revision": info["revision"],
        "input_mode": mode,
        "opus_vocab_mismatch": name != M2M,
        "model_sha256": info["files"]["model/model.bin"],
        "ctranslate2": ct.__version__,
        "direction": source + "-" + args.target,
        "compute_type": engine.compute_type,
        "threads": args.threads,
        "beam": args.beam,
        "batch_size": args.batch_size,
        "turns": len(turns),
        "errors": errors,
        "source_unknown_tokens": unknown,
        "startup_ms": startup_ms,
        "first_call_ms": times[0],
        "subsequent_calls": distribution(times[1:]),
        "calls_ms": times,
    }
    (args.out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    return {key: value for key, value in summary.items() if key != "calls_ms"}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    for action in ("convert", "run"):
        cmd = commands.add_parser(action)
        cmd.add_argument("model", type=Path)
        cmd.add_argument("--out", type=Path, required=True)
        if action == "run":
            cmd.add_argument("input", type=Path)
            cmd.add_argument("--target", choices=("ko", "en"), required=True)
            cmd.add_argument("--threads", type=int, default=4)
            cmd.add_argument("--beam", type=int, default=1)
            cmd.add_argument("--batch-size", type=int, default=1)
            cmd.add_argument("--opus-input", choices=("source-ids", "hf"), default="source-ids")
    args = parser.parse_args(argv)
    os.environ.update(
        HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1", TORCH_FORCE_WEIGHTS_ONLY_LOAD="1"
    )
    try:
        if args.action == "convert":
            summary = convert(args.model, args.out)
        else:
            require(min(args.threads, args.beam, args.batch_size) > 0, "Expected positive inference parameters")
            summary = run(args)
        print(json.dumps(summary))
        return int(bool(summary.get("errors")))
    except Invalid as error:
        print(error, file=sys.stderr)
    except (OSError, RuntimeError, ImportError, ValueError, TypeError, KeyError, AttributeError) as error:
        print(
            f"{type(error).__name__} during {args.action}. Check local files and optional dependencies.",
            file=sys.stderr,
        )
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
