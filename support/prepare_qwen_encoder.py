#!/usr/bin/env python3
"""Derive the acoustic INT8 checkpoint from CueThread's pinned local Qwen installation."""

import argparse
import hashlib
import json
import os
from importlib.metadata import version
from pathlib import Path
from shutil import copyfile
from tempfile import TemporaryDirectory

from install_models import QWEN_REV, QWEN_SHA

PRECISION = {"bits": 8, "group_size": 64, "mode": "affine"}
MODEL_FILE = "model.safetensors"
CONFIG_FILES = (
    "config.json",
    "chat_template.json",
    "generation_config.json",
    "merges.txt",
    "preprocessor_config.json",
    "tokenizer_config.json",
    "vocab.json",
)


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def derive_weights(source, destination, config):
    import mlx.core as mx
    import mlx.nn as nn
    from mlx.utils import tree_flatten
    from mlx_qwen3_asr.config import Qwen3ASRConfig
    from mlx_qwen3_asr.model import Qwen3ASRModel

    mx.set_default_device(mx.gpu)
    weights = mx.load(str(source))
    model = Qwen3ASRModel(Qwen3ASRConfig.from_dict(config))
    layers = [
        name
        for name, layer in tree_flatten(model.leaf_modules(), is_leaf=nn.Module.is_module)
        if name.startswith("audio_tower.") and isinstance(layer, nn.Linear)
    ]
    del model

    converted = []
    for name in layers:
        weight_key = name + ".weight"
        raw = weights[weight_key]
        if raw.ndim != 2 or raw.shape[-1] % PRECISION["group_size"]:
            continue
        scales_key = name + ".scales"
        biases_key = name + ".biases"
        if scales_key in weights or biases_key in weights:
            raise ValueError(f"The acoustic layer is already quantized: {name}")
        packed, scales, biases = mx.quantize(raw, **PRECISION)
        mx.eval(packed, scales, biases)
        weights.update({weight_key: packed, scales_key: scales, biases_key: biases})
        converted.append(name)

    if not converted:
        raise ValueError("No supported acoustic linear layers were available")
    mx.save_safetensors(str(destination), weights)
    return sorted(converted)


def prepare(release, output):
    release = release.resolve(strict=True)
    output = output.parent.resolve(strict=True) / output.name
    if os.path.lexists(output) or output.is_relative_to(release):
        raise ValueError("Use a fresh output path outside the installed release")

    manifest = json.loads((release / "manifest.json").read_text(encoding="utf-8"))
    if manifest["qwen_revision"] != QWEN_REV or manifest["qwen_sha256"] != QWEN_SHA:
        raise ValueError("The installed Qwen checkpoint does not match the pinned model")
    source = release / "qwen"
    parent_weights = source / MODEL_FILE
    if sha256(parent_weights) != QWEN_SHA:
        raise ValueError("The installed Qwen weights failed the SHA-256 check")

    with TemporaryDirectory(prefix=".qwen-encoder-", dir=output.parent) as temporary:
        staged = Path(temporary)
        for name in CONFIG_FILES:
            copyfile(source / name, staged / name)
        config = json.loads((staged / "config.json").read_text(encoding="utf-8"))
        if config.get("quantization_config") != PRECISION:
            raise ValueError("The source must have an 8-bit affine decoder with group size 64")

        weights = staged / MODEL_FILE
        converted = derive_weights(parent_weights, weights, config)
        (staged / "quantization_config.json").write_text(json.dumps(PRECISION) + "\n", encoding="utf-8")
        record = {
            "schema": 1,
            "parent_revision": QWEN_REV,
            "parent_sha256": QWEN_SHA,
            "model_sha256": sha256(weights),
            "model_bytes": weights.stat().st_size,
            "quantization": PRECISION,
            "converted_layers": converted,
            "device": "metal",
            "versions": {"mlx": version("mlx"), "mlx-qwen3-asr": version("mlx-qwen3-asr")},
        }
        (staged / "derived-model-manifest.json").write_text(
            json.dumps(record, indent=2) + "\n", encoding="utf-8"
        )
        if os.path.lexists(output):
            raise FileExistsError(output)
        staged.rename(output)
    print(f"Quantized {len(converted)} acoustic linear layers ({record['model_bytes']:,} bytes)")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "release", type=Path, help="Installed release directory containing manifest.json and qwen/"
    )
    parser.add_argument("output", type=Path, help="New checkpoint directory under an existing parent")
    args = parser.parse_args()
    prepare(args.release, args.output)


if __name__ == "__main__":
    main()
