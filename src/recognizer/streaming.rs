//! Streaming policy is independent of the tensor backend. A lane contains
//! exactly one utterance, including its acoustic cache and revision history.
mod guard;

use super::{INPUT_ERROR, RATE, Recognizer, Result, STREAM_ERROR, Transcript};
use guard::Guard;

const FIRST: usize = RATE / 2;
// Live capture cuts at 12 s. Allow the preceding lead-in and the final packet.
const LIMIT: usize = 13 * RATE;
// Short English words and split names can span multiple model tokens.
// Leave more room for context to resolve them. In automatic mode a longer
// rewind also revisits the language marker, increasing script switches.
pub(super) const MAX_DRAFT: usize = 10;
pub(super) fn english_captions() -> bool {
    // The worker is replaced on a profile change. Never change the rewind
    // for the legacy automatic or fixed-English recognition paths.
    static ENGLISH_CAPTIONS: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var_os("CUETHREAD_ENGLISH_CAPTIONS").is_some_and(|v| v == "1")
    });
    *ENGLISH_CAPTIONS
}

pub(super) fn revision(language: Option<&str>, korean: bool) -> usize {
    rewind(language, korean, english_captions())
}

fn rewind(language: Option<&str>, korean: bool, english_captions: bool) -> usize {
    if language == Some("English") {
        MAX_DRAFT
    } else if korean && english_captions {
        12
    } else {
        5
    }
}

pub(super) trait Model {
    type State: Default;

    // Keep a weak language choice separate from the words themselves.
    // A later packet or an independent read may resolve it.
    fn uncertain_language(_state: &Self::State) -> bool {
        false
    }

    /// A single retry of exactly the same decoded PCM, before the next
    /// append. The new prompt must never see prior predictions or text KV.
    fn for_recheck(_previous: Self::State) -> Self::State {
        Self::State::default()
    }

    /// Subsequent calls on the same state receive a strictly longer prefix of
    /// the same audio. A new state must never reuse text or KV from another turn.
    fn decode(
        &mut self,
        state: &mut Self::State,
        samples: &[f32],
        context: &str,
        language: Option<&str>,
        max_tokens: usize,
    ) -> Result<String>;
}

struct Lane<S> {
    state: S,
    audio: Vec<f32>,
    decoded: usize,
    updates: usize,
    interval: usize,
    language: Option<&'static str>,
    context: String,
    text: String,
    stable: String,
    guard: Option<Guard>,
    compound: Option<guard::CompoundHistory>,
    // An unprompted retry cannot keep the previous text or its prompt KV.
    // Check its script but do not allow a second retry.
    validate_script: bool,
}

impl<S: Default> Lane<S> {
    fn new(language: Option<&'static str>, context: &str, protect: bool) -> Self {
        Self {
            state: S::default(),
            audio: Vec::new(),
            decoded: 0,
            updates: 0,
            interval: FIRST,
            language,
            context: context.to_owned(),
            text: String::new(),
            stable: String::new(),
            guard: Guard::new(context, protect, language.is_none()),
            compound: (language == Some("English") && context.is_empty())
                .then(guard::CompoundHistory::default),
            validate_script: false,
        }
    }

    fn decode_to(&mut self, model: &mut impl Model<State = S>, end: usize) -> Result<()> {
        self.text = model.decode(
            &mut self.state,
            &self.audio[..end],
            &self.context,
            self.language,
            256,
        )?;
        self.decoded = end;
        if self.updates >= 2 {
            let stable = stable_prefix(&self.text, self.language);
            if stable.chars().count() >= self.stable.chars().count() {
                stable.clone_into(&mut self.stable);
            }
        }
        self.updates += 1;
        Ok(())
    }

