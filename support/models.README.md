# CueThread local models

The application contains a relocatable CPython 3.12 runtime, separate ASR and speaker package trees and a prebuilt Metal llama-server. Only the installer can access public HTTPS endpoints. It uses Python’s standard library with a bundled CA store. The on-device inventory and recommendation require no network. The UI receives no file paths.

## Packaging on an Apple Silicon development machine

Build with the pinned llama.cpp checkout (1579b02545274244eb159d204218d8dfab37baf0), CMake, mlx-qwen3-asr 0.4.4 and MLX 0.31.2 from the developer ASR installation. Use the separate sherpa-onnx 2.0.4 installation for speakers. The legacy helpers `install_models.py` and `speaker_install.py` prepare these build inputs and download models if invoked. They are not part of the end-user installation.

The packager reads developer releases from LocalModels and SpeakerModels or absolute `CUETHREAD_BUILD_ASR` and `CUETHREAD_BUILD_SPEAKER` overrides. It requires /opt/homebrew/opt/python@3.12 and its OpenSSL 3, mpdecimal and xz libraries. Run `CUETHREAD_REBUILD_RUNTIME=1 bash support/build-app.sh` to refresh the cache after changing the inputs. Check third-party redistribution terms before public release. The build script uses a Developer ID identity when available and falls back to ad hoc signing. Notarization is a separate step.

## Model storage

`support/catalog.json` is embedded by Rust and pins all downloadable files by size, SHA-256 and source. Profiles refer to shared component IDs. A single explicit installation requests only missing bytes. The temporary files and final component directories use the same volume. Additional free space equals missing bytes plus 64 MiB of working space. Each file is checked before publication and an interrupted transfer can resume via HTTP Range. Replacing a valid current model never requires deleting it first.

`~/Library/Application Support/CueThread/LocalModels` holds components, partial transfers and the selection. Use an absolute `CUETHREAD_MODEL_HOME` to isolate an evaluation. Legacy version 1 releases remain read-only. Inventory checks sizes and legacy manifests. Explicit verification checks all hashes and excludes damaged files. Workers resolve IDs using a fresh inventory when opening a changed selection. Activation is an atomic update of `selection.json` after real inference. Failed model switches preserve the prior usable selection.

Repairs stage verified files before replacing a component. The next locked operation on that component resolves any interrupted swap. Inventory scans never modify files.

Cached timings depend on the sample, platform, component file hashes and benchmark revision. Bump `BENCHMARK_REVISION` in `src/setup.rs` when inference or timing rules change. Missing or stale keys invalidate timings without changing the active profile.

`--model-report` prints the local recommendation and inventory. `--activate-installed <profile-id>` verifies and benchmarks an already present profile and makes it active. It does not download weights. Valid translation profiles are light, balanced, efficient and accurate. The separate speaker check uses speaker.

Inference uses local absolute model paths and no model updates. Audio stays as
mono 16 kHz PCM in the Rust/Python pipe; no temporary audio or transcript files
are created by the adapters. Qwen keeps a `Session` for repeated calls. Hy-MT3
uses an app-owned llama-server bound only to `127.0.0.1` with a new random API key,
web UI/logging disabled, and `--offline`. The Python worker rejects external DNS
and sockets, ignores proxies, and disables Hub downloads/telemetry. It never
executes transcript content. Translation uses at most three prior strings as
context; optional second-pass Qwen recognition accepts at most 30 seconds of
audio and disables optional alignment and diarization models.

Primary recognition calls the native `Session.init_streaming`, `feed_audio`, and
`finish_streaming` API in the pinned 0.4.4 runtime. One Session/model serves two
separate channel states (0=system, 1=microphone), avoiding duplicate 1.7B weights.
`stream_start_for(channel)` performs a one-time discarded 500ms silence warmup
and creates fresh utterance state; subsequent starts preserve the loaded model.
`stream_append_for(channel, pcm, finish)` takes ordered 16kHz s16le audio, at most
one second per append. Call every 250–500ms; the SDK buffers smaller packets and
decodes every 500ms. An empty result before a full chunk is normal. Set `finish`
at a VAD pause (an empty final tail is valid), then start the next utterance.
The SDK bounds the acoustic decode window to 12 seconds and handles silence
commit, word carry, prefix rollback, and reusable 8-second encoder/KV blocks.
Each audio window is decoded again as it grows. Two lanes share one worker.
The production replay records queue lag, capture gaps, and per-call durations
for each lane on the target Mac.

`StreamTranscript.text` is the **whole current utterance hypothesis**, not a
delta. `is_final` records the caller's VAD finish, not model confidence.
`stable_text` is the SDK's rollback heuristic after checking it is still a prefix
of the current hypothesis. A later hypothesis may revise it; the SDK exposes no
separate volatile field. A worker failure/cancellation resets both lane states,
so both active lanes must be started again after recovering.

Cold model loading is bounded to 90 seconds; warm translation and ASR waits are
25/40 seconds. Errors kill the whole worker group, so late responses cannot be
applied to new requests. The app calls `set_cancellation(Arc<AtomicU64>, expected)`
per job and increments that generation on stop/restart. All waits poll every
50 ms and cancel the owned process group. `Models::stop()` releases loaded
workers. Rust Drop sends TERM then KILL and reaps children; Python has EOF/TERM
cleanup and a parent-death watchdog for app force-quit.

Offline verification (no model download):

```sh
python3 -I -B tests/test_model_support.py
cargo test --offline --locked models::tests
```

Upstream API references:
[Hy-MT3 model card](https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF),
[mlx-qwen3-asr v0.4.4 Session API](https://github.com/moona3k/mlx-qwen3-asr/blob/v0.4.4/mlx_qwen3_asr/session.py),
[llama.cpp server at the pinned commit](https://github.com/ggml-org/llama.cpp/blob/1579b02545274244eb159d204218d8dfab37baf0/tools/server/README.md).
