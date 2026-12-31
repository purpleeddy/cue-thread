# Local model lab

Run from the repository root with Python 3.11+ and a trusted CueThread build
with its runtimes. Meeting replay needs `ffmpeg` and `ffprobe` on
`PATH`. The lab uses the Python standard library and tracked scoring helpers in
`tests/`. It uses local weights only and never installs, selects or promotes models.

Keep manifests, inputs and results under an ignored private directory such as
`.local/model-lab/`. Use only material approved for evaluation. Use anonymous
model, experiment and condition labels. These labels appear in both reports.

## Plan comparisons for one PC

Print the test order before staging weights. Use the target's usable physical
cores and total RAM, including any process limits. Windows and Ubuntu use
`x86_64`. Apple Silicon uses `arm64` and a Metal budget within shared RAM.

```sh
python3 -B -m tools.model_lab.matrix --system windows --arch x86_64 --ram-gib 8 --cores 4
python3 -B -m tools.model_lab.matrix --system macos --arch arm64 --ram-gib 24 --cores 14 --metal-gib 8
```

The ten [planning bands](matrix.py) group tests using memory and core
thresholds informed by the [device budgets](../../docs/design/DEVICE_RECOMMENDATIONS.md).
They neither rate the machine nor predict latency, accuracy or available
memory. The command only prints JSON. It never runs inference, downloads
weights, updates recommendations or reads the app's selection.

- `native` lists standard catalog profiles and the component IDs resolved for
  the target. In each runtime start with the row whose `against` is null.
  Compare each subsequent row with its named control, changing only `axis`.
  On an 8 GiB, four-core PC, start with Whisper Small Q5 and Hy-MT3 1.8B Q4.
- `research_asr` lists additional recognizers to compare in the lab.
  The lab planner requests intermediate Whisper tests only after measuring
  a gap between Small and Turbo. All three variants are always available
  for explicit trials in the app's full catalog. The lab planner does not
  control visibility or promote a trial to a recommendation.
  The Whisper reference points are Tiny, Small and Turbo. Test each on the
  same clips with the same translation model. Keep Qwen CPU and MLX separate.
- `research_mt` keeps the recognizer from the measured pair. If Hy-MT3
  1.8B Q4 and Q8 show a speed versus quality tradeoff on that recognizer,
  the planner adds a separate i1 Q6 comparison against Q4. Complete the
  isolated text screen first. An entry here is never an installable profile.
- `isolated_onnx_cpu` lists standalone ASR probes for the offline CPU
  adapter. Their measurements cannot establish meeting performance.
- `isolated_gguf_mt` lists research translators with a native lab adapter.
  Replay the same reference text before testing a full meeting. Neither
  isolated list contributes to the app's recommendations.

Add `--same-pc-report .local/model-lab/run1/report.json` to consider a
schema 2 development run. Repeat the flag for additional runs from the
same build. The planner matches the SHA-256 of the executable, bundled server,
local inference libraries and associated runtime assets across reports. It also
checks the platform, architecture and model pins. Both arms must report the expected compiled
OS and architecture on every meeting replay. Older reports without the native
build target remain readable for diagnostics. Confirm the physical machine, runtime
libraries and resource limits yourself. Reports omit device identifiers.

The plan's `meeting` field identifies which recordings to use. Each gap must
appear within one baseline-policy meeting card matching the desktop route.
On Apple Silicon use automatic recognition with either translation direction.
On Windows and Linux use fixed English input and Korean output. A development
run with different language settings cannot unlock an extra checkpoint.
To exclude repeats of a single example, the card needs at least two recording
groups and two distinct references. Both arms need labeled, script-supported
source turns and verified translations on every row. One endpoint must meet
the timing limits and the other must miss a limit. An ASR comparison needs
lower WER/CER without a paired regression. An MT comparison needs more
aligned translation hits, no lost checks and identical source rows for
every pair. The runner checks row order, exact text and start/end times
in memory and reports only the count in `paired.matching_source_pairs`.
Equal word or character error rates alone can hide a changed name or number.
Only then can the planner add a predefined same-family test
such as Whisper Medium Q5, an enabled MLX 5/6-bit probe, or Hy-MT3 7B IQ2.
Every added checkpoint still requires its own measurement.

## Quick development checks

Use `quick` for a change to one stage or to reproduce a failed development
case. Omit `--binary` to preview the selected case numbers, configurations,
process count and seconds of paced audio. Loading models, inference and
draining the last translation take additional time.

```sh
M=.local/model-lab/manifest.json
python3 -B -m tools.model_lab.quick "$M" --stage meeting
python3 -B -m tools.model_lab.quick "$M" --stage asr --candidate "$CANDIDATE" --case 1 --binary "$APP"
python3 -B -m tools.model_lab.quick "$M" --stage mt --binary "$APP"
python3 -B -m tools.model_lab.quick "$M" --stage meeting --case 1 --case 2 --binary "$APP"
```

