"""Resolve and verify local inputs before any benchmark processes start."""

import hashlib
import json
import platform
import re
import unicodedata
import wave
from pathlib import Path

from tools.nemotron.prepare import FILES as NEMOTRON_FILES

ROOT = Path(__file__).resolve().parents[2]
SPLITS = ("development", "validation", "holdout")
EVALUATORS = {"macos": "macos-aarch64", "windows": "windows-x86_64", "linux": "linux-x86_64"}
AXES = {"asr": ("asr",), "mt": ("mt",), "meeting": ("asr", "mt", "policy")}
KINDS = ("term", "number", "negation")
POLICIES = ("baseline", "responsive", "conservative", "adaptive")
NEMOTRON = set(NEMOTRON_FILES)


class Invalid(ValueError):
    """Only use non-sensitive, static error messages for invalid inputs."""


def require(ok, message):
    if not ok:
        raise Invalid(message)


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def valid_hash(value):
    return isinstance(value, str) and re.fullmatch("[a-f0-9]{64}", value)


def label(value):
    require(
        isinstance(value, str) and re.fullmatch("[A-Za-z0-9_-]{1,64}", value),
        "Use short, non-identifying ASCII labels for models, candidates and conditions",
    )
    return value


def parse(data):
    def unique(items):
        obj = dict(items)
        require(len(items) == len(obj), "Duplicate JSON field")
        return obj

    return json.loads(data, object_pairs_hook=unique)


def load(path):
    return parse(path.read_bytes())


BASE_CATALOG = load(ROOT / "support/catalog.json")
PORTABLE_CATALOG = load(ROOT / "support/portable_catalog.json")
require(
    BASE_CATALOG["components"].keys().isdisjoint(PORTABLE_CATALOG["components"]),
    "Conflicting catalog component IDs",
)
CATALOG = BASE_CATALOG["components"] | PORTABLE_CATALOG["components"]
WHISPER_VARIANTS = load(ROOT / "support/whisper/variants.json")
POOL = load(Path(__file__).with_name("pool.json"))


def research_candidate(name, entry):
    """Resolve a shared Whisper pin without letting the pool override the catalog."""
    if name not in WHISPER_VARIANTS:
        require("catalog" not in entry and name not in CATALOG, "Unexpected catalog reference")
        return entry
    require(
        set(entry) == {"catalog", "path"} and entry["catalog"] == name and name in BASE_CATALOG["components"],
        "Expected a matching Whisper catalog reference",
    )
    component, variant = CATALOG[name], WHISPER_VARIANTS[name]
    require(
        component["adapter"] == "whisper"
        and component["checkpoint"] == variant["checkpoint"]
        and component["info"]["precision"] == variant["precision"]
        and len(component["files"]) == 1,
        "Unexpected Whisper catalog component",
    )
    file = component["files"][0]
    match = re.fullmatch(
        r"https://huggingface\.co/(ggerganov/whisper\.cpp)/resolve/([a-f0-9]{40})/([^/?#]+)(?:\?download=true)?",
        file["url"],
    )
    require(
        match
        and match[3] == f"ggml-{variant['checkpoint']}-{variant['precision'].lower()}.bin"
        and file["path"] == "model.bin"
        and valid_hash(file["sha256"])
        and type(file["size"]) is int
        and file["size"] > 0,
        "Invalid Whisper catalog pin",
    )
    return {
        "route": "asr",
        "adapter": component["adapter"],
        "path": entry["path"],
        "source": f"{match[1]}/{match[3]}",
        "revision": match[2],
        "size": file["size"],
        "sha256": file["sha256"],
    }


RESEARCH = {name: research_candidate(name, entry) for name, entry in POOL["candidates"].items()}
require(WHISPER_VARIANTS.keys() <= RESEARCH.keys(), "Missing Whisper catalog reference")


def asr_pins(candidate):
    if "files" in candidate:
        return candidate["files"]
    if "stride_ms" in candidate:
        return {**POOL["nemotron_shared"], "encoder.int8.onnx": candidate["sha256"]}
    return {"model.bin": candidate["sha256"]}


def asr_adapter(files, declared=None):
    if set(files) == {"model.bin"}:
        runtime = "whisper"
    elif set(files) == NEMOTRON:
        runtime = "nemotron"
    else:
        require(
            "config.json" in files and "model.bin" not in files and NEMOTRON.isdisjoint(files),
            "Unpinned or incomplete ASR configuration",
        )
        runtime = declared if declared in ("qwen_mlx", "qwen_cpu") else "qwen"
    require(declared is None or runtime == declared, "ASR adapter does not match checkpoint files")
    return runtime


