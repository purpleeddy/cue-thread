# Offline speaker embeddings

`src/speaker_engine.rs` runs one private Python worker per active speaker session.
The worker loads the real WeSpeaker VoxCeleb ResNet34 verification model and
returns 256 learned features. Identity matching and L2 normalization belong to
the Rust session caller. Input is mono signed 16-bit little-endian PCM at 16kHz.
No audio/transcript is sent in process arguments, uploaded, logged, or persisted.
The inference worker contains no network code.

## Installation

Use the optional speaker install button in Settings. The bundled interpreter runs a separate set of packages for speaker inference. A valid model under LocalModels/components/speaker takes priority, followed by the existing read-only SpeakerModels installation. The legacy `speaker_install.py` is a developer packaging helper.

## Distribution pins and attribution

The official sherpa-onnx [speaker model release](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speaker-recongition-models)
distributes `wespeaker_en_voxceleb_resnet34.onnx` (26,534,404 bytes), SHA-256:

```text
6928c40c3b5c695352998c261cb6f2250c4e52a991e324c0f63c2e10fe7c31f8
```

This hash includes the official December 7, 2026 global-mean feature
normalization fix. Older exports produced high similarity between different
speakers; see the [upstream issue and fix](https://github.com/k2-fsa/sherpa-onnx/issues/4405).
The worker rechecks the full model SHA-256 on every load. Do not substitute an
older model or reuse speaker centroids across different model hashes.

`speaker-requirements.txt` pins official Apple Silicon wheels and their SHA-256
hashes: sherpa-onnx 2.0.4, sherpa-onnx-core 2.0.4, NumPy 2.4.6. Installation uses
binary wheels, hash enforcement, and no dependency resolution or source builds.
Distribution metadata is available from [sherpa-onnx](https://pypi.org/pypi/sherpa-onnx/2.0.4/json),
[sherpa-onnx-core](https://pypi.org/pypi/sherpa-onnx-core/2.0.4/json), and
[NumPy](https://pypi.org/pypi/numpy/2.4.6/json).

The model is by the WeSpeaker team, trained on VoxCeleb and exported for
sherpa-onnx. WeSpeaker's [model license statement](https://github.com/wenet-e2e/wespeaker/blob/9ce7995648a281ba6ce6f4e7a33941672ef22779/docs/pretrained.md#model-license)
identifies VoxCeleb pretrained weights as CC BY 4.0. sherpa-onnx code is Apache
2.0; NumPy is BSD licensed. Their installed wheel metadata includes license text.

## Runtime contract and bounds

Call `SpeakerEngine::open()` once on a background lane. Reuse
`embed(&mut self, pcm: &[i16]) -> Result<Vec<f32>, String>` for the session, then
drop it. A short, silent, low-signal, or unusable clip returns `Ok(Vec::new())`;
the caller should defer identity assignment and keep the runtime. `Err` means a
model/runtime/protocol failure. Usable input spans 0.9–12 seconds.

Inference uses the CPU provider with one inference thread and numerical thread
limits of one. The worker lowers its process priority. It does no polling work
except a one-second parent-liveness watchdog. PCM request size and result size
are bounded; request IDs must match. Load and inference timeouts are 25 and 5
seconds. A timed-out or malformed reply poisons that worker. Drop kills/reaps it,
and the watchdog exits if the app disappears during native inference. Core dumps
are disabled in the worker.

## Reproducible checks

```sh
cargo test --locked speaker_engine::tests -- --include-ignored
/opt/homebrew/bin/python3.12 -I support/speaker_check.py
/opt/homebrew/bin/python3.12 -I support/speaker_check.py --seconds 4
```

The Python check downloads 14 hash-pinned public WAVs from the official speaker
model release into memory. Seven references and seven held-out clips represent
three real speakers. It checks identity ranking, same/different cosine ranges,
finite vectors, deterministic repeat inference, and rejection followed by model
reuse. It never records the microphone or plays audio. The ignored Rust test
checks the actual installed runtime/IPC path using an in-memory synthetic tone;
speaker discrimination is checked with public speech, not the tone.