Set `APP` to the executable and `CANDIDATE` to an experiment label in the
manifest. Select a stage where that candidate changes the baseline.

| Stage | Input | Use it to check |
|---|---|---|
| `asr` (default) | Audio without playback waits | Recognition, repetitions and missing words |
| `mt` | Timed reference turns | Translation, numbers and required expressions |
| `meeting` | Audio at normal speed | Streaming, alignment and display delays |

By default the screen picks the shortest case per input language, target,
condition and recognition mode. Text-only cases use character count. Repeat
`--case` with the one-based development positions from `run --progress` to
reproduce specific failures, or pass `--all-cases`. Repeat `--candidate` to
select multiple experiments. Each case runs the shared baseline once and
each distinct candidate once. The next invocation starts fresh.

The JSON summary goes to stdout and progress goes to stderr. A successful
process can still report missed checks. Inspect the counts and compare the
same cases on both sides. Short clips and one pass can miss sustained load
or intermittent failures. Use the full run below for paired timing, blind
review and promotion decisions. Quick checks use development data only
and never write scorecards or update the app's recommendations.

### Checking short replies

Use the public development recordings listed in
[`short-replies.json`](../../tests/fixtures/short-replies.json). Map each video
ID to the corresponding fixture WAV. The helper verifies the recording and
excerpt hashes before writing a new directory. Keep the original nine
replies separate from the eight additional examples.

```python
from pathlib import Path
from tools.model_lab.short_replies import build

recordings = {p.stem: p for p in Path(".local/recordings").glob("*.wav")}
models = {"wsmall": "models/wsmall", "wsmallq8": "models/wsmallq8"}
build(".local/replies-original", recordings, models)
build(".local/replies-extended", recordings, models, extended=True)
```

```sh
for group in original extended; do
  python3 -B -m tools.model_lab.quick ".local/replies-$group/manifest.json" --stage asr --all-cases --binary "$APP"
done
```

Compare complete replies (`checks["term/source_text"]`) and omissions
(`counts.missing_reference_turns`) separately. A confident but unrelated
phrase counts as a mismatch even if the recognizer returned some text.

### Reading a meeting replay

The `first_*` samples use the start of each retained caption as time zero.
They can overlap. Compare them on the same row before attributing a delay
to recognition, scheduling or translation.

| Sample | What the time measures |
|---|---|
| `first_asr` | First nonempty recognition for any source ID in the row |
| `first_source` | First original text shown |
| `first_candidate` | First wording available for translation, even if revised before dispatch |
| `first_dispatch` | First request sent to the translation worker |
| `first_target` | First nonempty text on the target line, including verbatim drafts |
| `first_translated` | First changed target containing the target script, with a distinct source containing the other script |
| `first_sustained_translation` | Start of the first uninterrupted translation visible for at least one second or retained as the final translation |
| `eligible_wait` | Time the dispatched wording waited after it was ready |
| `dispatch_to_result` | Time from the first dispatch to the result for that request and revision |

The event field `candidate_age_ms` refers to the wording actually sent.
A same-language row can display immediately without a translation request.
Use `first_translated` on cross-language speech to exclude early passthrough.
This script check cannot establish meaning or fluency. Numbers alone and
verbatim output have no such timing. The existing `first_target` threshold
still applies to the first visible output.
Unavailable timings, including fields absent from older logs, stay missing.

`translation_interruptions` counts runs of translated text that ended in a
blank, a withdrawal or a return to untranslated output. The sum of their
durations is `interrupted_translation_ms`. A translation can change wording
without a gap. A retry that explicitly keeps the previous text at the same
start time also preserves continuity. Older logs may lack this signal.
Draining the worker alone gives no evidence of additional display time.
These diagnostics describe visibility and do not affect model eligibility.

Check `source_draft_repetitions` and `target_draft_repetitions` even when
the final rows are clean. They count changes to visible drafts that trip
the repetition check. The corresponding `*_draft_repetition_ms` sums time
until those drafts change or disappear. A draft still visible when the log
ends contributes to the count only. These are diagnostics for review.

`asr_finalizing` counts distinct source IDs that reached a final decode.
`asr_unconfirmed` counts those without a nonempty final transcript. It
includes intentionally filtered noise tails (`asr_filtered_tails`).
`asr_withdrawn` counts retracted IDs separately. Listen to the corresponding
audio before classifying an unconfirmed segment as lost speech.

To verify the desktop layout on a Mac, replay a saved `--eval-meeting`
journal in WebKit. This reuses the captured text without loading any model.

```sh
xcrun swift -suppress-warnings tests/ui/test_caption_render.swift "$OUT/events.jsonl" --layout
```

Set `OUT` to the replay output directory. The test follows the target
language, row IDs, revisions and removals for up to 100 visible updates.
Omit `--layout` on an unlocked desktop to measure time through two animation
frames. The test window needs to be visible for that measurement.