def model(name, entry, root):
    """Catalog entries cannot be overridden by a locally supplied checksum."""
    custom = isinstance(entry, dict)
    path = root / (entry["path"] if custom else entry)
    require(not path.is_symlink(), "Expected a real model file or directory")
    path = path.resolve(strict=True)
    if name in CATALOG:
        files = {item["path"]: item["sha256"] for item in CATALOG[name]["files"]}
        # Existing lab manifests may carry the original exported Whisper pin.
        if custom:
            require(
                name in WHISPER_VARIANTS
                and entry
                in (
                    {"path": entry["path"], "sha256": files["model.bin"]},
                    {"path": entry["path"], "files": files},
                ),
                "Use the catalog path or an identical research pin",
            )
    else:
        require(
            custom
            and set(entry) <= {"path", "sha256", "files", "translator", "lab_adapter"}
            and ("files" in entry) != ("sha256" in entry),
            "Missing or conflicting model pins",
        )
        files = entry["files"] if "files" in entry else {"model.bin" if path.is_dir() else path.name: entry["sha256"]}
    require(
        files and all(Path(key).name == key and valid_hash(value) for key, value in files.items()), "Invalid model pin"
    )
    role = "speaker" if name == "speaker" else "asr" if path.is_dir() else "mt"
    translator = entry.get("translator", "hy") if custom else "hy"
    require(translator == "hy" or (role == "mt" and translator in ("tri", "gaon", "hyi1")), "Unknown translator")
    if translator in ("gaon", "hyi1"):
        require(name in RESEARCH, "This translator requires a registered checkpoint")
    # Bind route restrictions to the bytes, including manually supplied aliases.
    require(name not in RESEARCH or RESEARCH[name]["sha256"] in files.values(), "Research candidate pin mismatch")
    adapter = entry.get("lab_adapter") if custom else None
    cohere = adapter == "cohere2nano" and name == adapter and role == "asr"
    require(adapter is None or cohere, "Unsupported lab adapter")
    declared = CATALOG.get(name, {}).get("adapter")
    if cohere:
        require(platform.system() == "Darwin" and platform.machine() == "arm64", "Cohere lab requires Apple Silicon")
    english_only = False
    for candidate in RESEARCH.values():
        if candidate["sha256"] not in files.values():
            continue
        require(
            (candidate["route"] == role or cohere and candidate is RESEARCH[adapter])
            and candidate.get("translator", "hy") == translator,
            "Disabled checkpoint or unsupported research route",
        )
        if role == "asr":
            require(files == asr_pins(candidate), "Research pins must match the active ASR files")
            if not cohere:
                declared = candidate["adapter"]
        english_only |= candidate.get("english_only", False)
    if role != "asr":
        require(
            len(files) == 1 and path.name in files and path.suffix == (".onnx" if role == "speaker" else ".gguf"),
            "Wrong model file",
        )
    result = {"role": role, "path": path, "files": files, "translator": translator, "english_only": english_only}
    if role == "asr":
        result["adapter"] = adapter or asr_adapter(files, declared)
    if adapter:
        result["lab_adapter"] = adapter
    return result


def verify_models(models):
    for spec in models.values():
        folder = spec["path"] if spec["role"] == "asr" else spec["path"].parent
        if spec["role"] == "asr":
            # A newly present model.bin or config can change the loader's choice.
            extra = {
                p.name
                for p in folder.iterdir()
                if p.suffix.lower() in (".json", ".bin", ".safetensors", ".txt", ".model", ".onnx")
            } - spec["files"].keys()
            require(not extra, "ASR directory contains unpinned model or tokenizer files")
        for name, expected in spec["files"].items():
            file = folder / name
            require(
                not file.is_symlink() and file.is_file() and digest(file) == expected,
                "Model SHA-256 mismatch or missing regular file",
            )


def read_pcm(case):
    path = case["audio"]
    if path.suffix.lower() == ".wav":
        with wave.open(str(path)) as stream:
            require(
                (stream.getframerate(), stream.getnchannels(), stream.getsampwidth()) == (16000, 1, 2),
                "Expected mono 16 kHz PCM16 WAV",
            )
            frames = stream.getnframes()
            pcm = stream.readframes(frames)
            require(len(pcm) == frames * 2, "Truncated WAV")
    else:
        require(path.suffix.lower() == ".pcm", "Expected WAV or raw .pcm")
        pcm = path.read_bytes()
    require(
        pcm and not len(pcm) % 2 and hashlib.sha256(pcm).hexdigest() == case["pcm_sha256"],
        "Invalid audio or PCM SHA-256 mismatch",
    )
    return pcm


def recording_group(group):
    require(isinstance(group, str) and group and group == group.strip(), "Missing or untrimmed recording group")
    return unicodedata.normalize("NFC", group)


