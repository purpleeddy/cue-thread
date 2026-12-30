//! Paced, headless replay through the production App and its three workers.
//! This adapter is installed only by --eval-meeting; normal capture is native.
mod latency;

use crate::storage::{private_dir, private_file_options};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs::File,
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

use crate::{
    App, AudioEvent, Event, Phase, TICK,
    captions::{CaptionStatus, Captions, EvaluationCaption},
    live::{self, AsrEvent, InputSource},
    models::Models,
    sentences::{Piece, SentenceAssembler},
    speakers,
    translation::{ContextTurn, TranslationDiagnostics, korean, translate_checked},
};

const RATE: usize = 16_000;
const FRAME_SAMPLES: usize = 1_280;
const RING_SAMPLES: usize = RATE * 60;
const SCHEMA: u32 = 1;

pub(super) fn translation_input(source: &str, diagnostics: &TranslationDiagnostics) -> Value {
    let initial = &diagnostics.initial_context;
    let reference = if diagnostics.withheld_context.is_empty() {
        initial
    } else {
        &diagnostics.withheld_context
    };
    let english: Vec<_> = initial.iter().map(|turn| turn.english.as_str()).collect();
    let initial_fingerprint = fingerprint(&english);
    let selected = if diagnostics.unresolved_echo
        || (diagnostics.script_detected && !diagnostics.no_context_correction_used)
    {
        None
    } else if diagnostics.no_context_correction_used {
        Some((fingerprint(&Vec::<&str>::new()), 0))
    } else {
        Some((initial_fingerprint.clone(), initial.len()))
    };
    json!({
        "source_fingerprint":fingerprint(source),
        "initial_context_fingerprint":initial_fingerprint,
        "initial_context_turns":initial.len(),
        "selected_context_fingerprint":selected.as_ref().map(|(fingerprint, _)| fingerprint),
        "selected_context_turns":selected.as_ref().map(|(_, turns)| turns),
        "context_withheld": !diagnostics.withheld_context.is_empty(),
        "echo_reference_fingerprint":fingerprint(&reference.iter()
            .map(|turn| (&turn.english, &turn.korean)).collect::<Vec<_>>()),
        "diagnostics":diagnostics,
    })
}

// Sequential probes have no live caption buffer. Apply the same per-turn
// expiration as live capture, even across a chain of short gaps.
#[derive(Default)]
pub(super) struct TranslationHistory(Vec<(i64, ContextTurn)>);

impl TranslationHistory {
    pub(super) fn recent(&self, start: i64) -> Vec<ContextTurn> {
        self.0
            .iter()
            .filter(|(end, _)| {
                start.abs_diff(*end) <= crate::translation::MAX_CONTEXT_GAP_MS as u64
            })
            .map(|(_, turn)| turn.clone())
            .collect()
    }

    pub(super) fn push(
        &mut self,
        end: i64,
        english: &str,
        translation: Option<String>,
        review: Option<&str>,
    ) {
        // Live captions keep the original for reference even when a
        // translation fails validation. Don't use suspect Korean as an
        // echo reference for the next translation.
        let turn = ContextTurn {
            english: english.to_owned(),
            korean: translation.filter(|_| review.is_none()).unwrap_or_default(),
        };
        self.0.push((end, turn));
        if self.0.len() > crate::translation::CONTEXT_CANDIDATES {
            self.0.remove(0);
        }
    }
}

pub(crate) fn target_arg(args: &mut Vec<String>) -> Result<bool, String> {
    let Some(index) = args.iter().position(|a| a == "--target") else {
        return Ok(false);
    };
    let value = match args.get(index + 1).map(String::as_str) {
        Some("en") => true,
        Some("ko") => false,
        _ => return Err("Expected --target en or ko".into()),
    };
    args.drain(index..index + 2);
    Ok(value)
}

fn evaluation_option<T: serde::de::DeserializeOwned + Default>(
    args: &mut Vec<String>,
    flag: &str,
) -> Result<T, String> {
    let Some(index) = args.iter().position(|a| a == flag) else {
        return Ok(T::default());
    };
    if args[index + 1..].iter().any(|arg| arg == flag) {
        return Err(format!("Duplicate option {flag}"));
    }
    let value = args
        .get(index + 1)
        .ok_or_else(|| format!("Missing value for {flag}"))?;
    let value =
        T::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(value))
            .map_err(|error| format!("Invalid {flag}: {error}"))?;
    args.drain(index..index + 2);
    Ok(value)
}

// Bind a private MT result to its exact prompt without copying the prompt into
// Korean-target output. Keep the older fingerprint for paired comparisons.
fn reference_input(source: &str, diagnostics: &TranslationDiagnostics) -> Value {
    use sha2::{Digest, Sha256};
    let mut input = translation_input(source, diagnostics);
    input["source_sha256"] = format!("{:x}", Sha256::digest(source.as_bytes())).into();
    input
}

pub fn translate_reference(mut args: Vec<String>) -> Result<(), String> {
    let translator = evaluation_option(&mut args, "--translator")?;
    let english_target = target_arg(&mut args)?;
    let (input, out, hy_path) = match args.as_slice() {
        [input, option, out] if option == "--out" => (input, out, None),
        [input, option, out, model, path] if option == "--out" && model == "--hy-model" =>
            (input, out, Some(PathBuf::from(path))),
        [input, model, path, option, out] if option == "--out" && model == "--hy-model" =>
            (input, out, Some(PathBuf::from(path))),
        _ => return Err("Usage: CueThread --eval-translate <input.jsonl> --out <new.jsonl> [--target en|ko] [--hy-model <absolute GGUF path>] [--translator <name>]".into()),
    };
    let mut models =
        Models::new().with_translation_evaluation_model(hy_path.as_deref(), translator)?;
    #[cfg(any(test, feature = "model-lab"))]
    models.check_translation_runtime()?;
    let file = File::open(input).map_err(|error| error.to_string())?;
    if file.metadata().map_err(|error| error.to_string())?.len() > 16_000_000 {
        return Err("The input JSONL file must be 16 MB or smaller.".into());
    }
    let mut writer = BufWriter::new(private_file(Path::new(out))?);
    let mut history = TranslationHistory::default();
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line = line.map_err(|error| error.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let row: Value = serde_json::from_str(&line)
            .map_err(|_| format!("Invalid JSON on input line {}.", index + 1))?;
        let english = row["text"]
            .as_str()
            .ok_or("Expected a string in the text field.")?;
        let start = row["start_ms"]
            .as_u64()
            .ok_or("Expected a nonnegative integer in the start_ms field.")?;
        let end = row["end_ms"]
            .as_u64()
            .filter(|end| *end > start)
            .ok_or("Expected an integer end_ms greater than start_ms.")?;
        let context = history.recent(start as i64);
        let started = Instant::now();
        let (result, diagnostics) = crate::translation::translate_for_target(
            &mut models,
            english,
            &context,
            true,
            english_target,
        );
        let review = result
            .as_ref()
            .ok()
            .and_then(|text| diagnostics.review(english, text));
        let mut item = json!({"start_ms":start, "end_ms":end, "korean":result.as_ref().ok(),
            "review":review,
            "error":result.as_ref().err(), "translation_ms":started.elapsed().as_millis(),
            "input":reference_input(english, &diagnostics)});
        #[cfg(any(test, feature = "model-lab"))]
        models.record_translation_verification(&mut item);
        if english_target {
            item["target"] = "en".into();
            item["source_text"] = english.into();
            item["target_text"] = item.as_object_mut().unwrap().remove("korean").unwrap();
        }
        serde_json::to_writer(&mut writer, &item).map_err(|error| error.to_string())?;
        writeln!(writer).map_err(|error| error.to_string())?;
        history.push(end as i64, english, result.ok(), review);
    }
    writer.flush().map_err(|error| error.to_string())
}