## Run

Set `APP` to the CueThread executable. The offline CLI works without the
`private-cli` Cargo feature. The research-only Nemotron, Hy i1, Tri and Gaon adapters
require the `model-lab` feature. On Apple Silicon this also enables MLX 5- and
6-bit checkpoints, an isolated Cohere v2 adapter and the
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
python3 -m unittest discover -s tests -p 'test_model*.py'
```

`check` verifies the plan, model files and selected inputs without inference.
`run` requires a new directory. It repeats baseline, candidate, candidate,
baseline serially per case and experiment. `--cycles N` repeats this entire
sequence. Add `--progress` to print the completed process count to stderr after
each pair. For development meeting runs without `--blind`, a flagged pair
also includes `case` (one-based position in the selected split before
grouping) and `alerts` by baseline or candidate. Check these clips for
replay errors, missing translations, repeated phrases or Han-only output.
The logs omit paths, case names and transcripts. Validation, holdout and
blind runs report only the stage and process count.

Each trial starts a fresh process. OS caches remain uncontrolled.
A temporary model home separates trials from the app's installed models.
The lab clears inherited `CUETHREAD_*`, `DYLD_*` and `LD_*` overrides and deletes
temporary audio, transcripts and raw journals on exit. The runtime must live
next to the executable or in the app bundle. The lab hashes it before and
after each run and rejects changes. The report records relative resource
names and digests in `runtime_files` and a common `runtime_sha256` identifier.
The runner checks for the selected adapters' libraries and server before
starting the first trial. A speech-only run needs no translation server.

`process_wall` covers process creation through exit, including verification,
model startup, replay and shutdown. `translation_verify` records the one-time
i1 checkpoint verification separately. It runs before translation and replay
timers start. Reading the file can warm the OS cache. Use equivalent file
pre-reads on both arms before comparing startup and identify any warm runs.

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
        {"start_ms": 100, "end_ms": 2300, "language": "en", "text": "Do not send 15 files.", "critical": true}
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
- `target` is `en` or `ko`. Turn labels determine the recording's `source`
  (`en`, `ko` or `mixed`). Any explicit `source` must agree. Older single-language
  cases without labels retain the opposite-language default and can still run
  diagnostics. `recognition` defaults to `source` for monolingual cases and
  `auto` for mixed cases. Policy choices are `baseline` (default),
  `responsive`, `conservative` and `adaptive`. Adaptive uses baseline timing by
  default and conservative timing under sustained pressure.
- `group` identifies the original recording across all cuts and variants.
  Supply the whole split inventory in one manifest. The default selection is
  `--split development`. Use `validation` or `holdout` explicitly. Omitting
  `split` assigns the group deterministically by SHA-256 bucket, approximately
  60/20/20. Use unique case IDs. Each PCM hash can appear once per target
  with the same group, split, input language, timed transcript and speaker
  labels. In the English-to-Korean holdout, the same audio may appear once
  in `auto` and once in `en` with distinct IDs, identical conditions, turns
  and checks. Each mode has its own counts. Groups, audio paths and
  normalized full transcripts cannot cross splits.
  Group names must have no surrounding whitespace. The runner uses Unicode NFC
  for matching and splitting. If normalization changes a previous automatic
  assignment, set `split` explicitly to the original value on every variant.
  Preserve the reviewed assignment when adding new cases.
- `checks` are case-insensitive regular expressions. A pair denotes a term.
  Objects accept `term`, `number` and `negation`. A zero-based `turn` requires
  time overlap. Add `speaker` to all turns for diarization, up to ten speakers.
  A speaker check can specify the label directly or inherit it from the turn.
  Replay maps anonymous profiles to reference speakers by maximum overlap.
  Each labeled meeting trial in both arms needs at least one profile that
  overlaps a reference speaker. Missing matches, invalid labels and speaker
  errors or notices block review even if both arms have equal DER.
  MT-only checks use supplied labels. These checks are diagnostic proxies.

### Replay the same public clips across recognizers

Use the four local WAV folders described in
[`tests/bilingual_meeting.py`](../../tests/bilingual_meeting.py).
The following command checks the format, duration and PCM digest of the first
five development clips in each suite. It prints a JSON array with absolute
local paths. Keep it private and use it as the manifest's `cases` value.

```sh
python3 -B tests/bilingual_meeting.py "$PUBLIC" "$FRESH" "$IT" "$ROUND4" \
  --lab-cases 5 > .local/model-lab/cases.json