def _split_for_id(group):
    bucket = int(hashlib.sha256(group.encode()).hexdigest(), 16) % 5
    return SPLITS[0 if bucket < 3 else bucket - 2]


def group_split(group):
    # Stable when new recordings arrive. A group's variants always travel together.
    return _split_for_id(recording_group(group))


def check_rule(rule, turns):
    if isinstance(rule, list):
        require(len(rule) == 2, "Expected a source and target pattern")
        rule = {"source": rule[0], "target": rule[1]}
    rule = {"kind": "term", **rule}
    require(
        set(rule) <= {"kind", "source", "target", "speaker", "turn"} and rule["kind"] in KINDS,
        "Invalid check kind or field",
    )
    for field in ("source", "target"):
        require(not re.search(rule[field], "", re.IGNORECASE), "A check matches empty text")
    if "turn" in rule:
        i = rule["turn"]
        require(type(i) is int and 0 <= i < len(turns), "Invalid check turn")
        if "speaker" in turns[i]:
            require(
                rule.get("speaker", turns[i]["speaker"]) == turns[i]["speaker"],
                "Speaker differs from the reference turn",
            )
            rule["speaker"] = turns[i]["speaker"]
    if "speaker" in rule:
        require(
            any(t.get("speaker") == rule["speaker"] for t in turns) and rule["speaker"], "Missing speaker reference"
        )
    return rule


def expectation(turn, source, target):
    language = turn.get("language", source)
    if language == "mixed":
        require(turn.get("expected") in ("translate", "passthrough"), "Missing code-switch expectation")
        return turn["expected"]
    expected = "passthrough" if language == target else "translate"
    require(turn.get("expected", expected) == expected, "Expectation conflicts with turn language")
    return expected


def languages(case, turns):
    target = case["target"]
    source = case.get("source", "en" if target == "ko" else "ko")
    require(target in ("en", "ko") and source in ("en", "ko", "mixed"), "Invalid language settings")
    if source == "mixed" or any("language" in t or "expected" in t for t in turns):
        labels = {t.get("language") for t in turns}
        require(labels and labels <= {"en", "ko", "mixed"}, "Missing or invalid turn language")
        actual = "mixed" if len(labels) > 1 else next(iter(labels))
        require("source" not in case or actual == source, "Recording and turn languages disagree")
        source = actual
        for turn in turns:
            expectation(turn, source, target)
    recognition = case.get("recognition", "auto" if source == "mixed" else source)
    require(recognition in ("auto", "en", "ko"), "Invalid language settings")
    return source, target, recognition


def cases_for(items, root, split, stages):
    seen, ids, audio, selected = {}, set(), {}, []
    for case in items:
        require(case["id"] and case["id"] not in ids, "Duplicate or empty case ID")
        ids.add(case["id"])
        group = recording_group(case["group"])
        partition = case.get("split", group_split(group))
        require(partition in SPLITS, "Invalid split")
        # Earlier manifests hashed the raw spelling. Never move a previously
        # implicit development recording into the holdout during migration.
        if "split" not in case and group != case["group"]:
            require(_split_for_id(case["group"]) == partition, "Pin the original split for this recording group")
        turns = case.get("turns", [])
        source, target, recognition = languages(case, turns)
        sources = [("group", group)]
        if "audio" in case or "pcm_sha256" in case:
            sha = case["pcm_sha256"]
            # A paired replay can reuse audio for the other output language.
            # The portable holdout also compares auto and fixed English on
            # identical annotations. Neither mode may count a recording twice.
            require(valid_hash(sha), "Invalid PCM hash")
            signature = (
                group,
                partition,
                source,
                [tuple(t.get(k) for k in ("start_ms", "end_ms", "text", "speaker", "language")) for t in turns],
            )
            original, targets = audio.setdefault(sha, (signature, {}))
            annotations = case.get("condition"), turns, case.get("checks", [])
            modes, first = targets.setdefault(target, (set(), annotations))
            paired_english = (
                (partition, source, target) == ("holdout", "en", "ko")
                and modes | {recognition} == {"auto", "en"}
                and first == annotations
            )
            require(
                original == signature and recognition not in modes and (not modes or paired_english),
                "Duplicate or inconsistent PCM hash",
            )
            modes.add(recognition)
            sources.append(("path", (root / case["audio"]).resolve()))
        if turns:
            text = " ".join(t["text"] for t in turns)
            sources.append(("transcript", " ".join(unicodedata.normalize("NFKC", text).casefold().split())))
        for identity in sources:
            require(
                seen.setdefault(identity, partition) == partition,
                "Recording, audio or reference crosses split boundaries",
            )
        if partition != split:
            continue
        item = {
            "group": group,
            "target": target,
            "source": source,
            "recognition": recognition,
            "condition": label(case["condition"]),
            "turns": turns,
            "checks": [check_rule(rule, turns) for rule in case.get("checks", [])],
        }
        if "mt" in stages:
            require(turns, "MT trials require timed reference turns")
        if "asr" in stages or "meeting" in stages:
            require("audio" in case, "Audio required for ASR and meeting trials")
            item.update(audio=(root / case["audio"]).resolve(strict=True), pcm_sha256=case["pcm_sha256"])
            samples = len(read_pcm(item)) // 2
            require("asr" not in stages or samples <= 600 * 16000, "ASR clip exceeds ten minutes")
            item["samples"] = samples
        for turn in turns:
            # The shared WER and DER helpers prefer original-recording offsets.
            # In this lab every reference must use the clip's time base.
            for key in ("start_ms", "end_ms"):
                offset = turn.get("source_" + key, turn[key])
                require(type(offset) is int and offset == turn[key], "Reference times must be clip-relative")
            require(
                type(turn["start_ms"]) is int
                and type(turn["end_ms"]) is int
                and isinstance(turn.get("critical", False), bool)
                and 0 <= turn["start_ms"] < turn["end_ms"]
                and turn["text"].strip()
                and ("samples" not in item or turn["end_ms"] * 16 <= item["samples"] + 15),
                "Invalid reference turn",
            )
        require(turns == sorted(turns, key=lambda t: t["start_ms"]), "Unordered reference")
        if any("speaker" in turn for turn in turns):
            require(
                all(isinstance(t.get("speaker"), str) and t["speaker"].strip() for t in turns)
                and len({t["speaker"] for t in turns}) <= 10,
                "Incomplete or excessive speaker labels",
            )
        selected.append(item)
    require(selected, "Empty requested split")
    return selected