struct Options {
    media: PathBuf,
    microphone: Option<PathBuf>,
    loop_microphone: bool,
    qwen_model: Option<PathBuf>,
    hy_model: Option<PathBuf>,
    out: PathBuf,
    start_ms: u64,
    duration_ms: Option<u64>,
    drain: Duration,
    stop_at_eof: bool,
    record: bool,
}

impl Options {
    fn parse(args: Vec<String>) -> Result<Self, String> {
        let usage = concat!(
            "Usage: CueThread --eval-meeting <mp4> --out <new directory> [--target en|ko] [--recognition auto|en|ko] ",
            "[--mic-track <file>] [--loop-mic] [--qwen-model <absolute directory path>] ",
            "[--hy-model <absolute GGUF path>] [--translator <name>] [--start-ms N] [--duration-ms N] ",
            "[--policy baseline|adaptive|responsive|conservative] [--drain-seconds N] [--stop-at-eof] [--record]"
        );
        let mut args = args.into_iter();
        let media = args.next().ok_or(usage)?.into();
        let mut out = None;
        let mut start_ms = 0;
        let mut duration_ms = None;
        let mut drain = Duration::from_secs(180);
        let mut stop_at_eof = false;
        let mut record = false;
        let mut microphone = None;
        let mut loop_microphone = false;
        let mut qwen_model = None;
        let mut hy_model = None;
        let mut seen = HashSet::new();
        while let Some(flag) = args.next() {
            if !seen.insert(flag.clone()) {
                return Err(format!("Duplicate option {flag}"));
            }
            if flag == "--record" {
                if !cfg!(target_os = "macos") {
                    return Err("Recording replay requires macOS.".into());
                }
                record = true;
                continue;
            }
            if flag == "--stop-at-eof" {
                stop_at_eof = true;
                continue;
            }
            if flag == "--loop-mic" {
                loop_microphone = true;
                continue;
            }
            let value = args.next().ok_or(usage)?;
            match flag.as_str() {
                "--out" => out = Some(PathBuf::from(value)),
                "--mic-track" => microphone = Some(PathBuf::from(value)),
                "--qwen-model" => qwen_model = Some(PathBuf::from(value)),
                "--hy-model" => hy_model = Some(PathBuf::from(value)),
                "--start-ms" => start_ms = value.parse().map_err(|_| usage)?,
                "--duration-ms" => {
                    let value = value.parse::<u64>().map_err(|_| usage)?;
                    if value == 0 {
                        return Err(usage.into());
                    }
                    duration_ms = Some(value);
                }
                "--drain-seconds" => {
                    let seconds = value.parse::<u64>().map_err(|_| usage)?;
                    if !(1..=3_600).contains(&seconds) {
                        return Err(usage.into());
                    }
                    drain = Duration::from_secs(seconds);
                }
                _ => return Err(usage.into()),
            }
        }
        if loop_microphone && (microphone.is_none() || duration_ms.is_none()) {
            return Err("--loop-mic requires both --mic-track and --duration-ms.".into());
        }
        Ok(Self {
            media,
            microphone,
            loop_microphone,
            qwen_model,
            hy_model,
            out: out.ok_or(usage)?,
            start_ms,
            duration_ms,
            drain,
            stop_at_eof,
            record,
        })
    }
}

#[derive(Default)]
struct Ring {
    samples: Vec<i16>,
    total: u64,
    consumed: u64,
    max_lag_samples: u64,
    overwritten_unconsumed_samples: u64,
    unavailable_reads: u64,
    unavailable_samples: u64,
    max_pacing_late_us: u64,
    // Replay-only timestamps. Record each block once when ASR first reaches
    // its end. Speaker reads and repeated requests do not count.
    pending_blocks: VecDeque<(u64, Instant)>,
    asr_read_ms: Vec<u64>,
    session: u64,
    epoch: u64,
}

impl Ring {
    fn append(&mut self, pcm: &[i16], late: Duration) {
        if self.samples.is_empty() {
            self.samples.resize(RING_SAMPLES, 0);
        }
        let previous_floor = self.total.saturating_sub(RING_SAMPLES as u64);
        for sample in pcm {
            self.samples[self.total as usize % RING_SAMPLES] = *sample;
            self.total += 1;
        }
        let floor = self.total.saturating_sub(RING_SAMPLES as u64);
        self.overwritten_unconsumed_samples +=
            floor.saturating_sub(previous_floor.max(self.consumed));
        self.max_lag_samples = self
            .max_lag_samples
            .max(self.total.saturating_sub(self.consumed));
        self.max_pacing_late_us = self.max_pacing_late_us.max(late.as_micros() as u64);
        while self
            .pending_blocks
            .front()
            .is_some_and(|&(end, _)| end <= floor)
        {
            self.pending_blocks.pop_front();
        }
        if !pcm.is_empty() {
            self.pending_blocks.push_back((self.total, Instant::now()));
        }
    }

    fn read(&mut self, start_ms: i64, end_ms: i64, consume: bool) -> Vec<i16> {
        let first = start_ms.max(0) as u64 * 16;
        let last = end_ms.max(0) as u64 * 16;
        let count = last.saturating_sub(first);
        if start_ms < 0
            || end_ms <= start_ms
            || count > RING_SAMPLES as u64
            || first < self.total.saturating_sub(RING_SAMPLES as u64)
            || last > self.total
        {
            self.unavailable_reads += 1;
            self.unavailable_samples += count;
            return Vec::new();
        }
        if consume {
            self.consumed = self.consumed.max(last);
            let now = Instant::now();
            while let Some(&(end, arrived)) = self.pending_blocks.front()
                && end <= last
            {
                self.pending_blocks.pop_front();
                if end > first {
                    self.asr_read_ms
                        .push(now.duration_since(arrived).as_millis() as u64);
                }
            }
        }
        (first..last)
            .map(|index| self.samples[index as usize % RING_SAMPLES])
            .collect()
    }

    fn stats(&self) -> Value {
        json!({
            "produced_samples": self.total, "consumed_samples": self.consumed,
            "retained_start_ms": self.total.saturating_sub(RING_SAMPLES as u64) / 16,
            "retained_end_ms": self.total / 16,
            "lag_ms": self.total.saturating_sub(self.consumed) / 16,
            "max_lag_ms": self.max_lag_samples / 16,
            "overwritten_unconsumed_samples": self.overwritten_unconsumed_samples,
            "unavailable_reads": self.unavailable_reads,
            "unavailable_requested_samples": self.unavailable_samples,
            "max_pacing_late_ms": self.max_pacing_late_us as f64 / 1_000.0,
        })
    }
}

