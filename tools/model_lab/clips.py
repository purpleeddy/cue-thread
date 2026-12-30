"""Measure isolated clips with the native preview path or a CPU screening adapter."""

import argparse
import hashlib
import json
import math
import os
import re
import subprocess
import sys
import wave
from functools import partial
from itertools import groupby, islice
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import NamedTuple

from . import manifest as spec
from .cohere_probe import verify_runtime
from .manifest import Invalid, require
from .pool import verify
from .score import asr_replacements, edit_count, has_script, unsigned


class Transcript(NamedTuple):
    text: str
    seconds: float
    replacement_chars: int = 0
    candidate_replacement_chars: int = 0


def incomplete(report):
    if "runs" in report:
        return any(incomplete(run) for run in report["runs"])
    return any(
        row["missing"] or row["replacement_chars"] or row["candidate_replacement_chars"]
        for row in report["scores"].values()
    )


def clips(path):
    with path.open(encoding="utf-8") as data:
        for line in data:
            case = spec.parse(line)
            case["audio"] = path.parent / case["audio"]
            yield case


def units(text, language):
    # Match the public-clip screen. Meetings use score.recognition_errors.
    if language in {"ko", "mixed"}:
        return "".join(c for c in text.lower() if c.isalnum())
    return re.findall(r"[a-z0-9]+(?:'[a-z]+)?", text.lower())


def phrase_in(text, phrase):
    # A Korean particle can follow a term, but intervening words must not
    # disappear when checking an English phrase inside a Korean sentence.
    tokens = re.findall(r"[a-z0-9]+(?:'[a-z]+)?|[^\W_a-z0-9]+", text.lower())
    return f" {phrase} " in " " + " ".join(tokens) + " "


def checked_clip(case, seen, corpus):
    lang = case["source"]
    require(lang in {"ko", "en", "mixed"}, "Unknown clip language")
    require(case.get("split", "development") == "development", "Only development clips can be screened")
    pcm = spec.read_pcm(case)
    require(3200 <= len(pcm) <= 30 * 32000, "Expected 0.1 to 30 seconds per clip")
    require(case["pcm_sha256"] not in seen, "Duplicate audio")
    seen.add(case["pcm_sha256"])
    reference = case["reference"]
    expected = units(reference, lang)
    require(expected, "Missing reference")
    if lang == "mixed":
        require(has_script(reference, lang), "Expected both scripts in the mixed reference")
    phrase = ""
    if "english_phrase" in case:
        raw = case["english_phrase"]
        require(
            lang == "mixed" and isinstance(raw, str) and raw.isascii() and has_script(raw, "en"),
            "Invalid English phrase",
        )
        phrase = " ".join(units(raw, "en"))
        require(phrase_in(reference, phrase), "Phrase not in reference")
    identity = [lang, case["pcm_sha256"], expected]
    if lang == "mixed":
        identity.append(phrase)
    corpus.update(json.dumps(identity).encode())
    return pcm, expected, phrase


def corpus_digest(cases):
    """Verify the ordered recordings and references without running ASR."""
    seen, corpus = set(), hashlib.sha256()
    for case in cases:
        checked_clip(case, seen, corpus)
    require(seen, "Empty corpus")
    return corpus.hexdigest()


def summarize(cases, transcribe, batch_size=1, *, recognition="auto"):
    require(type(batch_size) is int and 1 <= batch_size <= 128, "Choose a batch size from 1 to 128")
    observed, seen = {}, set()
    corpus = hashlib.sha256()
    for lang, group in groupby(cases, key=lambda case: case["source"]):
        stats = observed.setdefault(
            lang,
            {
                "errors": 0,
                "units": 0,
                "missing": 0,
                "seconds": 0,
                "compute": 0,
                "ratios": [],
                "replacement_chars": 0,
                "candidate_replacement_chars": 0,
            },
        )
        if lang == "mixed":
            for key in ("both_scripts", "phrases", "phrase_matches"):
                stats.setdefault(key, 0)
        while batch := list(islice(group, batch_size)):
            inputs, references = [], []
            for case in batch:
                pcm, expected, phrase = checked_clip(case, seen, corpus)
                inputs.append(pcm)
                references.append((expected, phrase))
            results = transcribe(lang, inputs)
            for (expected, phrase), pcm, result in zip(references, inputs, results, strict=True):
                item = Transcript(*result)
                elapsed = item.seconds
                require(math.isfinite(elapsed) and elapsed >= 0, "Invalid transcription time")
                # WER/CER normalization drops replacement characters. Keep
                # the evidence even if the surrounding words score perfectly.
                stats["replacement_chars"] += max(item.replacement_chars, item.text.count("\ufffd"))
                stats["candidate_replacement_chars"] += item.candidate_replacement_chars
                actual = units(item.text, lang)
                duration = len(pcm) / 32000
                stats["errors"] += edit_count(expected, actual)
                stats["units"] += len(expected)
                stats["missing"] += int(not actual)
                if lang == "mixed":
                    stats["both_scripts"] += has_script(item.text, lang)
                    if phrase:
                        stats["phrases"] += 1
                        stats["phrase_matches"] += phrase_in(item.text, phrase)
                stats["seconds"] += duration
                stats["compute"] += elapsed
                stats["ratios"].append(elapsed / duration)
    require(observed, "Empty corpus")
    for lang, stats in observed.items():
        ratios = sorted(stats.pop("ratios"))
        stats.update(
            n=len(ratios),
            metric={"en": "wer", "ko": "cer", "mixed": "code_switch_cer"}[lang],
            error_percent=round(100 * stats["errors"] / stats["units"], 2),
            rtf=round(stats.pop("compute") / stats.pop("seconds"), 3),
            rtf_p95=round(ratios[math.ceil(0.95 * len(ratios)) - 1], 3),
        )
    return {
        "corpus": corpus.hexdigest(),
        "scores": observed,
        "split": "development",
        "release": False,
        "recognition": recognition,
    }


