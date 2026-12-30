use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    time::Duration,
};

use serde::Serialize;

#[cfg(not(target_arch = "wasm32"))]
use crate::Event;
use crate::{live::InputSource, speaker_engine::SpeakerEngine};

const SAMPLES_PER_MS: usize = 16;
pub const MIN_UTTERANCE_MS: i64 = 1_300;
const EXPERIMENTAL_SHORT_MS: i64 = 900;
pub const PREVIEW_UTTERANCE_MS: i64 = 4_000;
const MIN_BRIEF_MS: usize = 2_200;
const PROFILE_WINDOW: usize = 4_000 * SAMPLES_PER_MS;
const MAX_PROFILES: usize = 32;
const MATCH_THRESHOLD: f32 = 0.55;
const NEW_SPEAKER_THRESHOLD: f32 = 0.46;
const NEW_BRIEF_SPEAKER_THRESHOLD: f32 = 0.35;
const CLEAR_MATCH_THRESHOLD: f32 = 0.50;
const CLEAR_MATCH_MARGIN: f32 = 0.16;
const RECOVERY_WINDOW_MS: i64 = 10_000;
const MIN_MARGIN: f32 = 0.09;

/// An opt-in A/B experiment; matching thresholds and profile creation stay
/// unchanged. The embedding runtime rejects anything below 900 milliseconds.
pub fn minimum_utterance_ms() -> i64 {
    minimum_for_policy(short_turns_enabled())
}

fn short_turns_enabled() -> bool {
    crate::experiments::OPTIONS.speaker.as_deref() == Some("short")
}

