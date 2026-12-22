# Local model lab

Run from the repository root with Python 3.11+ and a trusted CueThread build
with its runtimes. Meeting replay needs `ffmpeg` and `ffprobe` on
`PATH`. The lab uses the Python standard library and tracked scoring helpers in
`tests/`. It uses local weights only and never installs, selects or promotes models.

Keep manifests, inputs and results under an ignored private directory such as
`.local/model-lab/`. Use only material approved for evaluation. Use anonymous
model, experiment and condition labels. These labels appear in both reports.

## Run

Set `APP` to the CueThread executable. The offline CLI works without the
`private-cli` Cargo feature. The research-only Nemotron and Tri adapters
require the `model-lab` feature. On macOS this feature also enables the
Windows and Linux Qwen CPU backend for offline comparison. Build it in a
separate app bundle. CPU results on Apple Silicon do not predict x86 latency.

```sh
CUETHREAD_APP_OUTPUT="$PWD/.local/lab.app" bash support/build-app.sh --features model-lab
APP="$PWD/.local/lab.app/Contents/MacOS/CueThread"
```

With a local manifest and the corresponding weights in place, run the lab.

```sh
M=.local/model-lab/manifest.json
python3 -m tools.model_lab check "$M" --stage all
python3 -m tools.model_lab run "$M" --stage all --binary "$APP" --out .local/model-lab/run1
python3 -m unittest discover -s tests -p 'test_model_lab*.py'
```

`check` verifies the plan, model files and selected inputs without inference.
`run` requires a new directory. It repeats baseline, candidate, candidate,
baseline serially per case and experiment. `--cycles N` repeats this entire
sequence. Each trial starts a fresh process. OS caches remain uncontrolled.
A temporary model home separates trials from the app's installed models.
The lab removes ambient `CUETHREAD_*` overrides and deletes the temporary
audio, transcripts and raw journals on exit.

| Stage | Offline CLI | Inputs | Changed axes |
|---|---|---|---|
| `asr` | `--probe-asr` | Raw PCM, no reference hints, up to 10 minutes | ASR |
| `mt` | `--eval-translate` | Timed source text in order, one context per recording | MT |
| `meeting` | `--eval-meeting --stop-at-eof` | Paced, single-track audio | ASR, MT, policy or combination |

`all` runs applicable stages in this order. Isolated stages deduplicate identical
model comparisons. Meeting comparisons run single-axis experiments before
combinations. Include each desired control explicitly. A combined change alone
does not tell you which component caused the difference.

## Manifest

Replace sample paths and the hash below with local values. Relative paths use
the directory of their JSON file. Catalog IDs use SHA-256 pins from
[`support/catalog.json`](../../support/catalog.json) and
[`support/portable_catalog.json`](../../support/portable_catalog.json)
(`qwen06cpu` and `qwen17cpu`). Point each CPU ID at its complete component
directory, including the tokenizer and all weight shards. ASR takes a directory,
MT a GGUF file. To qualify a meeting with speaker labels, add
`"speaker": "weights/wespeaker_en_voxceleb_resnet34.onnx"` to `models`.
Only that catalog-pinned file is copied into the temporary model home.
Without it the lab can still run diagnostics and reports `missing_speaker_model`.

```json
{
  "models": {
    "wsmall": "weights/wsmall",
    "turbo": "weights/turbo",
    "hy18q4": "weights/Hy-MT3-1.8B-Q4_K_M.gguf",
    "hy18q8": "weights/Hy-MT3-1.8B-Q8_0.gguf"
  },
  "baseline": {"asr": "wsmall", "mt": "hy18q4"},
  "candidates": {
    "speech": {"asr": "turbo"},
    "translation": {"mt": "hy18q8"},
    "earlier": {"policy": "responsive"},
    "combined": {"asr": "turbo", "mt": "hy18q8", "policy": "responsive"}
  },
  "cases": [
    {
      "id": "clip01", "group": "recording01", "condition": "quiet",
      "split": "development", "target": "ko", "recognition": "en",
      "audio": "clip01.wav", "pcm_sha256": "<64 lowercase hex characters>",
      "turns": [
        {"start_ms": 100, "end_ms": 2300, "text": "Do not send 15 files.", "critical": true}
      ],
      "checks": [
        ["files", "파일"],
        {"kind": "number", "source": "15|fifteen", "target": "15", "turn": 0},
        {"kind": "negation", "source": "do not|don't", "target": "않|마세요", "turn": 0}
      ]
    }
  ]
}
```