    fn update(&mut self, model: &mut impl Model<State = S>, finish: bool) -> Result<usize> {
        let before = self.updates;
        while self.decoded < self.audio.len() {
            let pending = self.audio.len() - self.decoded;
            if pending < self.interval && !finish {
                break;
            }
            // A final 80 ms input frame can straddle an update boundary.
            // Return one prediction for the whole tail instead of decoding
            // almost the same prefix twice. Keep regular intermediate steps
            // when a larger packet arrives.
            let step = if finish && pending <= self.interval + RATE * 80 / 1_000 {
                pending
            } else {
                pending.min(self.interval)
            };
            // Only a strictly earlier prediction may corroborate the
            // result. A zero-length finish can arrive on its own packet.
            if self.decoded != 0 {
                if let Some(history) = self.guard.as_mut().and_then(|g| g.quantity.as_mut()) {
                    history.observe(&self.text);
                }
                if let Some(history) = self.guard.as_mut().and_then(|g| g.switch_history.as_mut()) {
                    history.observe(&self.text, self.decoded);
                }
                if let Some(compound) = &mut self.compound {
                    compound.observe(&self.text, self.decoded);
                }
            }
            self.decode_to(model, self.decoded + step)?;
        }
        Ok(self.updates - before)
    }
}

pub(super) fn has_hangul(text: &str) -> bool {
    text.chars().any(|c| ('가'..='힣').contains(&c))
}

// Count whole words conservatively here. The actual decoder rewinds BPE
// tokens, and the IPC layer rechecks this prefix against each transcript.
fn stable_prefix<'a>(text: &'a str, language: Option<&str>) -> &'a str {
    let keep_open = revision(language, language != Some("English") && has_hangul(text));
    if text.contains(char::is_whitespace) {
        let mut head = text;
        for _ in 0..keep_open {
            let Some((prefix, _)) = head.rsplit_once(char::is_whitespace) else {
                return "";
            };
            head = prefix.trim_end();
        }
        head
    } else {
        text.char_indices()
            .rev()
            .nth(keep_open - 1)
            .map_or("", |(end, _)| &text[..end])
    }
}

pub(super) struct Streaming<M: Model> {
    model: M,
    lanes: [Option<Lane<M::State>>; 2],
    language: Option<&'static str>,
    warmed: bool,
    later: Option<usize>,
}

impl<M: Model> Streaming<M> {
    pub(super) fn new(model: M, automatic: bool) -> Self {
        let later = match std::env::var("CUETHREAD_EXPERIMENT_ASR_CADENCE").as_deref() {
            Ok("after_first_750ms") => Some(12_000),
            Ok("after_first_1s") => Some(RATE),
            _ => None,
        };
        Self {
            model,
            lanes: [None, None],
            language: (!automatic).then_some(if super::fixed_korean() {
                "Korean"
            } else {
                "English"
            }),
            warmed: false,
            later,
        }
    }
}

impl<M: Model> Recognizer for Streaming<M> {
    fn recognize(&mut self, samples: &[f32]) -> Result<String> {
        self.model
            .decode(&mut M::State::default(), samples, "", self.language, 768)
    }

    fn start(&mut self, channel: usize, context: &str, protect: bool) -> Result<()> {
        if !self.warmed {
            self.model.decode(
                &mut M::State::default(),
                &[0.; FIRST],
                "",
                self.language,
                256,
            )?;
            self.warmed = true;
        }
        self.lanes[channel] = Some(Lane::new(self.language, context, protect));
        Ok(())
    }

    fn discard(&mut self, channel: usize) {
        self.lanes[channel] = None;
    }