fn minimum_for_policy(short_turns: bool) -> i64 {
    if short_turns {
        EXPERIMENTAL_SHORT_MS
    } else {
        MIN_UTTERANCE_MS
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, Serialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub avatar: u8,
    pub color: u8,
}

// A nickname is a word for the weather or a scene followed by the name of the
// character drawn beside it: SUBJECTS follows the avatars in ui/speaker-avatars.svg.
// The adjectives avoid colours, which could contradict the picture, and words
// that read as a judgement on the person speaking.
const ADJECTIVES: [&str; 16] = [
    "맑은",
    "시원한",
    "화창한",
    "고요한",
    "청명한",
    "잔잔한",
    "선선한",
    "포근한",
    "은은한",
    "산뜻한",
    "평화로운",
    "싱그러운",
    "따스한",
    "살랑이는",
    "아늑한",
    "상쾌한",
];
const SUBJECTS: [&str; 12] = [
    "잎새",
    "블루베리",
    "자수정",
    "푸딩",
    "솜사탕",
    "눈사람",
    "산토끼",
    "선인장",
    "한라봉",
    "인절미",
    "완두콩",
    "물방울",
];
// The words nicknames were made from before they matched the avatars, slot for
// slot. Saved records keep those names in their files.
const EARLIER_ADJECTIVES: [&str; 16] = [
    "맑은",
    "푸른",
    "은빛",
    "느긋한",
    "반짝이는",
    "차분한",
    "다정한",
    "포근한",
    "부지런한",
    "산뜻한",
    "넉넉한",
    "싱그러운",
    "온화한",
    "자유로운",
    "상냥한",
    "활기찬",
];
const EARLIER_SUBJECTS: [&str; 12] = [
    "고양이",
    "여우",
    "토끼",
    "곰",
    "부엉이",
    "새",
    "고래",
    "물고기",
    "거북이",
    "나뭇잎",
    "별",
    "달",
];

impl Profile {
    /// Shows a nickname generated from the earlier words in today's words for
    /// the same slot and avatar. Any other name stays as it is, so a name
    /// someone chose is never replaced.
    pub fn refresh_generated_name(&mut self) {
        let avatar = usize::from(self.avatar);
        let Some(adjective) = EARLIER_SUBJECTS.get(avatar).and_then(|subject| {
            self.name
                .strip_suffix(subject)
                .and_then(|rest| rest.strip_suffix(' '))
        }) else {
            return;
        };
        if let Some(slot) = EARLIER_ADJECTIVES
            .iter()
            .position(|word| *word == adjective)
        {
            self.name = format!("{} {}", ADJECTIVES[slot], SUBJECTS[avatar]);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Preview,
    Final,
}

pub struct Work {
    pub session: u64,
    pub id: u64,
    pub stage: Stage,
    pub source: InputSource,
    pub epoch: u64,
    pub end_ms: i64,
    pub pcm: Vec<i16>,
}

pub enum Command {
    Analyze(Work),
    Timeline(TimelineWork),
    Reset,
}

pub(crate) struct TimelineWork {
    pub session: u64,
    pub source: InputSource,
    pub epoch: u64,
    pub read_from_ms: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub lane_offset_ms: i64,
    pub pcm: Vec<i16>,
}

#[derive(Clone, Serialize)]
pub(crate) struct SpeechSpan {
    pub start_ms: i64,
    pub end_ms: i64,
    pub profile: Profile,
}

// Retain one unresolved short turn per input, never its audio.
struct Unassigned {
    id: u64,
    epoch: u64,
    end_ms: i64,
    known: usize,
    preceding: Option<Profile>,
    embedding: Vec<f32>,
}

impl Unassigned {
    fn matches(&self, work: &Work, profile: &Profile, voices: &mut Voices) -> bool {
        let elapsed = work.end_ms - self.end_ms;
        if self.epoch != work.epoch || !(1..=RECOVERY_WINDOW_MS).contains(&elapsed) {
            return false;
        }
        // A full, disjoint follow-up can refine an existing centroid.
        // Only matching full turns on both sides allow a brief turn to
        // use the clear-winner rule. Never learn from a retrospective match.
        let full_followup =
            work.pcm.len() >= PROFILE_WINDOW && work.pcm.len() <= elapsed as usize * SAMPLES_PER_MS;
        // Some captions never reach the speaker queue. Check both ID gaps
        // before using neighboring labels as evidence.
        let sample = if full_followup
            && self.id.checked_add(1) == Some(work.id)
            && self.preceding.as_ref() == Some(profile)
        {
            Sample::Corroborated
        } else {
            Sample::KnownOnly
        };
        (full_followup
            || voices.profiles[self.known..]
                .iter()
                .any(|(p, _)| p == profile))
            && voices
                .classify_with_adaptation(self.embedding.clone(), sample, false)
                .as_ref()
                == Some(profile)
    }
}

// Keep only the normalized first window for the pending preview on each
// input. A final may have different boundaries or samples, so validate the
// window as well as the caption before reusing it. Never retain raw audio.
#[derive(Default)]
struct PreviewCache {
    hash: RandomState,
    slots: [Option<(u64, Vec<f32>)>; 2],
}

impl PreviewCache {
    fn first(
        &mut self,
        work: Option<&Work>,
        window: &[i16],
        extract: impl FnOnce() -> Result<Vec<f32>, String>,
    ) -> Result<Option<Vec<f32>>, String> {
        let Some(work) = work.filter(|_| window.len() == PROFILE_WINDOW) else {
            return extract().map(normalize);
        };
        let slot = &mut self.slots[work.source.index()];
        let key = self
            .hash
            .hash_one((work.session, work.epoch, work.id, window));
        if let Some((previous, embedding)) = slot.take()
            && work.stage == Stage::Final
            && previous == key
        {
            return Ok(Some(embedding));
        }
        let first = normalize(extract()?);
        if work.stage == Stage::Preview
            && let Some(embedding) = &first
        {
            *slot = Some((key, embedding.clone()));
        }
        Ok(first)
    }
}

struct FullTurn {
    id: u64,
    epoch: u64,
    end_ms: i64,
    profile: Profile,
}

impl FullTurn {
    fn precedes(&self, work: &Work) -> bool {
        let elapsed = work.end_ms - self.end_ms;
        self.epoch == work.epoch
            && self.id.checked_add(1) == Some(work.id)
            && (1..=RECOVERY_WINDOW_MS).contains(&elapsed)
            && work.pcm.len() <= elapsed as usize * SAMPLES_PER_MS
    }
}

pub struct Detector {
    preview: PreviewCache,
    engine: SpeakerEngine,
    voices: Voices,
    short_turns: bool,
    pending: [Option<Unassigned>; 2],
    previous: [Option<FullTurn>; 2],
}

impl Detector {
    pub fn open() -> Result<Self, String> {
        Ok(Self {
            preview: PreviewCache::default(),
            engine: SpeakerEngine::open()?,
            voices: Voices::default(),
            short_turns: short_turns_enabled(),
            pending: [None, None],
            previous: [None, None],
        })
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn preview_after_ms(&self) -> i64 {
        // In a conversation, wait for a disjoint tail to check for a
        // handoff. A solo speaker can be shown after the first window.
        if self.voices.profiles.len() >= 2 {
            PREVIEW_UTTERANCE_MS + MIN_UTTERANCE_MS
        } else {
            PREVIEW_UTTERANCE_MS
        }
    }

    pub(crate) fn analyze(
        &mut self,
        work: &Work,
    ) -> Result<(Option<Profile>, Option<u64>), String> {
        let slot = &mut self.pending[work.source.index()];
        if slot
            .as_ref()
            .is_some_and(|p| p.epoch != work.epoch || work.end_ms - p.end_ms > RECOVERY_WINDOW_MS)
        {
            *slot = None;
        }
        let profile = self.detect(&work.pcm, Some(work))?;
        let slot = &mut self.pending[work.source.index()];
        let recovered = if work.stage == Stage::Final
            && let (Some(previous), Some(current)) = (slot.as_ref(), profile.as_ref())
            && previous.matches(work, current, &mut self.voices)
        {
            slot.take().map(|p| p.id)
        } else {
            None
        };
        if work.stage == Stage::Final {
            // An intervening final breaks adjacency, even if unidentified.
            if let Some(turn) = slot
                && turn.id != work.id
            {
                turn.preceding = None;
            }
            self.previous[work.source.index()] = profile
                .as_ref()
                .filter(|_| work.pcm.len() >= PROFILE_WINDOW)
                .map(|p| FullTurn {
                    id: work.id,
                    epoch: work.epoch,
                    end_ms: work.end_ms,
                    profile: p.clone(),
                });
        }
        Ok((profile, recovered))
    }

    pub fn identify(&mut self, pcm: &[i16]) -> Result<Option<Profile>, String> {
        self.detect(pcm, None)
    }

    fn detect(&mut self, pcm: &[i16], work: Option<&Work>) -> Result<Option<Profile>, String> {
        if pcm.len() < minimum_for_policy(self.short_turns) as usize * SAMPLES_PER_MS {
            return Ok(None);
        }
        let experimental_short =
            self.short_turns && pcm.len() < MIN_UTTERANCE_MS as usize * SAMPLES_PER_MS;
        let profile = if pcm.len() >= PROFILE_WINDOW * 2 {
            let Some(first) = self.embed(pcm, work)? else {
                return Ok(None);
            };
            let Some(last) = normalize(self.engine.embed(&pcm[pcm.len() - PROFILE_WINDOW..])?)
            else {
                return Ok(None);
            };
            self.voices.classify_long(
                work.map_or(Stage::Final, |w| w.stage),
                pcm,
                first,
                last,
                |middle| self.engine.embed(middle),
            )?
        } else if experimental_short {
            if self.voices.profiles.is_empty() {
                return Ok(None);
            }
            // A short acknowledgment can match an established voice, but it
            // must never seed a speaker or pull an established centroid toward
            // a noisy short sample. Confidence and ambiguity gates are intact.
            self.embed(pcm, work)?.and_then(|embedding| {
                self.voices
                    .classify_with_adaptation(embedding, Sample::KnownOnly, false)
            })
        } else {
            let sample = match pcm.len() / SAMPLES_PER_MS {
                0..MIN_BRIEF_MS => Sample::KnownOnly,
                MIN_BRIEF_MS..4_000 => Sample::Brief,
                _ => Sample::Full,
            };
            let Some(embedding) = self.embed(pcm, work)? else {
                return Ok(None);
            };
            let stage = work.map_or(Stage::Final, |w| w.stage);
            let conflict = self
                .voices
                .handoff(&embedding, pcm, stage, |tail| self.engine.embed(tail))?;
            if conflict && stage == Stage::Final {
                return Ok(None);
            }
            if let Some(work) =
                work.filter(|w| w.stage == Stage::Final && pcm.len() < PROFILE_WINDOW)
            {
                let mut result = self.voices.classify(embedding.clone(), sample);
                if cfg!(target_arch = "wasm32")
                    && result.is_none()
                    && self
                        .voices
                        .distinct_halves(&embedding, pcm, |half| self.engine.embed(half))?
                {
                    result = self.voices.classify(embedding.clone(), Sample::Full);
                }
                if result.is_none() && self.engine.speech_present(pcm) != Some(false) {
                    self.pending[work.source.index()] = Some(Unassigned {
                        id: work.id,
                        epoch: work.epoch,
                        end_ms: work.end_ms,
                        known: self.voices.profiles.len(),
                        preceding: self.previous[work.source.index()]
                            .as_ref()
                            .filter(|turn| sample == Sample::Brief && turn.precedes(work))
                            .map(|turn| turn.profile.clone()),
                        embedding,
                    });
                }
                result
            } else {
                // Preview confidence only controls early display. Keep the
                // established profile history used for final verification.
                self.voices
                    .classify(embedding, sample)
                    .filter(|_| !conflict)
            }
        };
        // Apply the optional gate after profile creation and centroid updates.
        Ok(speech_supported_label(profile, || {
            self.engine.speech_present(pcm)
        }))
    }

    fn embed(&mut self, pcm: &[i16], work: Option<&Work>) -> Result<Option<Vec<f32>>, String> {
        let first = &pcm[..pcm.len().min(PROFILE_WINDOW)];
        self.preview.first(work, first, || self.engine.embed(first))
    }
}

fn speech_supported_label(
    profile: Option<Profile>,
    speech: impl FnOnce() -> Option<bool>,
) -> Option<Profile> {
    profile.filter(|_| speech() != Some(false))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run(queue: Receiver<Command>, events: Sender<Event>, active: Arc<AtomicU64>) {
    let mut detector: Option<Detector> = None;
    let mut timeline_engine = None;
    let mut session = 0;
    let mut unavailable = false;
    let mut timeline_profiles = HashMap::<(usize, u8), Profile>::new();
    let mut timeline_voices = Voices::default();
    loop {
        let command = match queue.recv_timeout(Duration::from_millis(500)) {
            Ok(command) => command,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) if session == active.load(Ordering::Acquire) => continue,
            Err(RecvTimeoutError::Timeout) => Command::Reset,
        };
        let incoming = match &command {
            Command::Analyze(work) => work.session,
            Command::Timeline(work) => work.session,
            Command::Reset => {
                detector = None;
                timeline_engine = None;
                session = 0;
                unavailable = false;
                timeline_profiles.clear();
                timeline_voices = Voices::default();
                continue;
            }
        };
        if incoming != active.load(Ordering::Acquire) {
            continue;
        }
        if incoming != session {
            detector = None;
            timeline_engine = None;
            session = incoming;
            unavailable = false;
            timeline_profiles.clear();
            timeline_voices = Voices::default();
        }
        if let Command::Timeline(work) = command {
            let result = (|| {
                if timeline_engine.is_none() {
                    timeline_engine = Some(SpeakerEngine::open_timeline()?);
                }
                let segments = timeline_engine.as_mut().unwrap().timeline(&work)?;
                let source = work.source.index();
                let spans = segments
                    .into_iter()
                    .filter_map(|(start_ms, end_ms, label)| {
                        let key = (source, label);
                        if !timeline_profiles.contains_key(&key)
                            && timeline_voices.profiles.len() >= 64
                        {
                            return None;
                        }
                        let profile = timeline_profiles
                            .entry(key)
                            .or_insert_with(|| {
                                let mut profile = timeline_voices.new_profile();
                                profile.id.insert(0, 't');
                                timeline_voices.profiles.push((profile.clone(), Vec::new()));
                                profile
                            })
                            .clone();
                        Some(SpeechSpan {
                            start_ms: work.lane_offset_ms + start_ms,
                            end_ms: work.lane_offset_ms + end_ms,
                            profile,
                        })
                    })
                    .collect();
                Ok::<Vec<SpeechSpan>, String>(spans)
            })();
            if result.is_err() {
                timeline_engine = None;
            }
            if active.load(Ordering::Acquire) == session
                && events
                    .send(Event::SpeakerTimeline {
                        session,
                        source: work.source,
                        epoch: work.epoch,
                        through_ms: work.lane_offset_ms + work.end_ms,
                        spans: result.ok(),
                    })
                    .is_err()
            {
                break;
            }
            continue;
        }
        let Command::Analyze(work) = command else {
            unreachable!()
        };
        if unavailable {
            continue;
        }
        let result = match &mut detector {
            Some(detector) => detector.analyze(&work),
            None => Detector::open().and_then(|mut next| {
                let result = next.analyze(&work);
                detector = Some(next);
                result
            }),
        };
        let (profile, recovered) = match result {
            Ok(profile) => profile,
            Err(error) => {
                detector = None;
                unavailable = true;
                let _ = events.send(Event::SpeakerUnavailable { session, error });
                continue;
            }
        };
        if work.session == active.load(Ordering::Acquire)
            && events
                .send(Event::Speaker {
                    session,
                    id: work.id,
                    stage: work.stage,
                    recovered,
                    profile,
                })
                .is_err()
        {
            break;
        }
    }
}

pub(crate) fn dominant_profile(spans: &[SpeechSpan], start: i64, end: i64) -> Option<Profile> {
    let mut totals = HashMap::<&str, (&Profile, i64)>::new();
    for span in spans {
        let covered = span.end_ms.min(end) - span.start_ms.max(start);
        if covered > 0 {
            totals
                .entry(&span.profile.id)
                .or_insert((&span.profile, 0))
                .1 += covered;
        }
    }
    let (profile, covered) = totals.values().max_by_key(|(_, covered)| covered)?;
    let total: i64 = totals.values().map(|(_, covered)| covered).sum();
    // A short clean answer can have a label. A mixed caption needs a clear
    // majority and must include enough identified speech to avoid guessing.
    (*covered >= 240 && *covered * 3 >= end - start && *covered * 5 >= total * 4)
        .then(|| (*profile).clone())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sample {
    Corroborated,
    KnownOnly,
    Brief,
    Full,
}

#[derive(Default)]
struct Voices {
    profiles: Vec<(Profile, Vec<f32>)>,
    random: RandomState,
}

struct Candidate {
    index: usize,
    score: f32,
    margin: f32,
}

impl Candidate {
    fn known(&self) -> Option<usize> {
        (self.score >= MATCH_THRESHOLD && self.margin >= MIN_MARGIN).then_some(self.index)
    }
}

impl Voices {
    fn classify_long(
        &mut self,
        stage: Stage,
        pcm: &[i16],
        first: Vec<f32>,
        last: Vec<f32>,
        extract: impl FnOnce(&[i16]) -> Result<Vec<f32>, String>,
    ) -> Result<Option<Profile>, String> {
        let consistent = similarity(&first, &last) >= MATCH_THRESHOLD;
        let check_middle = stage == Stage::Final && pcm.len() >= PROFILE_WINDOW * 3;
        // Similar endpoints can still identify different known voices. Avoid
        // assigning or learning from their average on either preview or final.
        let check_endpoints = if consistent {
            self.profiles.len() >= 2
        } else {
            check_middle
        };
        if check_endpoints
            && let Some(voice) = self.candidate(&first).known()
            && let Some(other) = self.candidate(&last).known()
        {
            if other != voice {
                return Ok(None);
            }
            if check_middle {
                let start = (pcm.len() - PROFILE_WINDOW) / 2;
                let middle = normalize(extract(&pcm[start..start + PROFILE_WINDOW])?)
                    .and_then(|v| self.candidate(&v).known());
                // Dissimilar endpoints need explicit confirmation. Never learn
                // from a recovered voice or a confirmed switch and return.
                if !consistent {
                    return Ok((middle == Some(voice)).then(|| self.profiles[voice].0.clone()));
                }
                if middle.is_some_and(|p| p != voice) {
                    return Ok(None);
                }
            }
        }
        if !consistent {
            return Ok(None);
        }
        let combined = first.into_iter().zip(last).map(|(a, b)| a + b).collect();
        Ok(normalize(combined).and_then(|v| self.classify(v, Sample::Full)))
    }

    // In a medium-length caption the first four seconds can miss a handoff.
    // A preview can catch an earlier switch if another known profile
    // already competes for the opening. Neither comparison changes profiles.
    fn handoff(
        &mut self,
        first: &[f32],
        pcm: &[i16],
        stage: Stage,
        mut extract: impl FnMut(&[i16]) -> Result<Vec<f32>, String>,
    ) -> Result<bool, String> {
        if self.profiles.len() < 2 || pcm.len() >= PROFILE_WINDOW * 2 {
            return Ok(false);
        }
        let start = match stage {
            Stage::Final if pcm.len() >= 2 * MIN_BRIEF_MS * SAMPLES_PER_MS => pcm.len() / 2,
            Stage::Preview if pcm.len() >= PROFILE_WINDOW => {
                pcm.len() - MIN_UTTERANCE_MS as usize * SAMPLES_PER_MS
            }
            _ => return Ok(false),
        };
        if cfg!(target_arch = "wasm32") && (stage == Stage::Final || start >= PROFILE_WINDOW) {
            return self.disjoint_handoff(first, pcm, start, stage, extract);
        }
        let Some(initial) = self.classify_with_adaptation(first.to_vec(), Sample::KnownOnly, false)
        else {
            return Ok(false);
        };
        if stage == Stage::Preview
            && !self.profiles.iter().any(|(profile, centroid)| {
                *profile != initial && similarity(first, centroid) > NEW_BRIEF_SPEAKER_THRESHOLD
            })
        {
            return Ok(false);
        }
        let tail = &pcm[start..];
        Ok(normalize(extract(tail)?)
            .and_then(|v| self.classify_with_adaptation(v, Sample::KnownOnly, false))
            .is_some_and(|last| last != initial))
    }

    // The first four seconds can already contain both voices. Compare
    // disjoint samples before assigning a single name to a whole caption.
    fn disjoint_handoff(
        &mut self,
        first: &[f32],
        pcm: &[i16],
        start: usize,
        stage: Stage,
        mut extract: impl FnMut(&[i16]) -> Result<Vec<f32>, String>,
    ) -> Result<bool, String> {
        const MIN_CONSISTENCY: f32 = 0.40;
        let Some(tail) = normalize(extract(&pcm[start..])?) else {
            return Ok(false);
        };
        let mut known = |v| self.classify_with_adaptation(v, Sample::KnownOnly, false);
        let initial = known(first.to_vec());
        let last = known(tail.clone());
        if initial.is_some() && last.is_some() && initial != last {
            return Ok(true);
        }
        if stage == Stage::Preview {
            return Ok(similarity(first, &tail) < MIN_CONSISTENCY);
        }
        let Some(head) = normalize(extract(&pcm[..start])?) else {
            return Ok(false);
        };
        if similarity(&head, &tail) < MIN_CONSISTENCY {
            return Ok(true);
        }
        Ok(initial
            .or(last)
            .zip(known(head))
            .is_some_and(|(a, b)| a != b))
    }

    // A brief first appearance can fall between the two enrollment cutoffs.
    // Require independent agreement across the turn and keep the stricter
    // cutoff for the mean similarity to every established voice.
    fn distinct_halves(
        &self,
        whole: &[f32],
        pcm: &[i16],
        mut extract: impl FnMut(&[i16]) -> Result<Vec<f32>, String>,
    ) -> Result<bool, String> {
        if pcm.len() < 3_200 * SAMPLES_PER_MS
            || self.profiles.len() == MAX_PROFILES
            || self
                .profiles
                .iter()
                .any(|(_, v)| similarity(v, whole) > NEW_SPEAKER_THRESHOLD)
        {
            return Ok(false);
        }
        let (start, end) = pcm.split_at(pcm.len() / 2);
        let mut half = |samples: &[i16]| -> Result<Option<Vec<f32>>, String> {
            Ok(normalize(extract(samples)?).filter(|x| {
                self.profiles
                    .iter()
                    .all(|(_, v)| similarity(v, x) <= NEW_SPEAKER_THRESHOLD)
            }))
        };
        let Some(a) = half(start)? else {
            return Ok(false);
        };
        let Some(b) = half(end)? else {
            return Ok(false);
        };
        Ok(similarity(&a, &b) >= MATCH_THRESHOLD
            && self.profiles.iter().all(|(_, v)| {
                (similarity(v, &a) + similarity(v, &b)) / 2.0 <= NEW_BRIEF_SPEAKER_THRESHOLD
            }))
    }

    fn classify(&mut self, embedding: Vec<f32>, sample: Sample) -> Option<Profile> {
        self.classify_with_adaptation(embedding, sample, true)
    }

    fn candidate(&self, embedding: &[f32]) -> Candidate {
        let mut best = (0, -1.0_f32);
        let mut next = -1.0_f32;
        for (index, (_, centroid)) in self.profiles.iter().enumerate() {
            let score = similarity(centroid, embedding);
            if score > best.1 {
                next = best.1;
                best = (index, score);
            } else if score > next {
                next = score;
            }
        }
        Candidate {
            index: best.0,
            score: best.1,
            margin: best.1 - next,
        }
    }

    fn classify_with_adaptation(
        &mut self,
        embedding: Vec<f32>,
        sample: Sample,
        adapt: bool,
    ) -> Option<Profile> {
        let best = self.candidate(&embedding);
        if let Some(index) = best.known() {
            let (profile, centroid) = &mut self.profiles[index];
            if adapt {
                let adapted = centroid
                    .iter()
                    .zip(&embedding)
                    .map(|(previous, new)| previous * 0.85 + new * 0.15)
                    .collect();
                if let Some(adapted) = normalize(adapted) {
                    *centroid = adapted;
                }
            }
            return Some(profile.clone());
        }
        // A clear winner may be identified without updating its centroid.
        if matches!(sample, Sample::Full | Sample::Corroborated)
            && best.score >= CLEAR_MATCH_THRESHOLD
            && best.margin >= CLEAR_MATCH_MARGIN
        {
            return Some(self.profiles[best.index].0.clone());
        }
        let cutoff = match sample {
            Sample::KnownOnly | Sample::Corroborated => return None,
            Sample::Brief => NEW_BRIEF_SPEAKER_THRESHOLD,
            Sample::Full => NEW_SPEAKER_THRESHOLD,
        };
        if best.score > cutoff || self.profiles.len() == MAX_PROFILES {
            return None;
        }
        let profile = self.new_profile();
        self.profiles.push((profile.clone(), embedding));
        Some(profile)
    }

    fn new_profile(&self) -> Profile {
        let id = self.profiles.len() + 1;
        let seed = self.random.hash_one(id) as usize;
        let name_count = ADJECTIVES.len() * SUBJECTS.len();
        for offset in 0..name_count {
            let index = (seed % name_count + offset) % name_count;
            let avatar = index % SUBJECTS.len();
            let color = ((seed >> 16) + offset / SUBJECTS.len()) % 8;
            let name = format!(
                "{} {}",
                ADJECTIVES[index / SUBJECTS.len()],
                SUBJECTS[avatar]
            );
            if self.profiles.iter().all(|(profile, _)| {
                profile.name != name
                    && (profile.avatar as usize != avatar
                        || (id > SUBJECTS.len() && profile.color as usize != color))
            }) {
                return Profile {
                    id: id.to_string(),
                    name,
                    avatar: avatar as u8,
                    color: color as u8,
                };
            }
        }
        unreachable!("profile count is smaller than the name pool")
    }
}

fn normalize(mut vector: Vec<f32>) -> Option<Vec<f32>> {
    let length = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
    if !length.is_finite() || length < 1e-6 {
        return None;
    }
    for value in &mut vector {
        *value /= length;
    }
    Some(vector)
}

fn similarity(left: &[f32], right: &[f32]) -> f32 {
    if left.len() != right.len() {
        return -1.0;
    }
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

#[cfg(test)]
#[path = "tests/speakers.rs"]
mod tests;