struct Capture {
    rings: [Arc<Mutex<Ring>>; 2],
    events: Sender<Event>,
}

impl crate::capture::Capture for Capture {
    fn start_audio(&self, session: u64, source: InputSource, epoch: u64) {
        let mut ring = self.rings[source.index()].lock().unwrap();
        ring.session = session;
        ring.epoch = epoch;
        let _ = self.events.send(Event::Audio {
            session,
            source,
            epoch,
            event: AudioEvent::Ready,
        });
    }
    fn read_audio(
        &self,
        session: u64,
        source: InputSource,
        epoch: u64,
        start: i64,
        end: i64,
    ) -> Vec<i16> {
        self.samples(source, (session, epoch), start, end, false)
    }
    fn read_asr(
        &self,
        session: u64,
        source: InputSource,
        epoch: u64,
        start: i64,
        end: i64,
    ) -> Vec<i16> {
        self.samples(source, (session, epoch), start, end, true)
    }
}
impl Capture {
    fn samples(
        &self,
        source: InputSource,
        (session, epoch): (u64, u64),
        start: i64,
        end: i64,
        consume: bool,
    ) -> Vec<i16> {
        let mut ring = self.rings[source.index()].lock().unwrap();
        if session == ring.session && epoch == ring.epoch {
            ring.read(start, end, consume)
        } else {
            Vec::new()
        }
    }
}

struct Journal {
    english_target: bool,
    file: BufWriter<File>,
    origin: Instant,
    unix_origin_ms: u64,
    source_start_ms: u64,
    latest: BTreeMap<u64, EvaluationCaption<'static>>,
    visible: HashSet<u64>,
    times: HashMap<u64, latency::Timing>,
    quiet_at_end_ms: HashMap<(usize, i64), i64>,
}

impl Journal {
    fn open(options: &Options, origin: Instant) -> Result<Self, String> {
        Ok(Self {
            english_target: false,
            file: BufWriter::new(private_file(&options.out.join("events.jsonl"))?),
            origin,
            unix_origin_ms: unix_ms(),
            source_start_ms: options.start_ms,
            latest: BTreeMap::new(),
            visible: HashSet::new(),
            times: HashMap::new(),
            quiet_at_end_ms: HashMap::new(),
        })
    }

    // Retain the existing format for historical English-to-Korean comparisons.
    // A reverse run records roles explicitly, including the wall-clock fields.
    fn target_fields(&self, value: &mut Value) {
        if !self.english_target {
            return;
        }
        if let Some(fields) = value.as_object_mut() {
            for (old, new) in [("english", "source_text"), ("korean", "target_text")] {
                if let Some(v) = fields.remove(old) {
                    fields.insert(new.into(), v);
                }
            }
            if let Some(timing) = fields.get_mut("timing").and_then(Value::as_object_mut) {
                for (old, new) in [
                    ("first_english_wall_ms", "first_source_wall_ms"),
                    ("first_korean_wall_ms", "first_target_wall_ms"),
                ] {
                    if let Some(v) = timing.remove(old) {
                        timing.insert(new.into(), v);
                    }
                }
            }
        }
    }

    fn write(&mut self, mut value: Value, source_ms: u64) -> Result<(), String> {
        self.target_fields(&mut value);
        let wall = self.origin.elapsed().as_millis() as u64;
        let object = value.as_object_mut().expect("journal events are objects");
        object.insert("schema_version".into(), json!(SCHEMA));
        object.insert("session".into(), json!(1));
        object.insert("wall_ms".into(), json!(wall));
        object.insert("unix_ms".into(), json!(self.unix_origin_ms + wall));
        object.insert(
            "source_media_ms".into(),
            json!(self.source_start_ms + source_ms),
        );
        serde_json::to_writer(&mut self.file, &value).map_err(|error| error.to_string())?;
        self.file
            .write_all(b"\n")
            .map_err(|error| error.to_string())
    }

    fn flush(&mut self) -> Result<(), String> {
        self.file.flush().map_err(|error| error.to_string())
    }

    fn captions(
        &mut self,
        captions: &Captions,
        source_ms: u64,
        final_scan: bool,
    ) -> Result<(), String> {
        let wall = self.origin.elapsed().as_millis() as u64;
        let mut visible = HashSet::new();
        for caption in captions.evaluation_snapshot() {
            let id = caption.id;
            visible.insert(id);
            if self.latest.get(&id) == Some(&caption) {
                continue;
            }
            self.times
                .entry(id)
                .or_insert_with(|| latency::Timing::new(wall))
                .observe(self.latest.get(&id), &caption, wall);
            let start = caption.start_ms.max(0) as u64;
            let end = caption.end_ms.max(0) as u64;
            let mut state = caption.json();
            let object = state.as_object_mut().unwrap();
            object.insert("event".into(), json!("caption"));
            object.insert(
                "source_start_ms".into(),
                json!(self.source_start_ms + start),
            );
            object.insert("source_end_ms".into(), json!(self.source_start_ms + end));
            object.insert(
                "visibility".into(),
                json!(if final_scan { "drain" } else { "ui_tick" }),
            );
            object.insert("timing".into(), json!(self.times[&id]));
            self.write(state, source_ms)?;
            self.latest.insert(id, caption.into_owned());
        }
        let removed = self
            .visible
            .difference(&visible)
            .copied()
            .collect::<Vec<_>>();
        for id in removed {
            // Retain the last state of captions that aged out of the buffer.
            // A rejected draft must not survive in the final transcript.
            let withdrawn = !self.latest[&id].final_input && !captions.was_evicted(id);
            if withdrawn {
                self.latest.remove(&id);
                self.times.remove(&id);
            }
            self.write(
                json!({"event":"caption_removed", "id": id.to_string(), "withdrawn": withdrawn}),
                source_ms,
            )?;
        }
        self.visible = visible;
        Ok(())
    }

    fn final_captions(&self, path: &Path) -> Result<(), String> {
        let mut output = BufWriter::new(private_file(path)?);
        let mut captions = self.latest.values().collect::<Vec<_>>();
        captions.sort_by_cached_key(|caption| (caption.start_ms, caption.id.to_string()));
        for caption in captions {
            let start = caption.start_ms.max(0) as u64;
            let end = caption.end_ms.max(0) as u64;
            let mut entry = caption.json();
            let object = entry.as_object_mut().unwrap();
            object.insert("schema_version".into(), json!(SCHEMA));
            object.insert(
                "source_start_ms".into(),
                json!(self.source_start_ms + start),
            );
            object.insert("source_end_ms".into(), json!(self.source_start_ms + end));
            object.insert("timing".into(), json!(self.times[&caption.id]));
            self.target_fields(&mut entry);
            serde_json::to_writer(&mut output, &entry).map_err(|error| error.to_string())?;
            output.write_all(b"\n").map_err(|error| error.to_string())?;
        }
        output.flush().map_err(|error| error.to_string())
    }
}

fn speaker_labels(timeline: bool) -> bool {
    crate::models::model_root().is_ok_and(|root| {
        crate::setup::labels_enabled(&root)
            && (timeline || crate::speaker_engine::SpeakerEngine::model_path(&root).is_ok())
    })
}