def prepare(path, stage, split, pins=None, *, candidates=None):
    data = load(path)
    entries = {label(k): (v, path.parent) for k, v in data["models"].items()}
    if pins:
        for name, spec in load(pins).items():
            require(name not in entries, "Duplicate model ID")
            entries[label(name)] = spec, pins.parent
    baseline = {"policy": "baseline", **data["baseline"]}
    plans, used, observed = [], {}, set()

    def priority(entry):
        name, changes = entry
        return sum(baseline.get(key) != value for key, value in changes.items()), name

    # Keep an isolated experiment's own label when a combination reuses it.
    for name, overrides in sorted(data["candidates"].items(), key=priority):
        label(name)
        variant = {**baseline, **overrides}
        require(
            name != "baseline"
            and set(variant) <= set(AXES["meeting"])
            and all(v["policy"] in POLICIES for v in (baseline, variant))
            and variant != baseline,
            "Invalid or unchanged candidate",
        )
        if candidates is not None and name not in candidates:
            continue
        for part, axes in AXES.items():
            if stage not in (part, "all"):
                continue
            changes = [k for k in axes if baseline.get(k) != variant.get(k)]
            identity = part, tuple(variant.get(k) for k in axes)
            if not changes or identity in observed:
                continue
            observed.add(identity)
            pair = [{k: arm[k] for k in axes} for arm in (baseline, variant)]
            for arm in pair:
                for role in set(axes) - {"policy"}:
                    key = arm[role]
                    require(key in entries, "Missing model ID for selected stage")
                    if key not in used:
                        used[key] = model(key, *entries[key])
                    require(used[key]["role"] == role, "Wrong model role")
            plans.append({"stage": part, "candidate": name, "axes": changes, "arms": pair})
    require(plans, "No changed axis for selected stage")
    plans.sort(key=lambda p: (list(AXES).index(p["stage"]), len(p["axes"]), p["candidate"]))
    stages = {p["stage"] for p in plans}
    if "meeting" in stages and "speaker" in entries:
        used["speaker"] = model("speaker", *entries["speaker"])
    identities = set()
    for spec in used.values():
        files = spec["files"]
        pins = tuple(sorted(files.items())) if spec["role"] == "asr" else next(iter(files.values()))
        identity = spec["role"], spec["translator"], pins
        require(identity not in identities, "Multiple model IDs refer to the same checkpoint and translator")
        identities.add(identity)
    cases = cases_for(data["cases"], path.parent, split, stages)
    if any(m.get("lab_adapter") for m in used.values()):
        require(
            split == "development" and all(c["recognition"] == "auto" for c in cases),
            "External lab adapters are restricted to development clips with automatic recognition",
        )
    if any(m["english_only"] for m in used.values()):
        require(
            all(c["source"] == c["recognition"] == "en" for c in cases),
            "English-only checkpoints require English input and fixed English recognition",
        )
    verify_models(used)
    return plans, used, cases