- ASR and meeting use mono 16 kHz S16LE `.pcm` or PCM16 WAV. Hash the raw
  samples, excluding the header. Both paths use the same verified samples.
  MT-only cases need no audio. Include complete timed reference turns for WER,
  CER, speaker assignment and blind review. Never substitute a model transcript
  for an independently checked reference. Empty references leave those metrics
  unavailable. Turn times are clip-relative. Remove recording offsets from
  imported references. If `source_start_ms` or `source_end_ms` are present
  they must match `start_ms` and `end_ms`.
- `target` is `en` or `ko`. `source` defaults to the opposite language.
  Set it equal to `target` for exact passthrough tests. `recognition` defaults
  to `source` and accepts `auto`. Policy choices are `baseline` (default),
  `responsive`, `conservative` and `adaptive`. Adaptive uses baseline timing by
  default and conservative timing under sustained pressure.
- `group` identifies the original recording across all cuts and variants.
  Supply the whole split inventory in one manifest. The default selection is
  `--split development`. Use `validation` or `holdout` explicitly. Omitting
  `split` assigns the group deterministically by SHA-256 bucket, approximately
  60/20/20. Duplicate case IDs and PCM hashes are rejected. Groups, audio paths
  and normalized full transcripts cannot cross splits. Preserve the reviewed
  assignment when adding new cases.
- `checks` are case-insensitive regular expressions. A pair denotes a term.
  Objects accept `term`, `number` and `negation`. A zero-based `turn` requires
  time overlap. Add `speaker` to all turns for diarization, up to ten speakers.
  A speaker check can specify the label directly or inherit it from the turn.
  Replay maps anonymous profiles to reference speakers by maximum overlap.
  Each labeled meeting trial in both arms needs at least one profile that
  overlaps a reference speaker. Missing matches, invalid labels and speaker
  errors or notices block review even if both arms have equal DER.
  MT-only checks use supplied labels. These checks are diagnostic proxies.

Additional pins can be inline or in `--pins extras.json`, a separate object
mapping new IDs to the same entries. Supply a trusted SHA-256 for each file.
A single `sha256` on a directory denotes `model.bin`. Multi-file directories
require `files`, including all model, config and tokenizer files. The binary
must support the chosen format and may impose additional checks.

```json
{
  "trial_mt": {"path": "local.gguf", "sha256": "<sha256>", "translator": "tri"},
  "trial_asr": {"path": "local-asr", "sha256": "<sha256>"},
  "nemotron": {
    "path": "nemotron/560ms",
    "files": {
      "encoder.int8.onnx": "<sha256>", "decoder.int8.onnx": "<sha256>",
      "joiner.int8.onnx": "<sha256>", "tokens.txt": "<sha256>"
    }
  }
}
```

## Research-only candidates

[`pool.json`](pool.json) records the source revisions, build-specific SHA-256
pins and permitted routes. These weights stay outside the release catalog
and app bundle. The helper only reads already staged local files. It cannot
download, install or activate models.

```sh
python3 -m tools.model_lab.pool
python3 -m tools.model_lab.pool whisperbase whisperbaseen tinyen nemotron160 nemotron560 triq8 --export pins.json
python3 -m tools.model_lab.pool opus_en_ko opus_ko_en m2m100
python3 -m tools.model_lab check "$M" --pins .local/model-lab/pins.json --stage meeting
```

Supply `--root DIR` to replace the default `.local/model-lab` staging directory.
`--export` writes a new file there with relative paths. Reference the selected
IDs in `baseline` or `candidates` and use the same `--pins` file for `run`.

- Whisper Base, Base.en and Tiny.en use Q5_1. The two English-only checkpoints
  require English source and fixed English recognition. The lab rejects
  incompatible cases before inference, including renamed checkpoints.