    fn append(
        &mut self,
        channel: usize,
        samples: &[f32],
        finish: bool,
        behind: bool,
    ) -> Result<Transcript> {
        let mut lane = self.lanes[channel].take().ok_or(STREAM_ERROR)?;
        if samples.len() + lane.audio.len() > LIMIT {
            return Err(INPUT_ERROR);
        }
        lane.audio.extend_from_slice(samples);
        // Once behind, skip optional audio checks for the entire turn.
        if behind {
            lane.compound = None;
            if let Some(guard) = &mut lane.guard {
                guard.switch_history = None;
                guard.quantity = None;
            }
        }
        let mut chunks = lane.update(&mut self.model, finish)?;
        let mut withhold = false;
        let mut uncertain = lane.language.is_none() && M::uncertain_language(&lane.state);
        if finish
            && let Some(compound) = lane.compound.take()
            && let Some(recovered) =
                compound.confirm(&mut self.model, &lane.audio, &lane.text, &mut chunks)
        {
            lane.text = recovered;
        }
        if let Some(guard) = &mut lane.guard {
            let korean = guard.wrong_script(&lane.text, lane.decoded);
            let (copied, isolated) = guard.hint_match(&lane.text);
            if korean && !finish && lane.text.matches(char::is_alphabetic).take(3).count() < 3 {
                // Let the next packet resolve a short sound before forcing
                // Korean. An empty final flush must still check this audio.
                withhold = true;
            } else if korean || copied || (finish && isolated) {
                // Recompute the decoded prefix in one pass. Replaying every
                // earlier half-second would stall the other audio input.
                let language = if korean {
                    Some("Korean")
                } else {
                    self.language
                };
                let mut fresh = Lane::new(language, "", false);
                // The turn started with a hint or another script. Do not
                // enable optional checks again on the unprompted retry.
                fresh.guard = None;
                fresh.compound = None;
                fresh.validate_script = self.language.is_none();
                fresh.interval = lane.interval;
                fresh.audio = lane.audio;
                fresh.state = M::for_recheck(lane.state);
                fresh.decode_to(&mut self.model, lane.decoded)?;
                lane = fresh;
                uncertain = false;
                chunks += 1;
            } else if finish {
                drop(std::mem::take(&mut lane.state));
                if let Some(recovered) = guard.switch_history.as_ref().and_then(|h| {
                    h.short_reply(
                        &mut self.model,
                        &lane.audio,
                        &lane.text,
                        uncertain,
                        &mut chunks,
                    )
                }) {
                    lane.text = recovered;
                    uncertain = false;
                } else if let Some(recovered) = guard
                    .quantity
                    .as_ref()
                    .and_then(|q| q.recover(&mut self.model, &lane.audio, &lane.text, &mut chunks))
                {
                    lane.text = recovered;
                } else if let Some(recovered) =
                    guard.recover_switch(&mut self.model, &lane.audio, &lane.text, &mut chunks)
                {
                    lane.text = recovered;
                }
            } else {
                withhold = isolated;
            }
        }
        if lane.validate_script
            && (crate::translation::foreign_script(&lane.text)
                || (lane.language.is_some() && lane.text.trim().is_empty()))
        {
            // A forced retry can also fail. Do not publish it or keep
            // conditioning later audio on the wrong language. The next
            // update gets a fresh automatic decode of the full prefix.
            lane.text.clear();
            lane.stable.clear();
            lane.language = None;
            lane.state = M::State::default();
            lane.updates = 0;
        }
        if !finish
            && lane.updates >= 3
            && lane.text.split_whitespace().nth(3).is_some()
            && let Some(interval) = self.later.or(behind.then_some(RATE))
        {
            lane.interval = lane.interval.max(interval);
        }
        if !finish && lane.decoded < 3 * FIRST && uncertain {
            withhold = true;
            lane.stable.clear();
        }
        let result = Transcript {
            // An empty flush already returns the cached hypothesis. If
            // the last actual prediction was blank, withdraw older drafts.
            rejected: finish && lane.text.trim().is_empty(),
            uncertain_language: finish && uncertain && lane.decoded <= 3 * FIRST,
            text: if withhold {
                String::new()
            } else {
                lane.text.clone()
            },
            stable: if withhold {
                String::new()
            } else {
                lane.stable.clone()
            },
            chunks,
            pending: lane.audio.len() - lane.decoded,
            windowed: false,
        };
        if !finish {
            self.lanes[channel] = Some(lane);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