```

For the [Whisper comparison](../../docs/design/MODEL_SCREENING.md), set the
baseline to `{"asr":"wsmall","mt":"hy18q4","policy":"adaptive"}`. Give each
of `wsmallq8`, `wmediumq5` and `turboq5` its own candidate, changing only
`asr`. The 20 clips have 43 checks that require the source and translation
to match on the same row. They cannot establish overall translation quality.

For a quick check of Korean lead-ins, start with case 18 (`InsntOcybLU`).
This plays 13.5 seconds once per recognizer. Run each build with the same
manifest and compare sustained translation delays, interruptions and
aligned checks.

```sh
python3 -B -m tools.model_lab.quick "$M" --stage meeting --candidate wsmallq8 --case 18 --row-times --binary "$APP"
```

`--row-times` adds `first_sustained_translation_ms` to progress on stderr
in retained caption order, with `null` for a missing time. This keeps the
second caption visible in the results even when the first one is fast.
The summary on stdout stays unchanged. Confirm the same source text and
time boundaries in a replay before comparing rows by position.

Add `--case 11 --case 13 --case 17` to check Azure, a sentence
boundary and a long technical explanation. With both Small variants, these
four cases take 113 seconds of paced audio per build, plus model loading
and finalization. To compare all three candidates in both orders, use
`check` and `run` with `--stage meeting --cycles 1` for 240 replays.

If case 11 still has only two checks, regenerate the cases and use the
updated manifest for both builds. Its third check looks for Azure on both
sides of a single caption. Review the sentence separately for meaning.

### Mixed-language recordings

Label every turn with `language`. English and Korean turns require exact
passthrough when their language equals the output language and translation
otherwise. For a switch within one turn, set `language` to `mixed` and explicitly
set `expected` to `translate` or `passthrough`. Labels stay in the scorer and
private review tasks. They never become hints for the models. An exact copy of
the recognized source can still omit part of the reference. A mixed passthrough
turn is unassessed if its completed rows lose either script present in the
reference. Use turn-specific checks for individual names or acronyms.

```json
{
  "id": "mixed01-ko", "group": "mixed01", "condition": "quiet",
  "split": "development", "target": "ko", "recognition": "auto",
  "audio": "mixed01.wav", "pcm_sha256": "<64 lowercase hex characters>",
  "turns": [
    {"start_ms": 100, "end_ms": 1500, "language": "en", "text": "Send 15 files."},
    {"start_ms": 1700, "end_ms": 2900, "language": "ko", "text": "확인했습니다."},
    {"start_ms": 3100, "end_ms": 4700, "language": "mixed", "text": "API를 deploy now.", "expected": "translate"}
  ],
  "checks": [
    {"turn": 0, "source": "send", "target": "보내"},
    {"turn": 0, "kind": "number", "source": "15", "target": "15"},
    {"turn": 2, "source": "deploy", "target": "배포"}
  ]
}
```

Give every translated caption a turn-specific term or negation check. The
source phrase must appear in both the reference and the recognized text.
The target pattern must match a new Latin or Hangul phrase for the selected
language on that same row. Include alternatives for valid paraphrases.
Shared names and numbers can be checked separately and do not establish a
translation. Missing language evidence (`unassessed_target_rows`) and failed
phrase checks (`target_check_failures`) both block the screen. Neither
counter measures semantic accuracy. Passthrough compares the unmodified
recognized and displayed strings.

The [development checks](../../tests/fixtures/meeting-anchors.json) cover
two specific turns. For the 350 million won budget, use `budget` patterns
for both languages with `kind: "number"`. For “배포하기 전에 run the tests”,
use the `before_deploy.mixed` source and the `en` or `ko` target with
`kind: "term"`. Bind each pair to its turn. The amount needs its currency,
and the instruction needs its time clause. These patterns are separate
from the fixed translation reference.

Each caption must overlap exactly one labeled turn. Unmatched or merged
captions block the screen. Several captions can cover one turn, with each
checked separately. Mixed recordings report English WER, Korean CER and
`code_switch_cer` separately using the rows assigned to each turn.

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

## Research candidates

[`pool.json`](pool.json) records the source revisions, build-specific SHA-256
pins and permitted routes for lab-only checkpoints. For `wsmallq8`,
`wmediumq5` and `turboq5` it records only the staging path and a reference
to the [desktop catalog](../../support/catalog.json). The lab reads the
revision, size and SHA-256 from that catalog. Existing manifest entries
with an explicit pin still work when it matches exactly. The helper only
reads staged local files. It cannot download, install or activate models.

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
- The four [Hy-MT3 1.8B i1 conversions](https://huggingface.co/mradermacher/Hy-MT3-1.8B-i1-GGUF)
  use the same prompts as Hy. Their end token is set to 3 (`$`) in the
  converted metadata. The pinned Tencent 1.8B model with the same vocabulary
  uses 120020. The lab-only `hyi1` adapter supplies that end token at launch
  after verifying the selected file. The original GGUF stays intact.
  Stage one file at a time and use the exported pins, for example
  `python3 -B -m tools.model_lab.pool --root "$D" hy18i1q3 --export i1.json`.
  For a direct CLI run, pass both `--translator hyi1` and `--hy-model` with an
  absolute path. The native run records the verified file digest. The scorer
  checks it against the selected quantization in each text or meeting trial.
  Compare `hy18i1iq2`, `hy18i1q3`, `hy18i1q4` and `hy18i1q6` against the
  official `hy18q4` and `hy18q8` controls. Even the two Q4_K_M files have
  different sizes and checksums. Keep results separate for each file and
  runtime. Run the [paired translation checks](#paired-translation-regression-checks)
  before spending time on meeting playback.
- Tri Q8 is pinned to a local GGUF conversion and requires the Tri translator.
  Gaon uses the publisher's single Korean user instruction for both directions.
  Verify the F16 source, then use `llama-quantize` from the pinned llama.cpp
  checkout to reproduce the optional local Q4_K_M file. Check the resulting
  bytes before comparison. Review the GGUF repository's terms separately
  from the original model. Neither file is included in the app.
- The three int8 CTranslate2 bundles are offline MT controls only. Verification
  checks both the model and tokenizer. Follow the OPUS vocabulary caveat below.
  The pinned server rejected both Hy-MT2 1.25-bit and 2-bit files with a
  `gguf_init` offset mismatch. Both remain disabled.

```sh
D=.local/model-lab
python3 -B -m tools.model_lab.pool --root "$D" gaonf16
llama-quantize "$D/assets/gaon-1.7b-v2-translate-f16.gguf" "$D/assets/gaon-q4.gguf" Q4_K_M 2
python3 -B -m tools.model_lab.pool --root "$D" gaonf16 gaonq4 --export gaon.json
```

### Screen short development clips

For a metadata-only check of upstream revisions see
[discovery](../../docs/design/MODEL_DISCOVERY.md). Keep the downloaded weights
in a separate staging directory. `clips` and `onnx_asr` accept the same UTF-8
JSONL file. Each row needs `audio`, `pcm_sha256`, `source` (`en`, `ko` or `mixed`) and
`reference`. Use 0.1 to 30 seconds of unique, mono 16 kHz PCM16 per row.
WAV and raw `.pcm` files are supported. The checksum covers the PCM payload.
Only development data is accepted. For the three experimental Whisper
variants, use either `--component` for an installed directory or `--root`
for a staged copy under `assets/<id>`. Both use the same catalog hash.

```sh
D=.local/model-lab
C="$D/clips.jsonl"
python3 -B -m tools.model_lab.clips wsmall "$C" --component "$D/wsmall" --binary "$APP"
python3 -B -m tools.model_lab.clips wmediumq5 "$C" --root "$D" --binary "$APP" --batch-size 8
python3 -B -m tools.model_lab.onnx_asr qwen06int8 "$C" --root "$D" --threads 2
```

For `mixed` clips, include Hangul and Latin letters in the reference.
Use `--target ko` or `--target en` for one run, or `--target both` for
four runs with the same clips and batch size in Korean, English, English,
Korean order. Each run measures the recognized source before translation.
The comparison counts identical final transcripts, repeatable differences
between targets, changes within either target and incomplete outputs.
Each recording counts once. A changed repeat takes precedence over a
target difference. Per-clip text and transcript hashes stay out of the report.

The standalone CPU recognizer has no translation target. Compare the
mixed character error rate, `both_scripts` and, optionally, `phrase_matches`
out of `phrases`. For example, add `"english_phrase":"test plan"` to a row
whose reference includes “test plan을 확인해 주세요”. The phrase check
rejects “test planet” and “test 새 plan”. Matching the English words
alone can still hide a missing Korean clause. Keep changes of speaker
and switches within one speaker's sentence in separate input files.

The native probe uses CueThread's preview path and starts one process per
batch. Group clips by language and use the same batch size for speed
comparisons. The standalone CPU screen decodes each complete clip once.
SenseVoice and Qwen ONNX require sherpa-onnx 2.0.4 and NumPy. The two paths
use the same corpus fingerprint, word errors for English and character
errors for Korean. Compare error counts only for matching fingerprints.
RTF is compute time divided by audio duration. Neither mode measures when a
translation reaches the screen. Missing transcripts and Unicode replacement characters in a transcript or
its second pass produce exit code 1. Both counts remain in the report even
when normalization hides the error. A bad input or failed adapter produces 2. Neither can qualify a model.

### Check the packaged model picker

Start from an empty, temporary store. Capture `--model-report` from the
packaged app as `fresh.json`. Install the three experimental recognizers
with Hy-MT3 1.8B Q4 in that store, leaving Q8 absent and the default
unset. Capture `installed.json` with the same app. Run the checks from
the repository root.

```sh
xcrun swift -suppress-warnings tests/ui/test_setup.swift --wk --reports="$REPORT_DIR" --executable="$APP"
```

The executable check verifies that each tested UI file is present in the binary.
For a package check with no model files, add `--fresh-only` to use only
`fresh.json`. This checks the real macOS reports in WebKit, including every Whisper
preview, compatible translation choices, display size and absence of
model actions while browsing. For the offline switch test, use an isolated
fixture directory containing the five pinned component directories
`wsmallq8`, `wmediumq5`, `turboq5`, `hy18q4` and `hy18q8`. Both the
executable and test must be built from the same checkout.

```sh
CUETHREAD_TEST_EXECUTABLE="$APP" CUETHREAD_TEST_TRIAL_FIXTURES="$FIXTURES" \
  cargo test --locked -p cue-thread --bin cue-thread -- \
  offline_whisper_trials_require_an_explicit_switch_and_recheck_after_reinstall \
  --ignored --test-threads=1