pub(super) fn replay(path: &Path) -> Result<(), String> {
    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if metadata.len() < 2 || metadata.len() % 2 != 0 || metadata.len() > 19_200_000 {
        return Err("Provide a nonempty 16 kHz mono S16LE PCM file of up to 10 minutes.".into());
    }
    let mut models = Models::new();
    if models.capabilities() != (true, true) {
        return Err("Install an ASR model and Hy-MT3 before replaying audio.".into());
    }
    let audio = std::fs::read(path).map_err(|error| error.to_string())?;
    let pcm = audio
        .as_chunks::<2>()
        .0
        .iter()
        .map(|sample| i16::from_le_bytes([sample[0], sample[1]]))
        .collect::<Vec<_>>();
    let source_clock = Instant::now();
    let assembler = std::cell::RefCell::new(SentenceAssembler::default());
    let finals = std::cell::RefCell::new(Vec::<Piece>::new());
    live::replay_pcm(&pcm, &mut models, |event| {
        if let AsrEvent::Withdraw { id, .. } = event {
            if let Some(withdrawal) = assembler.borrow_mut().withdraw(id)
                && let Some(replacement) = withdrawal.replacement
                && replacement.finality.is_final()
            {
                finals.borrow_mut().push(replacement);
            }
        } else if let AsrEvent::Transcript {
            id,
            start_ms,
            end_ms,
            is_final,
            text,
            ..
        } = event
        {
            let mut assembler = assembler.borrow_mut();
            let mut finals = finals.borrow_mut();
            let time = source_clock + Duration::from_millis(end_ms.max(0) as u64);
            if let Some(piece) = assembler.flush_due(time) {
                finals.push(piece);
            }
            let piece = Piece {
                id,
                start_ms,
                end_ms,
                finality: crate::sentences::Finality::from_asr(is_final),
                text,
            };
            finals.extend(
                assembler
                    .push(piece, time)
                    .into_iter()
                    .filter(|piece| piece.finality.is_final()),
            );
        }
        true
    })?;
    let asr_wall_ms = source_clock.elapsed().as_millis();
    let mut finals = finals.into_inner();
    if let Some(last) = assembler.into_inner().flush() {
        finals.push(last);
    }
    if finals.is_empty() {
        return Err("No speech was recognized during replay.".into());
    }
    let mut history = TranslationHistory::default();
    let mut speaker_detector = speaker_labels(false)
        .then(speakers::Detector::open)
        .and_then(Result::ok);
    let mut failed = 0;
    for piece in &finals {
        let context = history.recent(piece.start_ms);
        let started = Instant::now();
        let (translated, diagnostics) = translate_checked(&mut models, &piece.text, &context, true);
        let translated = translated.and_then(|text| korean(Ok(text)));
        let review = translated
            .as_ref()
            .ok()
            .and_then(|text| diagnostics.review(&piece.text, text));
        failed += usize::from(translated.is_err() || review.is_some());
        let translation_ms = started.elapsed().as_millis();
        let from = (piece.start_ms.max(0) as usize * 16).min(pcm.len());
        let to = (piece.end_ms.max(piece.start_ms).max(0) as usize * 16).min(pcm.len());
        let speaker = speaker_detector
            .as_mut()
            .and_then(|detector| detector.identify(&pcm[from..to]).ok().flatten());
        println!(
            "{}",
            serde_json::json!({
                "id": piece.id, "start_ms": piece.start_ms, "end_ms": piece.end_ms,
                "english": piece.text, "korean": translated.as_ref().ok(), "review": review,
                "translation_diagnostics": diagnostics,
                "input": translation_input(&piece.text, &diagnostics),
                "error": translated.as_ref().err(), "translation_ms": translation_ms,
                "speaker": speaker,
            })
        );
        history.push(piece.end_ms, &piece.text, translated.ok(), review);
    }
    println!(
        "{}",
        serde_json::json!({
            "measurement": "offline_sequential", "audio_ms": pcm.len() / 16, "asr_wall_ms": asr_wall_ms,
            "final_sentences": finals.len(), "untranslated_or_review": failed,
        })
    );
    if failed == 0 {
        Ok(())
    } else {
        Err(format!("Translations requiring review: {failed}."))
    }
}

// The desktop keeps drawing after Stop. A successful replay must also let
// the last dirty frame reach its normal deadline before the drain-only scan.
fn stopped_replay_result(all_drained: bool, timed_out: bool, dirty: bool) -> Option<bool> {
    if !all_drained || timed_out {
        return Some(false);
    }
    (!dirty).then_some(true)
}