def compare_targets(path, transcribe, batch_size):
    """Compare exact final transcripts, keeping within-target variation separate."""
    runs, signatures = [], []

    def capture(target, language, inputs):
        for row in transcribe(language, inputs, target=target):
            item = Transcript(*row)
            valid = units(item.text, language) and not (
                item.replacement_chars or item.candidate_replacement_chars or "\ufffd" in item.text
            )
            signatures[-1].append((language, hashlib.sha256(item.text.encode()).digest() if valid else None))
            yield item

    for target in ("ko", "en", "en", "ko"):
        signatures.append([])
        run = summarize(clips(path), partial(capture, target), batch_size)
        if runs:
            require(run["corpus"] == runs[0]["corpus"], "Clips changed during target comparison")
        runs.append(dict(run, target=target))

    comparison = {}
    for items in zip(*signatures, strict=True):
        lang = items[0][0]
        counts = comparison.setdefault(
            lang, {"identical": 0, "target_difference": 0, "repeat_difference": 0, "incomplete": 0}
        )
        ko, en, en_again, ko_again = [item[1] for item in items]
        if None in (ko, en, en_again, ko_again):
            counts["incomplete"] += 1
        elif ko != ko_again or en != en_again:
            counts["repeat_difference"] += 1
        else:
            counts["identical" if ko == en else "target_difference"] += 1
    return {
        "corpus": runs[0]["corpus"],
        "split": "development",
        "release": False,
        "runs": runs,
        "comparison": comparison,
    }


def native(binary, model, language, inputs, *, target=None, recognition="auto", timeout_floor=0):
    target = target or {"en": "ko", "ko": "en"}.get(language)
    require(target in {"ko", "en"}, "Specify --target ko or --target en for mixed clips")
    command = [binary, "--probe-asr", "--target", target, "--recognition", recognition, "--qwen-model", model]
    with TemporaryDirectory() as folder:
        home = Path(folder)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("CUETHREAD_", "DYLD_", "LD_"))}
        env.update(CUETHREAD_MODEL_HOME=folder, CUETHREAD_SPEAKER_HOME=str(home / "legacy"))
        requests = []
        for i, pcm in enumerate(inputs):
            audio = home / f"{i}.pcm"
            audio.write_bytes(pcm)
            requests.append(json.dumps({"id": str(i), "pcm": str(audio)}))
        result = subprocess.run(
            command,
            env=env,
            input="\n".join(requests) + "\n",
            text=True,
            encoding="utf-8",
            capture_output=True,
            timeout=max(timeout_floor, 90 + sum(len(p) for p in inputs) / 8000),
            check=True,
        )
    for i, line in enumerate(result.stdout.splitlines()):
        row = spec.parse(line)
        require(row["id"] == str(i), "Out-of-order ASR results")
        yield Transcript(
            " ".join(r["text"] for r in row["results"]),
            unsigned(row["elapsed_ms"]) / 1000,
            **asr_replacements(row["results"]),
        )


def screen(args):
    binary = args.binary.resolve(strict=True)
    name = args.name
    if name in spec.CATALOG:
        require(not args.lab_cohere and (args.component or name in spec.RESEARCH), "Supply the ASR component directory")
        pin = args.component.absolute() if args.component else spec.RESEARCH[name]["path"]
    else:
        require(not args.component and (name == "cohere2nano") == args.lab_cohere, "Unexpected screening adapter")
        pin = verify(args.root, name, lab_cohere=args.lab_cohere)
        require(pin, "Use the standalone CPU screen for this adapter")
    model = spec.model(name, pin, args.root)
    require(model["role"] == "asr" and not model["english_only"], "Expected a multilingual recognizer")
    spec.verify_models({name: model})
    runtime = verify_runtime(binary) if args.lab_cohere else None
    executable = spec.digest(binary)
    probe = partial(native, binary, model["path"])
    if args.target == "both":
        report = compare_targets(args.clips, probe, args.batch_size)
    else:
        report = summarize(clips(args.clips), partial(probe, target=args.target), args.batch_size)
    spec.verify_models({name: model})
    require(spec.digest(binary) == executable, "Binary changed during screening")
    if runtime:
        require(verify_runtime(binary) == runtime, "Lab adapter changed")
        report["adapter_sha256"] = runtime
    return dict(
        report,
        candidate=name,
        mode="native_preview",
        target=args.target or "opposite",
        batch_size=args.batch_size,
        binary_sha256=executable,
        model_sha256=sorted(model["files"].values()),
    )


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("name")
    parser.add_argument("clips", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--component", type=Path, help="Directory for a built-in component")
    parser.add_argument("--root", type=Path, default=spec.ROOT / ".local/model-lab")
    parser.add_argument("--batch-size", type=int, default=8, help="Maximum clips per process, grouped by language")
    parser.add_argument(
        "--target",
        choices=("ko", "en", "both"),
        help="Set the app target or compare both in ABBA order. Required for mixed audio",
    )
    parser.add_argument("--lab-cohere", action="store_true", help="Use the isolated macOS Cohere lab adapter")
    args = parser.parse_args(argv)
    try:
        result = screen(args)
        print(json.dumps(result, allow_nan=False))
        return int(incomplete(result))
    except Invalid as error:
        print(error, file=sys.stderr)
    except (OSError, ValueError, TypeError, KeyError, AttributeError, subprocess.SubprocessError, EOFError, wave.Error):
        print("Check the model pins, local clips and native ASR process", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