```

The test copies the fixture files to a temporary store, verifies them,
runs all six combinations, checks confirmation and tests reinstallation.
Run without other inference jobs when comparing speed.

### Verify a model picker score

Use the same local executable and hardware label for every row in a comparison.
The hardware label describes the test computer. It does not set an execution
backend. This command reads local files only and prints a text-free JSON report.

```sh
python3 -m tools.model_lab.reference wsmall "$ASR_DIR" --binary "$APP" --repeat \
  --environment "Apple M4 Pro" --clips "$ORDERED_CLIPS"
python3 -m tools.model_lab.reference hy18q4 "$GGUF" --binary "$APP" --repeat \
  --environment "Apple M4 Pro"
```

The speech manifest uses the short-clip format above. Supply the original 120
English recordings followed by the 60 Korean recordings in reference order.
For fixed English input, add `--fixed-english --repeat` to the speech
command. Supply the full manifest or just its 120 English rows, in order.
The probe sets recognition to English and output to Korean. It reports a
single word error rate for `speech-en-fixed-v1`. Compare only runs with the
same reference, host description, sample counts and runtime fingerprint.
The fixed-English reference allows at least 90 seconds per clip before
terminating a CPU batch. This does not affect measured times or the app's
real-time checks.
To build the manifest locally, install FFmpeg and PyArrow and place the
seven archives and tables listed in [reference_data.json](reference_data.json)
in one directory using the listed filenames. Use copies you have permission
to process. CueThread distributes no audio or transcripts from these corpora.

```sh
python3 -m tools.model_lab.reference_data "$DATASET_DIR" .local/speech-en-ko-v1
ORDERED_CLIPS="$PWD/.local/speech-en-ko-v1/clips.jsonl"
```

This command does not download data. It verifies each source hash, selects
FLEURS by audio filename and LibriSpeech and Earnings22 by zero-based row
in the pinned Parquet shard, and decodes mono 16 kHz PCM. It publishes
the new directory only after the ordered corpus digest matches.

The manifest and audio stay local. The scorer verifies the ordered audio hashes
and normalized references against `speech-en-ko-v1`. It processes ten clips
per recognizer process. The 74 Korean-output checks use English inputs.
The 56 English-output checks include 55 Korean inputs and one English
sentence that must stay unchanged. The context-free cases in
`tests/fixtures/meeting.json` and `tests/fixtures/meeting-en.json` pin the
source text and required and forbidden
expressions as `meeting-en-ko-v1`.

Exit 0 includes a `benchmark` for manual comparison. Exit 1 retains diagnostics
but omits the benchmark for an incomplete or inconsistent run. Exit 2 indicates invalid inputs
or an execution failure. Measurement never updates the app or approves a model.
Use `--repeat` for picker comparisons. It starts fresh workers and compares
the runtime, benchmark and each language's `output_sha256`. This digest covers
ordered transcripts or ordered translations and their status. A mismatch
withholds the benchmark even when the aggregate score is unchanged. Only use
rows with `repeat.status` set to `verified`. Omit the flag for a single diagnostic run.
When replacing samples or criteria, assign a new reference and remeasure all
rows that will share a legend. The app checks the artifact digest separately
for each model, including its tokenizer.

### Cohere v2 on Apple Silicon

Use the three SDK files pinned in [cohere_sdk.json](cohere_sdk.json). A
version string alone is insufficient for the automatic-language path.
Run this screen in a fresh Python process. The standard wheel and the
Cohere SDK load incompatible ONNX Runtime libraries.
`--cohere-sdk` compiles a temporary C bridge for the standalone screen.
For native replay, copy the separate `model-lab` executable and its resources
to a new flat directory under `.local`. Keep the signed app untouched.

```sh
D="$PWD/.local/model-lab"
SDK="$D/cohere-sdk"
python3 -B -m tools.model_lab.onnx_asr cohere2nano "$D/clips.jsonl" --root "$D" --cohere-sdk "$SDK"
B="$(mktemp -d "$D/cohere-run.XXXXXX")"
cp "$APP" "$B/cue-thread"
cp -R "$(dirname "$APP")/../Resources" "$B/resources"
python3 -B -m tools.model_lab.cohere_probe --sdk "$SDK" --runtime "$B/resources/runtime"
python3 -B -m tools.model_lab.pool --root "$D" --lab-cohere --export cohere-pins.json cohere2nano
python3 -B -m tools.model_lab.clips cohere2nano "$D/clips.jsonl" --root "$D" --lab-cohere --binary "$B/cue-thread"
python3 -B -m tools.model_lab run "$D/cohere.json" --stage meeting --binary "$B/cue-thread" \
  --pins "$D/cohere-pins.json" --out "$D/cohere-run1" --progress