- Nemotron uses four unpacked files per stride. The index pins the encoder and
  three shared files. The helper also verifies the original archive when present.
  Tri Q8 is pinned to this local GGUF conversion and requires the Tri translator.
- The three int8 CTranslate2 bundles are offline MT controls only. Verification
  checks both the model and tokenizer. Follow the OPUS vocabulary caveat below.
  The pinned server rejected both Hy-MT2 1.25-bit and 2-bit files with a
  `gguf_init` offset mismatch. Both remain disabled.

## Read results

`report.md` compares the two arms. `report.json` retains counts, hashes,
sample sizes, missing observations and candidate-minus-baseline differences
between each pair's medians. Scorecards separate stage, profile, direction,
recognition mode and condition. Rates are fractions. The CLI exits 0 after
collecting results, 1 for failed child trials and 2 for invalid inputs. Inspect
`eligibility.blockers` even after a successful run. If no common automatic
checks were scored on successful pairs, the report says “No checks” and
`check_losses` and `check_gains` are null. Failed trials and same-language
passthrough controls cannot qualify a translator.

- ASR reports pooled English word errors or Korean character errors after
  normalization. Probe RTF uses elapsed time divided by audio duration.
  `replacement_chars` and `candidate_replacement_chars` count raw U+FFFD
  characters in the primary and optional verification transcripts separately.
  Either count blocks qualification even if normalized WER or CER is zero.
  Meeting compute RTF uses summed ASR decode durations over the same audio.
  Neither predicts UI delay. MT reports elapsed translation time per turn.
  The lab verifies the exact source text or its UTF-8 SHA-256 digest in
  `input.source_sha256` for each turn. Rebuild the app for Korean-target
  trials if its native output has only the legacy fingerprint. The digest
  stays in private trial output and is omitted from the reports.
- `source_han_only_rows` and `target_han_only_rows` count retained rows
  whose letters are all Han ideographs, including a single interjection.
  The source count covers ASR output and the target count covers translated
  output. Mixed Korean or English text does not count. Review these rows
  in context. A name can legitimately use Han characters, so the counts
  alone do not disqualify a model.
- Meeting P50/P95 use nearest rank. First-visible source and target times are
  relative to caption onset at a UI tick. Drain-only displays are excluded.
  Stable translation uses the last uninterrupted final text pair and end
  boundary, measured from the ASR boundary minus observed trailing quiet.
  Missing voice boundaries remain missing. Status, drop and error counts
  remain visible independently of latency. Revised exposure sums the time
  superseded text was visible per row, excluding simple prefix extensions.
- For clips at least ten minutes long, drift compares the last five minutes
  with the first five. Rising P95 pending translations flags backlog growth.
  Each experiment needs at least three independent recordings per direction
  for sustained throughput. Each recording needs a successful paired replay
  of at least 30 minutes with timed references, complete turn coverage
  and queue observations in both windows. Use
  `--stage meeting` for these long recordings. Repeated ABBA cycles, cuts and
  condition variants from the same `group` count once. Reports expose the
  count as `sustained_recordings` and omit the recording names.

## Paired translation regression checks

The development set has 1,072 translation prompts per direction and eight
same-language controls per language. Each prompt starts with empty context.
Run each binary against the same exported inputs and pinned weights.

```sh
D=.local/model-lab/prompts
python3 -m tools.model_lab.challenges export "$D"
for direction in en-ko ko-en en-en ko-ko; do
    for build in before after; do
        ".local/model-lab/$build.app/Contents/MacOS/CueThread" --eval-translate "$D/$direction.jsonl" \
          --target "${direction#*-}" --hy-model "$GGUF" --out "$D/$build-$direction.jsonl"
    done
    python3 -m tools.model_lab.challenges score "$direction" "$D/after-$direction.jsonl" \
      --baseline "$D/before-$direction.jsonl" || exit $?
done
```

Use absolute paths for `GGUF` and the same isolated model home for both builds.
The comparison checks timestamps and exact source text or its SHA-256 digest.
For archived runs that omit both, only a paired comparison with matching
native fingerprints is supported. This establishes agreement between the
two runs but cannot independently verify the original prompt.
It exits with status 1 for a lost check, a new error or review, or an increase
in replacement characters. Invalid or unpaired inputs return 2. Review the
reported case IDs even when the overall match count rises. These are synthetic
checks for specific facts and wording. They do not qualify a model for release.