pub fn run(mut args: Vec<String>) -> Result<(), String> {
    let translator = evaluation_option(&mut args, "--translator")?;
    let policy = evaluation_option(&mut args, "--policy")?;
    let english_target = target_arg(&mut args)?;
    use crate::recognition::{LanguagePreference, RecognitionMode};
    let recognition = RecognitionMode::for_evaluation(&mut args, english_target)?;
    let options = Options::parse(args)?;
    if !options.media.is_file() {
        return Err("Input media file not found.".into());
    }
    let model_probe = Models::new()
        .with_asr_evaluation_model(options.qwen_model.as_deref())?
        .with_translation_evaluation_model(options.hy_model.as_deref(), translator)?;
    let asr_models = model_probe.worker_models();
    let translation_models = model_probe.worker_models();
    if model_probe.capabilities() != (true, true) {
        return Err(format!(
            "Install an ASR model and {} before running the evaluation.",
            translator.name()
        ));
    }
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_format",
            "-show_streams",
            "-of",
            "json",
        ])
        .arg(&options.media)
        .output()
        .map_err(|error| format!("Could not start ffprobe: {error}"))?;
    if !probe.status.success() {
        return Err("ffprobe could not read the input file.".into());
    }
    let probe: Value = serde_json::from_slice(&probe.stdout).map_err(|error| error.to_string())?;
    if !probe["streams"]
        .as_array()
        .is_some_and(|streams| streams.iter().any(|stream| stream["codec_type"] == "audio"))
    {
        return Err("The input file has no audio stream.".into());
    }
    // Refuse reuse, so previous evaluation evidence is never overwritten.
    private_dir()
        .create(&options.out)
        .map_err(|error| format!("Could not create the output directory: {error}"))?;
    let origin = Instant::now();
    let mut journal = Journal::open(&options, origin)?;
    journal.english_target = english_target;
    // Replay skips the desktop inventory scan but honors the fixture's
    // speaker setting and uses the same scheduling policy.
    let timeline = crate::speaker_engine::timeline_models().is_some();
    let labels = speaker_labels(timeline);
    let mut metadata = json!({
        "event":"metadata", "app_version":env!("CARGO_PKG_VERSION"),
        "evaluator":format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        "target":if english_target {"en"}else{"ko"},
        "recognition":recognition, "bilingual":recognition == RecognitionMode::Auto,
        "speaker_experiment":crate::experiments::OPTIONS.speaker,
        "speaker_vad_requested":crate::experiments::OPTIONS.speech_vad.is_some(),
        "translation_experiment":crate::experiments::OPTIONS.translation,
        "preview_experiment":crate::experiments::OPTIONS.previews,
        "audio_wake_experiment":if crate::live::pcm_wakeups_enabled() { "event" } else { "poll" },
        "asr_cadence_experiment":crate::experiments::OPTIONS.asr_cadence,
        "measurement":"production_path_paced", "speed":1.0, "sample_rate":RATE,
        "channels":1, "sample_format":"s16le", "frame_samples":FRAME_SAMPLES,
        "frame_ms":80, "ui_tick_ms":40, "ring_ms":60_000,
        "clip_start_ms":options.start_ms, "requested_duration_ms":options.duration_ms,
        "stop_at_eof":options.stop_at_eof,
        "microphone_track":options.microphone,"microphone_looped":options.loop_microphone,
        "speaker_labels_enabled":labels,
        "speaker_timeline_enabled":labels && timeline,
        "drain_limit_ms":options.drain.as_millis(), "source_path":options.media,
        "source_probe":probe, "model_start":"cold_process", "os_cache":"uncontrolled",
        "asr":asr_models.asr_name(), "translation":translator.name(), "speaker":"production_detector",
        "evaluation_qwen_model":options.qwen_model,
        "evaluation_hy_model":options.hy_model,
        "policy":policy, "translator":translator,
        "pipeline":"App/start/handle/pump + live::run + translate + speakers::run",
    });
    #[cfg(any(test, feature = "model-lab"))]
    model_probe.record_translation_verification(&mut metadata);
    if options.record {
        metadata["recording"] = json!(true);
    }
    let experiments = &crate::experiments::OPTIONS;
    if !experiments.gate.is_empty() {
        metadata["gate_experiment"] = json!(experiments.gate);
    }
    if !experiments.asr_context.is_empty() {
        metadata["asr_context_experiment"] = json!(experiments.asr_context);
    }
    journal.write(metadata, 0)?;
    journal.flush()?;

    let (events, inbox) = mpsc::channel();
    let rings = [
        Arc::new(Mutex::new(Ring::default())),
        Arc::new(Mutex::new(Ring::default())),
    ];
    let ring = Arc::clone(&rings[0]);
    let capture = Arc::new(Capture {
        rings: rings.clone(),
        events: events.clone(),
    });
    let (mut app, workers) = App::launch(
        &events,
        capture,
        asr_models,
        translation_models,
        model_probe,
        true,
    );
    let mut language = LanguagePreference::load(None, recognition == RecognitionMode::Auto);
    language.settings.recognition = recognition;
    if english_target {
        language.settings.target = crate::recognition::Language::En;
    }
    app.model_view.details["speaker_enabled"] = json!(labels);
    app.pipeline.preview_policy = policy;
    app.language = Some(language);
    app.refresh();
    let cancel = Arc::new(AtomicBool::new(false));
    let result = (|| -> Result<(), String> {
        let two_inputs = options.microphone.is_some();
        app.pipeline.inputs[1].enabled = two_inputs;
        app.start(origin);
        if app.pipeline.phase != Phase::Starting {
            return Err("Could not start the evaluation session.".into());
        }
        // The synthetic capture origin is exactly media sample zero; model loading
        // still runs concurrently and can fall behind this same 60-second ring.
        #[cfg(target_os = "macos")]
        if options.record {
            let path = options.out.join("recording");
            private_dir().create(&path).map_err(|e| e.to_string())?;
            app.library.audio.prepare(true);
            app.library.audio.start_in(Ok(path), &app.pipeline);
        }
        let mut producers = Vec::new();
        for source in InputSource::ALL {
            let index = source.index();
            let path = if index == 0 {
                Some(&options.media)
            } else {
                options.microphone.as_ref()
            };
            let Some(path) = path else {
                continue;
            };
            let epoch = app.pipeline.inputs[index].epoch;
            app.handle(
                Event::Audio {
                    session: app.pipeline.session,
                    source,
                    epoch,
                    event: AudioEvent::Ready,
                },
                &events,
                origin,
            );
            producers.push(spawn_decoder(
                &options,
                ReplayInput {
                    source,
                    epoch,
                    ring: Arc::clone(&rings[index]),
                    path,
                },
                events.clone(),
                Arc::clone(&cancel),
                origin,
                app.pipeline.session,
            )?);
        }
        let mut eof_at = None;
        let mut stop_deadline: Option<Instant> = None;
        let mut decoded_samples = 0;
        let mut padding = 0;
        let mut decode_error = None;
        let mut drained = [false, !two_inputs];
        let mut input_ended = [false, !two_inputs];
        let mut microphone_samples = 0;
        let mut error_seen = false;
        let mut settled_at = None;
        let mut last_ui = origin - TICK;
        let mut last_health = origin;
        let mut warm_asr_ms = None;
        let mut warm_translation_ms = None;
        let completed;
        loop {
            let mut wait = crate::frame_wait(app.dirty, last_ui.elapsed(), false);
            if let Some(end) = stop_deadline {
                wait = wait.min(end.saturating_duration_since(Instant::now()));
            }
            let event = match inbox.recv_timeout(wait) {
                Ok(event) => Some(event),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(error) => return Err(error.to_string()),
            };
            let now = Instant::now();
            if stop_deadline.is_some_and(|end| now >= end) {
                completed = false;
                break;
            }
            let source_ms = ring.lock().unwrap().total / 16;
            if let Some(event) = event {
                record_event(&mut journal, &event, source_ms)?;
                match &event {
                    Event::Asr {
                        event: AsrEvent::Warm { .. },
                        ..
                    } => warm_asr_ms = Some(origin.elapsed().as_millis()),
                    Event::Translation {
                        work: None, result, ..
                    } if result.is_ok() => warm_translation_ms = Some(origin.elapsed().as_millis()),
                    Event::Asr {
                        event: AsrEvent::Error { .. },
                        ..
                    } => error_seen = true,
                    Event::Asr {
                        event: AsrEvent::Drained { source, .. },
                        ..
                    } => {
                        drained[source.index()] = true;
                        if !options.stop_at_eof {
                            app.pipeline.flush_sentence(*source, now);
                        }
                    }
                    Event::SourceEof {
                        source,
                        samples,
                        padding_samples,
                        result,
                    } => {
                        let index = source.index();
                        if index == 0 {
                            decoded_samples = *samples;
                            padding = *padding_samples;
                        } else {
                            microphone_samples = *samples;
                        }
                        if let Err(error) = result {
                            decode_error.get_or_insert_with(|| error.clone());
                        }
                        input_ended[index] = true;
                        app.pipeline.source_ended(*source, !options.stop_at_eof);
                        if input_ended.iter().all(|&ended| ended) {
                            eof_at = Some(now);
                            if options.stop_at_eof {
                                stop_deadline = Some(now + options.drain);
                                app.handle(Event::Ui(crate::Request::Stop), &events, now);
                            }
                        }
                    }
                    _ => {}
                }
                app.handle(event, &events, now);
            }
            if let Some(dispatched) = app.pump(now) {
                journal.write(
                    json!({
                        "event": "translation_dispatch",
                        "id": dispatched.id.to_string(), "revision": dispatched.revision,
                        "is_final": dispatched.is_final, "source_bytes": dispatched.source_bytes,
                        "queued_context_turns": dispatched.context_turns,
                        "first_candidate_age_ms": dispatched.first_candidate_age.as_millis(),
                        "candidate_age_ms": dispatched.candidate_age.as_millis(),
                        "eligible_wait_ms": dispatched.eligible_wait.as_millis(),
                    }),
                    source_ms,
                )?;
            }
            if app.dirty && now.duration_since(last_ui) >= TICK {
                journal.captions(&app.pipeline.captions, source_ms, false)?;
                app.dirty = false;
                last_ui = now;
            }
            if now.duration_since(last_health) >= Duration::from_secs(1) {
                let (translations, speakers) = app.pipeline.captions.evaluation_pending();
                journal.write(
                    json!({"event":"health", "audio":ring.lock().unwrap().stats(),
                    "microphone_audio":two_inputs.then(|| rings[1].lock().unwrap().stats()),
                    "caption_dropped":app.pipeline.captions.dropped,"pending_translations":translations,
                    "pending_speakers":speakers,"asr_warm":warm_asr_ms.is_some(),
                    "translation_warm":app.pipeline.translation_warm,"speaker_notice":app.pipeline.speaker_notice,
                    "phase":app.pipeline.phase,"status":app.pipeline.status}),
                    source_ms,
                )?;
                journal.flush()?;
                last_health = now;
            }
            if let Some(eof) = eof_at {
                let all_drained = drained.iter().all(|&ended| ended);
                if options.stop_at_eof && app.pipeline.phase == Phase::Stopped {
                    let Some(result) =
                        stopped_replay_result(all_drained, app.pipeline.stop_timed_out, app.dirty)
                    else {
                        continue;
                    };
                    completed = result;
                    break;
                }
                let (translations, speakers) = app.pipeline.captions.evaluation_pending();
                let settled = all_drained
                    && translations == 0
                    && app.pipeline.translating.is_none()
                    && !app.pipeline.speaker_timeline_pending()
                    && speakers == 0;
                if settled {
                    let since = *settled_at.get_or_insert(now);
                    if now.duration_since(since) >= Duration::from_secs(1) {
                        completed = true;
                        break;
                    }
                } else {
                    settled_at = None;
                }
                if now.duration_since(eof) >= options.drain {
                    completed = false;
                    break;
                }
                // A failed ASR input has no lane left to drain. Translation and
                // speaker jobs still get their full bounded completion period.
                if error_seen
                    && translations == 0
                    && app.pipeline.translating.is_none()
                    && speakers == 0
                    && now.duration_since(eof) >= Duration::from_secs(2)
                {
                    completed = false;
                    break;
                }
            }
        }
        cancel.store(true, Ordering::Release);
        for producer in producers {
            let _ = producer.join();
        }
        #[cfg(target_os = "macos")]
        if options.record {
            app.library.audio.finish(&app.pipeline);
            let audio = app.library.audio.view(false, false);
            if !app.library.audio.included || audio["error"] != "" {
                return Err("Replay recording failed.".into());
            }
            journal.write(
                json!({"event":"recording","audio":audio}),
                decoded_samples / 16,
            )?;
        }
        let source_ms = decoded_samples / 16;
        journal.captions(&app.pipeline.captions, source_ms, true)?;
        journal.final_captions(&options.out.join("captions.jsonl"))?;
        let (pending_translations, pending_speakers) = app.pipeline.captions.evaluation_pending();
        let mut summary = json!({"event":"summary", "completed":completed && decode_error.is_none() && !error_seen
                && decoded_samples > 0 && (!two_inputs || microphone_samples > 0),
            "policy":policy, "translator":translator,
            "asr_drained":drained.iter().all(|&ended| ended),"decode_error":decode_error,"asr_error":error_seen,
            "stop_timed_out": app.pipeline.stop_timed_out,
            "usage":app.pipeline.usage(if two_inputs { 2 } else { 1 }),
            "audio_samples":decoded_samples,"audio_ms":decoded_samples as f64/16.0,
            "microphone_samples":two_inputs.then_some(microphone_samples),
            "microphone_audio":two_inputs.then(|| rings[1].lock().unwrap().stats()),
            "padding_samples":padding,"wall_ms":origin.elapsed().as_millis(),
            "drain_wall_ms":eof_at.map(|eof:Instant| eof.elapsed().as_millis()),
            "asr_warm_wall_ms":warm_asr_ms,"translation_warm_wall_ms":warm_translation_ms,
            "caption_count":journal.latest.len(),"caption_dropped":app.pipeline.captions.dropped,
            "pending_translations":pending_translations,"pending_speakers":pending_speakers,
            "speaker_notice":app.pipeline.speaker_notice,"audio":ring.lock().unwrap().stats()});
        journal.write(summary.clone(), source_ms)?;
        journal.flush()?;
        // Aggregate only after pacing and event logging have finished.
        for (track, name) in rings.iter().zip(["audio", "microphone_audio"]) {
            if summary[name].is_object() {
                let waits = std::mem::take(&mut track.lock().unwrap().asr_read_ms);
                summary[name]["asr_read_wait"] = latency::distribution(waits);
            }
        }
        summary["recognition"] = json!(recognition);
        summary["caption_latency"] = journal.caption_latency();
        if english_target {
            summary["target"] = "en".into();
            let latency = &mut summary["caption_latency"];
            for key in ["coverage", ""] {
                let node = if key.is_empty() {
                    &mut *latency
                } else {
                    &mut latency[key]
                };
                if let Some(fields) = node.as_object_mut() {
                    *fields = std::mem::take(fields)
                        .into_iter()
                        .map(|(name, value)| {
                            (
                                name.replace("english", "source")
                                    .replace("korean", "target"),
                                value,
                            )
                        })
                        .collect();
                }
            }
        }
        let mut summary_file = private_file(&options.out.join("summary.json"))?;
        serde_json::to_writer_pretty(&mut summary_file, &summary)
            .map_err(|error| error.to_string())?;
        if summary["completed"] == true {
            Ok(())
        } else {
            Err("Evaluation incomplete. See summary.json in the private output directory.".into())
        }
    })();
    cancel.store(true, Ordering::Release);
    app.shutdown(workers);
    result
}