```

The manifest names `cohere2nano` as a candidate, with automatic language
recognition on development audio. The runner checks the local SDK and
records the compiled bridge hash. It refuses to stage this runtime inside
an app bundle. These results cannot be used for a release entry.

### Speaker comparisons

Use the three pinned public manifests listed in [speaker.py](speaker.py)
and their WAV and reference files. Put `checksum.txt` and the ONNX candidates
listed in [watch.json](watch.json) in the assets directory. Supply the
installed control as a separate file. The CPU extractor uses sherpa-onnx
2.0.4 and one thread.

```sh
python3 -B -m tools.model_lab.speaker "$CONTROL" "$ASSETS" "$AMI" "$ES" "$CLEAN" \
  --resnet --readers "$D/readers.jsonl"
```

The optional reader file needs `split` set to `development`, anonymous
`group` and `speaker` values, `audio` and `pcm_sha256` on each line. Use
distinct utterances of at least four seconds. The test takes centered
1.5 s and 4 s windows from the same utterances. It measures false matches
and missed matches within each group at a fixed cosine threshold. The
meeting test uses isolated turns. Neither metric accounts for overlap,
speech detection, caption segmentation or speaker diarization error rate.

## Read results

`report.md` compares the two arms. `report.json` retains counts, hashes,
sample sizes, missing observations and candidate-minus-baseline differences
between each pair's medians and P95s. Scorecards separate stage, profile, direction,
recognition mode and condition. Rates are fractions. The CLI exits 0 after
collecting results, 1 for failed child trials and 2 for invalid inputs. Inspect
`experiment_readiness` and each card's `eligibility.blockers` even after a
successful run. If no common automatic
checks were scored on successful pairs, the report says “No checks” and
`check_losses` and `check_gains` are null. Failed trials and same-language
passthrough controls cannot qualify a translator.

- A verified meeting replay uses the prepared mono WAV at normal speed.
  The runner checks the file and sample counts, input tracks, model paths,
  language settings, translation policy and speaker configuration against
  the plan. `verified_replays` must cover every pair. A nonstandard runtime
  experiment or an unpinned speaker model sets `uncontrolled_experiments`.
  Such runs remain diagnostic. The comparison planner and qualification
  checks also verify the paired counts, rates and latency coverage.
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
- `paired.quality` counts comparisons, improvements, regressions and missing
  comparisons per metric. Each AB and BA pair compares the candidate with
  its own baseline on the same reference. Compare edit counts for WER, CER
  and code-switch CER, and summed missed, confused and false-alarm durations
  for DER. Both arms need equal reference units or reference speaker duration.
  A metric without a reference on either side does not apply to that pair.
  A missing comparison or any increase in errors blocks review, even when
  improvements elsewhere keep the pooled rates unchanged.
- `source_other_script_displays` and `target_other_script_displays` count
  changes visible at a UI tick where the text has letters but none are
  Hangul or Latin. A later correction or withdrawal leaves the count intact.
  Repeated ticks with unchanged text count once. This check cannot tell
  English from another language written in Latin letters.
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
  Each experiment needs at least three independent recordings per translation direction
  for sustained throughput. Each recording needs at least 30 minutes of audio
  with complete paired turn coverage in every repeat. Both five-minute
  windows need queue observations, a reference onset with the expected script
  and a completed caption onset with all three timing measurements in both
  arms (`timed_endpoint_trials`). Use
  `--stage meeting` for these long recordings. Repeated ABBA cycles, cuts and
  condition variants from the same `group` count once within each recognition mode. Reports expose the
  count as `sustained_recordings` and omit the recording names. The native
  player rounds the last 16 kHz packet up to the next millisecond. The scorer
  accepts exactly 0–15 padding samples as needed and checks both the original
  length and the padded sample counts consumed and produced.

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
The loop above uses the official Hy translator. For a community i1 file,
use an app built with `--features model-lab`. For example, to compare a
Q4 conversion with an official Hy baseline on the same input, run this
inside the direction loop after generating the baseline.

```sh
"$LAB_BINARY" --eval-translate "$D/$direction.jsonl" --target "${direction#*-}" \
  --translator hyi1 --hy-model "$I1_Q4_GGUF" --out "$D/i1-$direction.jsonl"