## Optional human review

Run with `--blind` to export **private transcript text** for MT and meeting
turns. Keep `private-key.json` separate from the reviewer. Give authorized
reviewers only `blind.json`. It contains a shuffled first-pair sample with
randomized left/right assignment. Reviewers set `winner` to `left`, `right` or
`tie` and both `left_critical` and `right_critical` to booleans indicating
critical errors. Edit only those three fields. The private key binds each
reference and both options to their original sides. Reordering tasks is fine.
Older keys without task hashes or distinct-output sampling require a fresh
export and review. Score the
completed local copy with

```sh
python3 -m tools.model_lab review .local/model-lab/run1 \
  --ratings .local/model-lab/ratings.json --out .local/model-lab/review1
```

The internal screen requires held-out meeting evidence, P95 first source
≤1,500 ms, first target <3,600 ms, stable translation <1,600 ms and ASR ratio
<0.8. Check drops, missing translations, regressions, growing queues and new
critical errors. Each direction needs at least 300 independently reviewed
utterances, including 100 premarked `critical` turns. Repetitions and identical
normalized reference text count once per experiment, stage and direction.
If another condition produces different captions for the same reference,
reviewers see each distinct pair. `comparisons` counts these pairs for
wins, losses, ties and new critical errors. `reviewed` and `critical`
count unique references for the quotas.
More losses than wins in blind review block a candidate independently of
critical errors. Every reference turn must overlap a completed nonempty
caption. The report flags reduced turn coverage against the baseline even
when word error is unchanged. Missing references, absent automatic checks or
unassessed semantic quality each prevent qualification.
Verify reviewer independence, reference quality and test coverage manually.
Passing a scorecard only makes it available for manual review.

## Optional offline CTranslate2 experiment

`tools.model_lab.ct2` is a separate development-only CPU experiment. It uses an
existing environment with CTranslate2, Transformers, PyTorch, SentencePiece and
Sacremoses. It never downloads files. Supply a complete local checkpoint and
its sibling Hub metadata file, for example `assets/opus-mt-tc-big-en-ko/` and
`assets/opus-mt-tc-big-en-ko.json`. The metadata must include the original
revision, sizes, Git blob IDs and LFS SHA-256 digests. The adapter checks these
against a pinned metadata digest, verifies the local files and disables remote
code. Reuse only locally generated bundles with their `snapshot.json`.

```sh
D=.local/model-lab
P="$D/venv/bin/python"
N=opus-mt-tc-big-en-ko
"$P" -m tools.model_lab.ct2 convert "$D/assets/$N" --out "$D/$N-int8"
"$P" -m tools.model_lab.ct2 run "$D/$N-int8" "$D/development-en.jsonl" \
  --target ko --out "$D/opus-en-ko-run" --threads 4 --beam 1
```

Use `opus-mt-tc-big-ko-en` for the reverse direction. `m2m100_418M` supports
both directions from one bundle and uses a target language prefix. For both
pinned OPUS exports, `vocab.json` matches the target SentencePiece IDs. Only
5 of 32,000 source IDs match. The default `--opus-input source-ids` preserves
source SentencePiece indices when looking up CT2 embeddings. Compare with
`--opus-input hf` for the released tokenizer mapping. Inspect the unknown token
count and output quality before interpreting either result. Both exports have
a shared embedding table, so this mapping remains an experimental assumption.

Supply one development turn per JSONL line with `start_ms`, `end_ms` and
`text`. Any explicit `split` must be `development`. The adapter translates each
turn independently. The private `results.jsonl` follows the target-specific
`--eval-translate` fields. `summary.json` records import and model startup
excluding hash checks, the first call, and subsequent call timings in ms.
Calls include tokenization, CPU decoding and detokenization. The default batch
size of one measures per-turn latency. With `--batch-size N` above one the
summary measures whole batches and row `translation_ms` is null. These runs
cannot establish meeting latency or qualify a model for promotion.