struct ReplayInput<'a> {
    source: InputSource,
    epoch: u64,
    ring: Arc<Mutex<Ring>>,
    path: &'a Path,
}

fn spawn_decoder(
    options: &Options,
    input: ReplayInput<'_>,
    events: Sender<Event>,
    cancel: Arc<AtomicBool>,
    origin: Instant,
    session: u64,
) -> Result<thread::JoinHandle<()>, String> {
    let ReplayInput {
        source,
        epoch,
        ring,
        path,
    } = input;
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
    if source == InputSource::Microphone && options.loop_microphone {
        command.args(["-stream_loop", "-1"]);
    }
    if source == InputSource::System && options.start_ms > 0 {
        command.args(["-ss", &format!("{:.3}", options.start_ms as f64 / 1_000.0)]);
    }
    command.arg("-i").arg(path);
    if let Some(duration) = options.duration_ms {
        command.args(["-t", &format!("{:.3}", duration as f64 / 1_000.0)]);
    }
    command
        .args([
            "-map", "0:a:0", "-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "pipe:1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start ffmpeg: {error}"))?;
    let mut output = child.stdout.take().unwrap();
    let mut errors = child.stderr.take().unwrap();
    Ok(thread::spawn(move || {
        let stderr = thread::spawn(move || {
            let mut tail = Vec::new();
            let mut bytes = [0; 4_096];
            while let Ok(count) = errors.read(&mut bytes) {
                if count == 0 {
                    break;
                }
                if tail.len() < 65_536 {
                    tail.extend_from_slice(&bytes[..count.min(65_536 - tail.len())]);
                }
            }
            tail
        });
        let mut samples = 0_u64;
        let mut padding = 0;
        let result = (|| -> Result<(), String> {
            loop {
                let mut bytes = [0_u8; FRAME_SAMPLES * 2];
                let mut length = 0;
                while length < bytes.len() {
                    match output.read(&mut bytes[length..]) {
                        Ok(0) => break,
                        Ok(count) => length += count,
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(error) => return Err(error.to_string()),
                    }
                }
                if length == 0 {
                    break;
                }
                if length % 2 != 0 {
                    return Err("FFmpeg returned an incomplete S16LE sample.".into());
                }
                let mut pcm = bytes[..length]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|sample| i16::from_le_bytes([sample[0], sample[1]]))
                    .collect::<Vec<_>>();
                samples += pcm.len() as u64;
                let target = origin + sample_duration(samples);
                while let Some(wait) = target.checked_duration_since(Instant::now()) {
                    if cancel.load(Ordering::Acquire) {
                        return Err("Evaluation canceled.".into());
                    }
                    thread::sleep(wait.min(Duration::from_millis(20)));
                }
                if cancel.load(Ordering::Acquire) {
                    return Err("Evaluation canceled.".into());
                }
                // Production timestamps have millisecond resolution. Preserve the
                // final real samples by padding at most 15 zero samples (<1 ms).
                if length < bytes.len() {
                    padding = (16 - pcm.len() % 16) % 16;
                    pcm.resize(pcm.len() + padding, 0);
                }
                let end_ms = {
                    let mut ring = ring.lock().unwrap();
                    ring.append(&pcm, Instant::now().saturating_duration_since(target));
                    ring.total / 16
                };
                if events
                    .send(Event::Audio {
                        session,
                        source,
                        epoch,
                        event: AudioEvent::Pcm {
                            end_ms: end_ms as i64,
                            peak: 0,
                        },
                    })
                    .is_err()
                {
                    return Err("The evaluation receiver closed.".into());
                }
                if length < bytes.len() {
                    break;
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait();
        let stderr = stderr.join().unwrap_or_default();
        let result = result.and_then(|()| match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!(
                "FFmpeg {status}: {}",
                String::from_utf8_lossy(&stderr)
            )),
            Err(error) => Err(error.to_string()),
        });
        let _ = events.send(Event::SourceEof {
            source,
            samples,
            padding_samples: padding,
            result,
        });
    }))
}

fn fingerprint<T: Hash + ?Sized>(value: &T) -> String {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn record_event(journal: &mut Journal, event: &Event, source_ms: u64) -> Result<(), String> {
    let value = match event {
        Event::Asr {
            event:
                AsrEvent::Transcript {
                    source,
                    epoch,
                    id,
                    start_ms,
                    end_ms,
                    is_final,
                    text,
                },
            ..
        } => json!({
            "event":"asr","source":source,"epoch":epoch,"source_id":((epoch<<32)|id).to_string(),
            "start_ms":start_ms,"end_ms":end_ms,"source_start_ms":journal.source_start_ms+(*start_ms).max(0) as u64,
            "source_end_ms":journal.source_start_ms+(*end_ms).max(0) as u64,"is_final":is_final,"english":text}),
        Event::Asr {
            event: AsrEvent::PreviewPause { source, epoch, id },
            ..
        } => json!({
            "event":"preview_pause","source":source,"epoch":epoch,"source_id":((epoch<<32)|id).to_string()
        }),
        Event::Asr {
            event: AsrEvent::Withdraw { source, epoch, id },
            ..
        } => json!({
            "event":"asr_withdraw","source":source,"epoch":epoch,"source_id":((epoch<<32)|id).to_string()
        }),
        Event::Asr {
            event:
                AsrEvent::DecodeTiming {
                    source,
                    epoch,
                    id,
                    end_ms,
                    samples,
                    trailing_quiet_ms,
                    finalizing,
                    filtered_tail,
                    decoded_chunks,
                    elapsed,
                },
            ..
        } => {
            if let Some(quiet) = *trailing_quiet_ms
                && quiet > 0
            {
                journal
                    .quiet_at_end_ms
                    .insert((source.index(), *end_ms), quiet);
            }
            json!({
                "event":"asr_decode","source":source,"epoch":epoch,"source_id":((epoch<<32)|id).to_string(),
                "source_end_ms":journal.source_start_ms+(*end_ms).max(0) as u64,
                "samples":samples,"finalizing":finalizing,"decoded_chunks":decoded_chunks,"decode_us":elapsed.as_micros(),
                "trailing_quiet_ms":trailing_quiet_ms,"filtered_tail":filtered_tail
            })
        }
        Event::Asr {
            event: AsrEvent::Warm { .. },
            ..
        } => json!({"event":"model_warm","model":"asr"}),
        Event::Asr {
            event:
                AsrEvent::Activity {
                    source,
                    epoch,
                    speaking,
                },
            ..
        } => json!({"event":"activity","source":source,"epoch":epoch,"speaking":speaking}),
        Event::Asr {
            event:
                AsrEvent::Drained {
                    source,
                    epoch,
                    end_ms,
                },
            ..
        } => json!({"event":"asr_drained","source":source,"epoch":epoch,"end_ms":end_ms}),
        Event::Asr {
            event:
                AsrEvent::Error {
                    source,
                    epoch,
                    message,
                },
            ..
        } => {
            json!({"event":"error","component":"asr","source":source,"epoch":epoch,"message":message})
        }
        Event::Translation { work, result, .. } => {
            let input = work
                .as_ref()
                .map(|work| translation_input(&work.text, &work.diagnostics));
            json!({"event":if work.is_some(){"translation_result"}else{"model_warm"},
            "model":"translation","id":work.as_ref().map(|work|work.id.to_string()),"revision":work.as_ref().map(|work|work.revision),
            "is_final":work.as_ref().map(|work|work.is_final),"input":input,"ok":result.is_ok(),"korean":result.as_ref().ok(),"error":result.as_ref().err()})
        }
        Event::Speaker {
            id, stage, profile, ..
        } => {
            json!({"event":"speaker_result","id":id.to_string(),"stage":if *stage==speakers::Stage::Final{"final"}else{"preview"},"speaker":profile})
        }
        Event::SpeakerUnavailable { error, .. } => {
            json!({"event":"error","component":"speaker","message":error})
        }
        Event::SpeakerTimeline {
            source,
            epoch,
            through_ms,
            spans,
            ..
        } => {
            json!({"event":"speaker_timeline","source":source,"epoch":epoch,
                "through_ms":through_ms,"spans":spans})
        }
        Event::SourceEof {
            source,
            samples,
            padding_samples,
            result,
        } => {
            json!({"event":"source_eof","source":source,"samples":samples,"padding_samples":padding_samples,"ok":result.is_ok(),"error":result.as_ref().err()})
        }
        _ => return Ok(()),
    };
    journal.write(value, source_ms)
}

fn sample_duration(samples: u64) -> Duration {
    Duration::from_nanos((samples as u128 * 1_000_000_000 / RATE as u128) as u64)
}
fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn private_file(path: &Path) -> Result<File, String> {
    private_file_options()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
#[test]
fn withdraw_removes_only_the_rejected_draft_from_the_final_replay() {
    let out = tempfile::tempdir().unwrap();
    let options = Options::parse(vec![
        "fixture.wav".into(),
        "--out".into(),
        out.path().to_str().unwrap().into(),
    ])
    .unwrap();
    let now = Instant::now();
    let mut journal = Journal::open(&options, now).unwrap();
    let mut captions = Captions::default();
    captions.ingest(1, 0, 600, true, "Confirmed.", vec![], false, now);
    captions.ingest(2, 700, 1_200, false, "Rejected.", vec![], false, now);
    journal.captions(&captions, 1_200, false).unwrap();
    let withdrawal = crate::sentences::Withdrawal {
        id: 2,
        replacement: None,
    };
    assert!(captions.withdraw(InputSource::System, &withdrawal, now));
    journal.captions(&captions, 1_300, false).unwrap();
    journal.captions(&Captions::default(), 1_400, true).unwrap();
    let saved = out.path().join("captions.jsonl");
    journal.final_captions(&saved).unwrap();
    let entry: Value = serde_json::from_str(&std::fs::read_to_string(saved).unwrap()).unwrap();
    assert_eq!(entry["english"], "Confirmed.");
    assert!(!journal.times.contains_key(&2));
    let latency = journal.caption_latency();
    assert_eq!(latency["first_english"]["count"], 1);
    assert_eq!(latency["first_korean"]["count"], 0);
    assert_eq!(latency["final_korean"]["count"], 0);
    assert!(!latency.to_string().contains("Confirmed"));
}

#[cfg(test)]
#[path = "tests/eval_replay.rs"]
mod tests;

#[test]
fn replay_recognition_is_independent_of_output_language() {
    use crate::recognition::RecognitionMode;
    for (target, mode, expected) in [
        ("en", "ko", RecognitionMode::Ko),
        ("ko", "auto", RecognitionMode::Auto),
        ("en", "en", RecognitionMode::En),
    ] {
        let mut args = ["--recognition", mode, "--target", target, "movie.mp4"]
            .map(String::from)
            .to_vec();
        let english = target_arg(&mut args).unwrap();
        assert_eq!(english, target == "en");
        assert_eq!(
            RecognitionMode::for_evaluation(&mut args, english).unwrap(),
            expected
        );
        assert_eq!(args, ["movie.mp4"]);
    }
    assert!(
        RecognitionMode::for_evaluation(&mut vec!["--recognition".into(), "other".into()], true)
            .is_err()
    );
    assert_eq!(
        RecognitionMode::for_evaluation(&mut vec![], true).unwrap(),
        RecognitionMode::Auto
    );
}

#[test]
fn english_journal_uses_role_based_timing_without_mutating_legacy_records() {
    let out = tempfile::tempdir().unwrap();
    let options = Options::parse(vec![
        "clip.wav".into(),
        "--out".into(),
        out.path().to_str().unwrap().into(),
    ])
    .unwrap();
    let mut journal = Journal::open(&options, Instant::now()).unwrap();
    let legacy = json!({"english":"원문","korean":"Output","timing":{"first_english_wall_ms":15,"first_korean_wall_ms":42,"first_final_wall_ms":80}});
    let mut row = legacy.clone();
    journal.target_fields(&mut row);
    assert_eq!(row, legacy);
    journal.english_target = true;
    journal.target_fields(&mut row);
    assert_eq!(
        row,
        json!({"source_text":"원문","target_text":"Output","timing":{"first_source_wall_ms":15,"first_target_wall_ms":42,"first_final_wall_ms":80}})
    );
}

#[test]
fn hy_i1_rejects_missing_relative_or_unpinned_weights_before_writing_results() {
    let tmp = tempfile::tempdir().unwrap();
    let model = tmp.path().join("Hy-MT3-1.8B.i1-IQ2_M.gguf");
    let input = tmp.path().join("input.jsonl");
    let output = tmp.path().join("output.jsonl");
    std::fs::write(&model, b"fixture").unwrap();
    std::fs::write(&input, b"").unwrap();
    for (path, expected) in [
        (None, "explicit"),
        (Some("relative.gguf"), "absolute"),
        (model.to_str(), "pinned"),
    ] {
        let mut args = vec![
            input.to_str().unwrap().into(),
            "--out".into(),
            output.to_str().unwrap().into(),
            "--translator".into(),
            "hyi1".into(),
        ];
        if let Some(path) = path {
            args.extend(["--hy-model", path].map(str::to_owned));
        }
        assert!(translate_reference(args).unwrap_err().contains(expected));
        assert!(!output.exists());
    }
}

#[test]
fn evaluation_options_are_explicit_and_unambiguous() {
    use crate::{captions::PreviewPolicy, models::Translator};
    assert_eq!(Translator::Hy.name(), "Hy-MT3");
    assert_eq!(Translator::HyI1.name(), "Hy-MT3-i1");
    let mut i1 = vec!["--translator".into(), "hyi1".into()];
    let translator = evaluation_option::<Translator>(&mut i1, "--translator").unwrap();
    assert_eq!(translator, Translator::HyI1);
    assert_eq!(json!(translator), "hyi1");
    assert!(i1.is_empty());
    assert_eq!(Translator::Tri.name(), "Tri-1.8B-Translation");
    let mut args = vec![
        "--policy".to_owned(),
        "adaptive".into(),
        "--translator".into(),
        "tri".into(),
    ];
    assert_eq!(
        evaluation_option::<Translator>(&mut args, "--translator").unwrap(),
        Translator::Tri
    );
    assert!(matches!(
        evaluation_option(&mut args, "--policy"),
        Ok(PreviewPolicy::Adaptive)
    ));
    assert!(args.is_empty());
    assert!(matches!(
        evaluation_option(&mut args, "--policy"),
        Ok(PreviewPolicy::Baseline)
    ));
    assert!(matches!(
        evaluation_option(&mut args, "--translator"),
        Ok(Translator::Hy)
    ));
    for flags in [
        ["--translator", "hy", "--translator", "tri"],
        ["--translator", "unknown", "x", "y"],
    ] {
        assert!(
            evaluation_option::<Translator>(&mut flags.map(String::from).to_vec(), "--translator")
                .is_err()
        );
    }
    assert!(
        Options::parse(
            ["a", "--out", "b", "--hy-model", "x", "--hy-model", "y"]
                .map(String::from)
                .into()
        )
        .is_err()
    );
    assert!(
        translate_reference(
            ["input", "--out", "--hy-model", "--translator", "tri"]
                .map(String::from)
                .into()
        )
        .unwrap_err()
        .contains("explicit")
    );
}