python3 -m tools.model_lab.challenges score "$direction" "$D/i1-$direction.jsonl" \
  --i1 hy18i1q4 --baseline "$D/before-$direction.jsonl" || exit $?
```

If the baseline also uses i1, specify `--baseline-i1` and its exact ID.
The scorer checks the adapter and pinned file hash on every i1 row.

The comparison checks timestamps and exact source text or its SHA-256 digest.
For archived runs that omit both, only a paired comparison with matching
native fingerprints is supported. This establishes agreement between the
two runs but cannot independently verify the original prompt.
It exits with status 1 for a lost check, a new error or review, or an increase
in replacement characters. Invalid or unpaired inputs return 2. Review the
reported case IDs even when the overall match count rises. `improved` and
`lost_matches` count whole sentences that gained or lost a passing result.
`regressed` also counts lost checks or new errors on sentences that already
failed. These are synthetic
checks for specific facts and wording. They do not qualify a model for release.

## Optional human review

Run with `--blind` to export **private transcript text** for MT and meeting
turns. Keep `private-key.json` separate from the reviewer. Give authorized
reviewers only `blind.json`. It contains shuffled, distinct output pairs from
every successful AB and BA comparison with randomized left/right assignment.
Reviewers set `winner` to `left`, `right` or
`tie` and both `left_critical` and `right_critical` to booleans indicating
critical errors. Edit only those three fields. The private key binds each
reference, turn direction, expected action and both options to their original
sides. Reordering tasks is fine. Older schema 2 first-pair samples remain
readable for diagnostics. Qualification needs a fresh run with all distinct
outputs and paired quality evidence. Schema 1 reviews need a fresh export
because they pooled recognition modes. Score the completed local copy with

```sh
python3 -m tools.model_lab review .local/model-lab/run1 \
  --ratings .local/model-lab/ratings.json --out .local/model-lab/review1
