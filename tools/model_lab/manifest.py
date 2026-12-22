"""Resolve and verify local inputs before any benchmark processes start."""

import hashlib
import json
import re
import unicodedata
import wave
from pathlib import Path

from tools.nemotron.prepare import FILES as NEMOTRON_FILES

ROOT = Path(__file__).resolve().parents[2]
CATALOG = {
    name: component
    for filename in ("catalog.json", "portable_catalog.json")
    for name, component in json.loads((ROOT / "support" / filename).read_bytes())["components"].items()
}
SPLITS = ("development", "validation", "holdout")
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


POOL = load(Path(__file__).with_name("pool.json"))
RESEARCH = POOL["candidates"]


def asr_pins(candidate):
    if "stride_ms" in candidate:
        return {**POOL["nemotron_shared"], "encoder.int8.onnx": candidate["sha256"]}
    return {"model.bin": candidate["sha256"]}


def model(name, entry, root):
    """Catalog entries cannot be overridden by a locally supplied checksum."""
    custom = isinstance(entry, dict)
    path = root / (entry["path"] if custom else entry)
    require(not path.is_symlink(), "Expected a real model file or directory")
    path = path.resolve(strict=True)
    if name in CATALOG:
        require(not custom, "Use the catalog path form for a catalog component")
        files = {item["path"]: item["sha256"] for item in CATALOG[name]["files"]}
    else:
        require(
            custom
            and set(entry) <= {"path", "sha256", "files", "translator"}
            and ("files" in entry) != ("sha256" in entry),
            "Missing or conflicting model pins",
        )
        files = entry["files"] if "files" in entry else {"model.bin" if path.is_dir() else path.name: entry["sha256"]}
    require(
        files and all(Path(key).name == key and valid_hash(value) for key, value in files.items()), "Invalid model pin"
    )
    role = "speaker" if name == "speaker" else "asr" if path.is_dir() else "mt"
    translator = entry.get("translator", "hy") if custom else "hy"
    require(translator == "hy" or (role == "mt" and translator == "tri"), "Unknown translator")
    # Bind route restrictions to the bytes, including manually supplied aliases.
    require(name not in RESEARCH or RESEARCH[name]["sha256"] in files.values(), "Research candidate pin mismatch")
    english_only = False
    for candidate in RESEARCH.values():
        if candidate["sha256"] not in files.values():
            continue
        require(
            candidate["route"] == role and candidate.get("translator", "hy") == translator,
            "Disabled checkpoint or unsupported research route",
        )
        if role == "asr":
            require(files == asr_pins(candidate), "Research pins must match the active ASR files")
        english_only |= candidate.get("english_only", False)
    if role == "asr":
        require(
            set(files) in ({"model.bin"}, NEMOTRON)
            or ("config.json" in files and "model.bin" not in files and NEMOTRON.isdisjoint(files)),
            "Unpinned or incomplete ASR configuration",
        )
    else:
        require(
            len(files) == 1 and path.name in files and path.suffix == (".onnx" if role == "speaker" else ".gguf"),
            "Wrong model file",
        )
    return {"role": role, "path": path, "files": files, "translator": translator, "english_only": english_only}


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


def group_split(group):
    # Stable when new recordings arrive. A group's variants always travel together.
    bucket = int(hashlib.sha256(group.encode()).hexdigest(), 16) % 5
    return SPLITS[0 if bucket < 3 else bucket - 2]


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


def cases_for(items, root, split, stages):
    seen, ids, audio, selected = {}, set(), set(), []
    for case in items:
        require(case["id"] and case["id"] not in ids, "Duplicate or empty case ID")
        ids.add(case["id"])
        group = case["group"]
        require(isinstance(group, str) and group.strip(), "Missing recording group")
        partition = case.get("split", group_split(group))
        require(partition in SPLITS, "Invalid split")
        turns = case.get("turns", [])
        sources = [("group", group)]
        if "audio" in case or "pcm_sha256" in case:
            sha = case["pcm_sha256"]
            require(valid_hash(sha) and sha not in audio, "Duplicate or invalid PCM hash")
            audio.add(sha)
            sources.append(("path", (root / case["audio"]).resolve()))
        if turns:
            text = " ".join(t["text"] for t in turns)
            sources.append(("transcript", " ".join(unicodedata.normalize("NFKC", text).casefold().split())))
        for source in sources:
            require(
                seen.setdefault(source, partition) == partition,
                "Recording, audio or reference crosses split boundaries",
            )
        if partition != split:
            continue
        target = case["target"]
        source = case.get("source", "en" if target == "ko" else "ko")
        recognition = case.get("recognition", source)
        require(
            source in ("en", "ko") and target in ("en", "ko") and recognition in ("auto", "en", "ko"),
            "Invalid language settings",
        )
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


def prepare(path, stage, split, pins=None):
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
    if any(m["english_only"] for m in used.values()):
        require(
            all(c["source"] == c["recognition"] == "en" for c in cases),
            "English-only checkpoints require English input and fixed English recognition",
        )
    verify_models(used)
    return plans, used, cases