```

### Experiment readiness

`experiment_readiness` covers a single audio input on the holdout split.
Each experiment needs the same profile pair across all six automatic
recognition directions. The report shows conditions, speaker model availability and
the number of recordings with speaker labels and multiple labeled speakers.
Only the tested conditions are covered.

- `en-ko` and `ko-en` each need three qualifying 30-minute recordings and
  at least 300 distinct blind-reviewed references, including 100 premarked
  `critical` turns.
- `en-en` and `ko-ko` require reviewed exact passthrough controls.
- `mixed-en` and `mixed-ko` each require a recording with separate English
  and Korean turns plus an explicitly labeled switch within a turn. The
  switch can be in a separate recording. The reference needs Latin and
  Hangul text to count as a switch. Reviewers check the actual languages.

Windows and Linux also require fixed English input with Korean output under
the same conditions as automatic `en-ko`. The fixed mode needs its own three
long recordings, 300 reviewed references and 100 critical turns. The same
recordings may be replayed in both modes. Review each mode independently.
An older portable report with only automatic recognition is insufficient.

The controls and mixed recordings have separate reviews. They cannot fill
translation quotas. Other fixed modes and isolated ASR or MT runs remain
diagnostic. Every required meeting condition needs complete turn labels,
aligned evidence, successful trials and reviews.

The internal screen requires P95 first source
≤1,500 ms, first target <3,600 ms, stable translation <1,600 ms and ASR ratio
<0.8. For all three timings, the candidate's pooled P95 cannot exceed the
baseline's. The P95 of within-pair P95 changes must also be ≤0 ms. Missing
timings in either arm block review. Each distribution of paired timing
changes must have one finite observation per pair and ordered percentiles.
Check drops, missing translations,
regressions, growing queues and new critical errors. Repetitions and identical
normalized reference text count once per experiment, stage, recognition mode
and recording direction.
If another condition produces different captions for the same reference,
reviewers see each distinct pair. `comparisons` counts these pairs for
wins, losses, ties and new critical errors. `reviewed` and `critical`
count unique references with Latin letters for English, Hangul for Korean
and both for a switch. A reference without the expected script still
receives review and can expose errors. Script alone cannot establish language.
More losses than wins in blind review block a candidate independently of
critical errors. Every reference turn must overlap a completed nonempty
caption. The report flags reduced turn coverage against the baseline even
when word error is unchanged. Missing references, absent automatic checks or
unassessed semantic quality each prevent qualification.
Verify reviewer independence, reference quality and test coverage manually.
Passing a scorecard only makes it available for manual review.

## Prepare a reviewed Whisper entry

Run the original holdout with `--blind`. After review, keep the raw run,
the completed ratings and the exact reviewed report together in private
storage. The offline command replays the review and compares it with that
report. Only baseline-policy Whisper experiments with one recognizer change,
all required recognition modes, a matching compiled target and pinned files
can qualify.

```sh
python3 -B -m tools.model_lab.approval "$D/holdout" --ratings "$D/ratings.json" \
  --reviewed "$D/reviewed/report.json" --experiment medium
```

The output contains one **unsigned** entry and the reviewed report digest.
It grants no download or installation rights. A release reviewer must
confirm the evaluation conditions, source files and license. The default
build has no catalog public key. See the [catalog contract](../../docs/design/MODEL_REGISTRY.md).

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
