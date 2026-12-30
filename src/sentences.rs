use std::collections::VecDeque;
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
type Instant = Duration;

const COMPLEMENT_WAIT: Duration = Duration::from_millis(1_800);
const MAX_COMPLEMENT_GAP_MS: i64 = 1_800;
const MAX_HISTORY: usize = 128;
const MAX_PARTS: usize = 16;
const LONG_TURN_MS: i64 = 8_000;
const JOINED_CLAUSE_MS: i64 = 12_000;

/// Closing a row on input loss preserves the last words locally. Only
/// an actual ASR confirmation authorizes the consented external route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finality {
    Draft,
    Confirmed,
    LocalOnly,
}

impl Finality {
    pub fn from_asr(confirmed: bool) -> Self {
        if confirmed {
            Self::Confirmed
        } else {
            Self::Draft
        }
    }

    pub fn is_final(self) -> bool {
        self != Self::Draft
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub id: u64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub finality: Finality,
    pub text: String,
}

pub(crate) struct Withdrawal {
    pub id: u64,
    pub replacement: Option<Piece>,
}

/// Joins a narrowly recognized unfinished phrase to a nearby complement.
/// This is a bounded grammar heuristic; timestamps alone never authorize a join.
#[derive(Default)]
pub struct SentenceAssembler {
    pub(crate) english_target: bool,
    pending: Option<Sentence>,
    history: VecDeque<Sentence>,
}

struct Sentence {
    english_target: bool,
    id: u64,
    parts: Vec<Piece>,
    deadline: Instant,
    published: Option<(String, Finality)>,
    preview_invalidated: bool,
    repeated_draft: bool,
}

// A particle may also be part of an ordinary word. Require the expected
// Hangul final consonant (jongseong) and a tightly adjacent continuation.
fn korean_particle(word: &str) -> bool {
    let mut chars = word.chars().rev();
    let (Some(particle), Some(stem @ '가'..='힣')) = (chars.next(), chars.next()) else {
        return false;
    };
    let consonant = !(stem as u32 - '가' as u32).is_multiple_of(28);
    match particle {
        '은' | '을' => consonant,
        '는' | '를' => !consonant,
        // Short forms include ordinary nouns (결과) and commands (나와).
        '과' => consonant && chars.next().is_some(),
        '와' => !consonant && chars.next().is_some(),
        _ => false,
    }
}

// A pause before a Korean negative auxiliary can reverse an entire request.
// Only wait on explicit dependencies, never on a generic polite ending.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KoreanTail {
    Negative,
    Connective,
    Nominal,
}

pub(crate) fn korean_ending(text: &str) -> bool {
    [
        "니다",
        "세요",
        "아요",
        "어요",
        "죠",
        "군요",
        "거든요",
        "예요",
        "돼요",
        "나요",
        "까요",
        "습니까",
    ]
    .iter()
    .any(|ending| text.ends_with(ending))
}

// An unpunctuated ending can grow into a connective ("합니다만") or
// be immediately withdrawn. Check even when the new tail stays hidden.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn retracted_predicate(prefix: &str, text: &str) -> bool {
    korean_ending(prefix) && !retains_korean_clause(prefix, text)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn retains_korean_clause(prefix: &str, text: &str) -> bool {
    text.strip_prefix(prefix).is_some_and(|tail| {
        let next = tail.trim_start_matches([' ', '.', '?', '!']);
        (tail.is_empty() || next.len() < tail.len())
            && !["아니", "아뇨", "정정", "취소", "다시 말"]
                .iter()
                .any(|marker| next.starts_with(marker))
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn korean_pause_candidate(text: &str) -> bool {
    let body = text.trim_end_matches(['.', '!', '?']);
    let last = body.split_whitespace().next_back().unwrap_or_default();
    body.split_whitespace().nth(2).is_some()
        && body.chars().all(|c| ('가'..='힣').contains(&c) || c == ' ')
        && korean_tail(body).is_none()
        && !["지", " 안", " 못", " 않", " 전에", " 아니", " 말"]
            .iter()
            .any(|tail| body.ends_with(tail))
        && !last
            .chars()
            .all(|c| "영공일이삼사오육칠팔구십백천만억조점한두세네열".contains(c))
        && crate::translation::display_source(body).is_none()
}

fn korean_tail(text: &str) -> Option<KoreanTail> {
    let text = text.trim_end_matches(['.', ',', '…', ' ']);
    let last = text.split_whitespace().next_back()?;
    if ["하지", "되지는", "하지는", "하지도", "되지", "하지를"]
        .iter()
        .any(|s| last.ends_with(s))
    {
        return Some(KoreanTail::Negative);
    }
    if [
        "아니라",
        "아니고",
        "아니면",
        "때문에",
        "하면",
        "한다면",
        "된다면",
        "하려면",
    ]
    .iter()
    .any(|s| last.ends_with(s))
    {
        return Some(KoreanTail::Connective);
    }
    (!has_internal_boundary(text) && (last == "및" || korean_particle(last)))
        .then_some(KoreanTail::Nominal)
}

// A short Korean action after a topic can still become a prohibition.
// Keep the topic until Whisper supplies the predicate or completes the turn.
#[cfg(target_arch = "wasm32")]
pub(crate) fn pending_korean_predicate(text: &str) -> Option<&str> {
    let body = text.trim_end_matches(['.', ',', '…', ' ']);
    let (topic, verb) = body.rsplit_once(' ')?;
    if !topic.ends_with(['은', '는', '이', '가', '을', '를']) {
        return None;
    }
    let short = verb.chars().count() <= 2
        && verb.chars().all(|c| ('가'..='힣').contains(&c))
        && !verb.ends_with(['다', '요', '죠', '어', '아', '지']);
    (short || korean_tail(body) == Some(KoreanTail::Negative)).then_some(topic)
}

// Whisper often omits punctuation on a complete introductory clause. The
// condition itself can be translated while its consequence is still pending.
#[cfg(target_arch = "wasm32")]
fn introductory_clause(text: &str) -> bool {
    let body = text.trim_end_matches(['.', ',', ' ']);
    (body.ends_with("기 때문에") && body.split_whitespace().nth(2).is_some())
        || (["한다면", "된다면", "하려면"]
            .iter()
            .any(|suffix| body.ends_with(suffix))
            && body
                .chars()
                .filter(|c| ('가'..='힣').contains(c))
                .nth(4)
                .is_some())
}

// A first syllable in a draft may still grow into a new sentence
// ("마지막으로", "말씀"). Join only a recognizable negative auxiliary.
fn negative_auxiliary(next: &Piece) -> bool {
    let first = next
        .text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches(['.', ',', '?', '!']);
    if first == "마" || first == "못" {
        return next.finality.is_final();
    }
    first.starts_with("않")
        || [
            "마세요",
            "마십시오",
            "마시",
            "마셔",
            "마라",
            "마요",
            "말고",
            "말아",
            "말자",
            "말지",
            "말았",
            "맙시다",
            "못하",
            "못한",
            "못합",
            "못했",
            "못해",
            "못할",
        ]
        .iter()
        .any(|word| first.starts_with(word))
}

impl Sentence {
    fn unfinished(&self, text: &str) -> bool {
        if self.english_target && !crate::translation::latin_only(text) {
            return korean_tail(text).is_some();
        }
        unfinished(text)
    }

    fn text(&self) -> String {
        let mut text = String::new();
        for part in &self.parts {
            if !text.is_empty() {
                // ASR may put a period on a grammatically unfinished final.
                if self.unfinished(&text) {
                    text = text
                        .trim_end_matches(['.', '?', '!', ',', ';', ':'])
                        .to_string();
                }
                text.push(' ');
            }
            text.push_str(part.text.trim());
        }
        text
    }

    fn end_ms(&self) -> i64 {
        self.parts.iter().map(|part| part.end_ms).max().unwrap_or(0)
    }

    fn all_final(&self) -> bool {
        self.parts
            .iter()
            .all(|part| part.finality == Finality::Confirmed)
    }

    // A series of pauses after "and" or "or" can otherwise keep replacing
    // the same long caption. Close only between confirmed ASR windows.
    // Leave incomplete names, counts and qualifications for their complements.
    fn ends_long_clause(&self) -> bool {
        self.parts.len() >= 2
            && self.end_ms().saturating_sub(self.parts[0].start_ms) >= JOINED_CLAUSE_MS
            && self.all_final()
            && self.parts.last().is_some_and(|last| {
                (self.english_target && korean_tail(&last.text) == Some(KoreanTail::Nominal))
                    || matches!(
                        words(&last.text).last().map(String::as_str),
                        Some("and" | "or" | "but")
                    )
            })
    }

    fn publish(&mut self, force_final: bool) -> Option<Piece> {
        let mut text = self.text();
        let incomplete = self.unfinished(&text);
        if incomplete && !force_final {
            if let Some((last, _)) = &self.published {
                // Keep the display stable as a sentence grows. A correction
                // to already visible words must also cancel their queued work.
                let body = last.trim_end_matches(['.', '?', '!', ',', ';', ':']);
                self.preview_invalidated |= !text.strip_prefix(body).is_some_and(|rest| {
                    rest.is_empty() || rest.starts_with([' ', '.', '?', '!', ',', ';', ':'])
                });
                #[cfg(not(target_arch = "wasm32"))]
                if self.english_target && retracted_predicate(last, &text) {
                    self.preview_invalidated = true;
                }
                return None;
            }
            if self.all_final() {
                return None;
            }
            #[cfg(not(target_arch = "wasm32"))]
            let clause = self.english_target
                && text.split_whitespace().nth(3).is_some()
                && text.ends_with("기 때문에.");
            #[cfg(target_arch = "wasm32")]
            let clause = self.english_target && introductory_clause(&text);
            if !clause {
                let preview = opening_preview(&text).filter(|head| head.contains(' '))?;
                text.truncate(preview.len());
            }
        }
        let finality = if self.all_final() {
            Finality::Confirmed
        } else if force_final {
            Finality::LocalOnly
        } else {
            Finality::Draft
        };
        if finality.is_final() && !incomplete {
            let (body, closing) = sentence_ending(&text);
            if !body.ends_with(['!', '…']) && direct_question(&text) {
                text = with_question_mark(&text);
            } else if !body.ends_with(['.', '?', '!', '…', '？']) {
                text = format!("{body}.{closing}");
            }
        }
        if !self.preview_invalidated
            && self
                .published
                .as_ref()
                .is_some_and(|(last, state)| *state == finality && *last == text)
        {
            return None;
        }
        self.preview_invalidated = false;
        self.published = Some((text.clone(), finality));
        Some(Piece {
            id: self.id,
            start_ms: self
                .parts
                .iter()
                .map(|part| part.start_ms)
                .min()
                .unwrap_or(0),
            end_ms: self.end_ms(),
            finality,
            text,
        })
    }

    fn update(&mut self, piece: Piece, now: Instant) -> bool {
        let Some(previous) = self.parts.iter_mut().find(|part| part.id == piece.id) else {
            return false;
        };
        if piece.end_ms < previous.end_ms
            || (previous.finality.is_final() && !piece.finality.is_final())
            || (previous.finality.is_final()
                && piece.end_ms == previous.end_ms
                && (words(&piece.text) != words(&previous.text)
                    || (has_question_ending(&previous.text) && !has_question_ending(&piece.text))))
        {
            return false;
        }
        // A later final can correct only punctuation (notably '.' to '?').
        let changed = piece.text != previous.text || piece.finality != previous.finality;
        if !changed {
            // Forward one agreement on a later decode to the local preview
            // queue. It is still the same draft, with the same deadline.
            let agrees = !cfg!(target_arch = "wasm32")
                && self.english_target
                && !self.repeated_draft
                && !piece.finality.is_final()
                && piece.end_ms > previous.end_ms
                && korean_ending(&piece.text)
                && self
                    .published
                    .as_ref()
                    .is_some_and(|(text, _)| text == &piece.text);
            previous.end_ms = piece.end_ms;
            if agrees {
                self.repeated_draft = true;
                self.published = None;
                return true;
            }
            return false;
        }
        self.repeated_draft = false;
        *previous = piece;
        self.deadline = now + COMPLEMENT_WAIT;
        true
    }

    fn accepts_complement(&self, next: &Piece, now: Instant) -> bool {
        let text = self.text();
        let gap = next.start_ms.saturating_sub(self.end_ms());
        // Joining a long multi-sentence turn to the next stream can hide
        // a speaker change and delay the final caption by another full window.
        let long_turn =
            self.end_ms() - self.parts[0].start_ms >= LONG_TURN_MS && has_internal_boundary(&text);
        !long_turn
            && now < self.deadline
            && (-200..=MAX_COMPLEMENT_GAP_MS).contains(&gap)
            && self.parts.len() < MAX_PARTS
            && text.len() + next.text.len() < 4_096
            && self.unfinished(&text)
            && if self.english_target
                && let Some(tail) = korean_tail(&text)
            {
                match tail {
                    KoreanTail::Negative => negative_auxiliary(next),
                    _ => {
                        let next = next.text.trim_start();
                        let first = next
                            .split_whitespace()
                            .next()
                            .unwrap_or_default()
                            .trim_end_matches(['.', ',', '?', '!', '…']);
                        (tail != KoreanTail::Nominal
                            || (gap <= 500
                                && self.end_ms() - self.parts[0].start_ms < JOINED_CLAUSE_MS))
                            && next.starts_with(|c| ('가'..='힣').contains(&c))
                            && !matches!(
                                first,
                                "네" | "예" | "아니요" | "아뇨" | "감사합니다" | "안녕하세요"
                            )
                    }
                }
            } else {
                !turn_restart(&text, &next.text, gap) && plausible_complement(&next.text)
            }
    }
}

impl SentenceAssembler {
    pub(crate) fn invalidated_preview(&self) -> Option<u64> {
        self.pending
            .as_ref()
            .filter(|s| s.preview_invalidated)
            .map(|s| s.id)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn pending_text(&self) -> String {
        self.pending
            .as_ref()
            .map(Sentence::text)
            .unwrap_or_default()
    }

    /// A joined draft keeps the first piece's ID. A pause in the last piece
    /// should only release a preview that actually includes that piece.
    pub(crate) fn preview_id(&self, id: u64) -> Option<u64> {
        let sentence = self.pending.as_ref()?;
        let tail = sentence.parts.last()?;
        let (text, Finality::Draft) = sentence.published.as_ref()? else {
            return None;
        };
        (!sentence.preview_invalidated
            && tail.id == id
            && !tail.finality.is_final()
            && text.ends_with(&tail.text))
        .then_some(sentence.id)
    }

    /// The recognizer can retract only its current draft. A complement may
    /// already be visible under an earlier, independently confirmed part's ID.
    pub(crate) fn withdraw(&mut self, id: u64) -> Option<Withdrawal> {
        let sentence = self.pending.as_mut()?;
        let tail = sentence.parts.last()?;
        if tail.id != id || tail.finality.is_final() {
            return None;
        }
        let id = sentence.id;
        sentence.parts.pop();
        sentence.published = None;
        let replacement = if sentence.parts.is_empty() {
            self.pending = None;
            None
        } else if sentence.all_final() {
            self.flush()
        } else {
            sentence.publish(false)
        };
        Some(Withdrawal { id, replacement })
    }

    pub fn push(&mut self, mut piece: Piece, now: Instant) -> Vec<Piece> {
        let mut output = Vec::new();
        if piece.text.trim().is_empty() || piece.start_ms < 0 || piece.end_ms < piece.start_ms {
            return output;
        }
        piece.text = piece.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(expired) = self.flush_due(now) {
            output.push(expired);
        }

        // Keep every constituent ID associated with its original outer sentence.
        // A late partial cannot reopen a final or create a second name-only bubble.
        if let Some(sentence) = self
            .history
            .iter_mut()
            .find(|sentence| sentence.parts.iter().any(|part| part.id == piece.id))
        {
            if piece.finality.is_final()
                && sentence.update(piece, now)
                && let Some(corrected) = sentence.publish(true)
            {
                output.push(corrected);
            }
            return output;
        }
        if let Some(sentence) = self.pending.as_mut()
            && sentence.parts.iter().any(|part| part.id == piece.id)
        {
            if sentence.update(piece, now) {
                self.publish_ready(&mut output);
            }
            return output;
        }

        // Do not flush or join a pending negative on an ambiguous first
        // syllable. A longer draft or final will decide before the deadline.
        if !piece.finality.is_final()
            && matches!(
                piece.text.trim_end_matches(['.', ',', '…']),
                "마" | "말" | "못" | "맙"
            )
            && self.pending.as_ref().is_some_and(|s| {
                s.english_target
                    && s.all_final()
                    && korean_tail(&s.text()) == Some(KoreanTail::Negative)
                    && (-200..=MAX_COMPLEMENT_GAP_MS).contains(&(piece.start_ms - s.end_ms()))
            })
        {
            return output;
        }
        let joins = self
            .pending
            .as_ref()
            .is_some_and(|sentence| sentence.accepts_complement(&piece, now));
        if !joins && let Some(previous) = self.flush() {
            output.push(previous);
        }
        if joins {
            let sentence = self.pending.as_mut().unwrap();
            sentence.parts.push(piece);
            sentence.deadline = now + COMPLEMENT_WAIT;
        } else {
            self.pending = Some(Sentence {
                english_target: self.english_target,
                id: piece.id,
                parts: vec![piece],
                deadline: now + COMPLEMENT_WAIT,
                published: None,
                preview_invalidated: false,
                repeated_draft: false,
            });
        }
        self.publish_ready(&mut output);
        output
    }

    pub fn flush_due(&mut self, now: Instant) -> Option<Piece> {
        if self
            .pending
            .as_ref()
            // This timeout waits for a complement after ASR finishes. A stable
            // preview can span multiple updates without any new words.
            .is_some_and(|sentence| now >= sentence.deadline && sentence.all_final())
        {
            self.flush()
        } else {
            None
        }
    }

    /// Commit any remaining phrase when capture stops, even if its tail is incomplete.
    pub fn flush(&mut self) -> Option<Piece> {
        let mut sentence = self.pending.take()?;
        let output = sentence.publish(true);
        self.remember(sentence);
        output
    }

    fn publish_ready(&mut self, output: &mut Vec<Piece>) {
        let Some(sentence) = self.pending.as_mut() else {
            return;
        };
        let Some(piece) = sentence.publish(sentence.ends_long_clause()) else {
            return;
        };
        let complete = piece.finality.is_final();
        output.push(piece);
        if complete {
            let sentence = self.pending.take().unwrap();
            self.remember(sentence);
        }
    }

    fn remember(&mut self, sentence: Sentence) {
        self.history.push_back(sentence);
        if self.history.len() > MAX_HISTORY {
            self.history.pop_front();
        }
    }
}

pub(crate) fn complete_clause(text: &str) -> &str {
    text.char_indices()
        .rfind(|(index, ch)| {
            matches!(ch, '.' | '?' | '!' | ',' | ';' | ':')
                && text[index + ch.len_utf8()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        })
        .map(|(index, ch)| &text[..index + ch.len_utf8()])
        .filter(|clause| {
            clause.split_whitespace().count()
                >= if clause.ends_with(['.', '?', '!']) {
                    3
                } else {
                    4
                }
        })
        .unwrap_or("")
}

fn sentence_ending(text: &str) -> (&str, &str) {
    let text = text.trim_end();
    let body = text.trim_end_matches(['"', '\'', '”', '’', '»', ')', ']', '}', '」', '』', '】']);
    (body, &text[body.len()..])
}

pub fn has_question_ending(text: &str) -> bool {
    let (body, _) = sentence_ending(text);
    body.chars()
        .rev()
        .take_while(|ch| matches!(ch, '.' | '?' | '!' | '…' | '？'))
        .any(|ch| matches!(ch, '?' | '？'))
}

/// Keep quotes and expressive punctuation while supplying a missing question mark.
pub fn with_question_mark(text: &str) -> String {
    if text.trim().is_empty() || has_question_ending(text) {
        return text.to_string();
    }
    let (body, closing) = sentence_ending(text);
    let body = if !body.ends_with("..")
        && let Some(last) = body
            .chars()
            .next_back()
            .filter(|ch| matches!(ch, '.' | '。' | '．'))
    {
        &body[..body.len() - last.len_utf8()]
    } else {
        body
    };
    format!("{body}?{closing}")
}

pub(crate) fn auxiliary(word: &str) -> bool {
    matches!(
        word,
        "am" | "is"
            | "are"
            | "was"
            | "were"
            | "do"
            | "does"
            | "did"
            | "have"
            | "has"
            | "had"
            | "can"
            | "could"
            | "will"
            | "would"
            | "shall"
            | "should"
            | "may"
            | "might"
            | "must"
            | "cannot"
            | "isn't"
            | "aren't"
            | "wasn't"
            | "weren't"
            | "don't"
            | "doesn't"
            | "didn't"
            | "haven't"
            | "hasn't"
            | "hadn't"
            | "can't"
            | "couldn't"
            | "won't"
            | "wouldn't"
            | "shouldn't"
            | "mustn't"
    )
}

fn question_subject(word: &str) -> bool {
    matches!(
        word,
        "i" | "you"
            | "he"
            | "she"
            | "it"
            | "we"
            | "they"
            | "this"
            | "that"
            | "these"
            | "those"
            | "there"
    )
}

fn question_verb(word: &str) -> bool {
    (finite_verb(word) && !auxiliary(word))
        || matches!(
            word,
            "happen"
                | "happens"
                | "happened"
                | "know"
                | "knows"
                | "want"
                | "wants"
                | "need"
                | "needs"
                | "mean"
                | "means"
                | "help"
                | "find"
                | "get"
                | "take"
                | "make"
                | "use"
                | "see"
                | "hear"
                | "tell"
                | "explain"
                | "show"
                | "check"
                | "send"
                | "try"
                | "run"
                | "finish"
                | "call"
                | "approve"
                | "read"
                | "write"
                | "open"
                | "close"
                | "cost"
                | "costs"
                | "change"
                | "improve"
                | "be"
        )
}

fn question_predicate(word: &str) -> bool {
    question_verb(word)
        || matches!(
            word,
            "ready"
                | "available"
                | "possible"
                | "correct"
                | "sure"
                | "okay"
                | "ok"
                | "better"
                | "best"
                | "wrong"
                | "right"
                | "different"
                | "same"
                | "enough"
                | "tomorrow"
                | "today"
                | "here"
                | "there"
        )
        || word.ends_with("ing")
}

/// Infer only clear direct English questions, after the utterance is finalized.
/// Pronoun-first WH clauses and intonation-only questions remain untouched.
fn direct_question(text: &str) -> bool {
    if has_question_ending(text) {
        return true;
    }
    let (body, _) = sentence_ending(text);
    if body.ends_with(['!', '…']) || body.ends_with("..") {
        return false;
    }
    let body = body.trim_end_matches('.');
    // A recognition window can contain several sentences. Only its final clause
    // can authorize changing the final punctuation, never an earlier question.
    let tail = body
        .rmatch_indices(['.', '?', '!'])
        .find(|(index, ch)| body[index + ch.len()..].starts_with(char::is_whitespace))
        .map_or(body, |(index, ch)| &body[index + ch.len()..]);
    let tokens = words(tail);
    let Some(last) = tokens.last().map(String::as_str) else {
        return false;
    };
    let wh_object = matches!(
        tokens.first().map(String::as_str),
        Some("what" | "who" | "which")
    );
    let stranded_complement = wh_object
        && tokens.len() >= 4
        && auxiliary(&tokens[1])
        && question_subject(&tokens[2])
        && (matches!(last, "do" | "have")
            || (matches!(
                last,
                "to" | "for" | "with" | "about" | "at" | "from" | "of" | "in" | "on"
            ) && tokens[3..tokens.len() - 1]
                .iter()
                .any(|word| question_predicate(word))));
    if tokens.len() < 2
        || (needs_complement(tail) && !stranded_complement)
        || matches!(last, "what" | "where" | "why" | "how" | "not")
        || (last.len() == 1 && last != "i" && !last.starts_with(|ch: char| ch.is_ascii_digit()))
        || tokens.iter().any(|word| word.contains(['<', '>', '|']))
    {
        return false;
    }
    let first = tokens[0].as_str();
    let second = tokens[1].as_str();
    // A negative auxiliary plus pronoun is a strong question tag even when ASR
    // misses its comma. Bare 'right' needs the comma to avoid 'it works right'.
    if tokens.len() >= 4 {
        let tag = &tokens[tokens.len() - 2..];
        if auxiliary(&tag[0])
            && question_subject(&tag[1])
            && (tag[0].ends_with("n't") || tail.contains(','))
        {
            return true;
        }
    }
    if tokens.len() >= 3 && matches!(last, "right" | "correct") && tail.rsplit_once(',').is_some_and(|(_, tag)| {
        matches!(words(tag).as_slice(), [word] if matches!(word.as_str(), "right" | "correct"))
    }) {
        return true;
    }
    if auxiliary(first) {
        if question_subject(second) {
            return tokens.len() >= 3;
        }
        if second == "not" {
            return false;
        }
        if matches!(
            first,
            "am" | "is" | "are" | "was" | "were" | "isn't" | "aren't" | "wasn't" | "weren't"
        ) {
            if matches!(
                second,
                "the" | "a" | "an" | "my" | "your" | "his" | "her" | "our" | "their"
            ) {
                let mut noun = 2;
                while tokens.get(noun).is_some_and(|word| {
                    matches!(
                        word.as_str(),
                        "new"
                            | "old"
                            | "next"
                            | "other"
                            | "first"
                            | "last"
                            | "big"
                            | "small"
                            | "very"
                    )
                }) {
                    noun += 1;
                }
                return noun + 1 < tokens.len();
            }
            return tokens.iter().skip(2).any(|word| question_predicate(word))
                || (matches!(tokens.get(2).map(String::as_str), Some("a" | "an"))
                    && tokens.len() >= 4);
        }
        // 'Do the dishes' and 'Have fun' are commands, not inverted questions.
        // A noun subject needs an identifiable predicate; have-commands remain
        // ambiguous without a pronoun ('Have the forms printed').
        return !matches!(first, "have" | "has" | "had")
            && if matches!(
                first,
                "do" | "does" | "did" | "don't" | "doesn't" | "didn't"
            ) {
                (matches!(
                    second,
                    "the" | "a" | "an" | "my" | "your" | "his" | "her" | "our" | "their"
                ) && tokens.get(3).is_some_and(|word| question_verb(word)))
                    || (tail
                        .split_whitespace()
                        .nth(1)
                        .is_some_and(|word| word.starts_with(char::is_uppercase))
                        && tokens.get(2).is_some_and(|word| question_verb(word)))
            } else {
                tokens.iter().skip(2).any(|word| question_verb(word))
            };
    }
    if !matches!(
        first,
        "who" | "what" | "which" | "where" | "when" | "why" | "how" | "whose"
    ) {
        return false;
    }
    // 'What we want ... is ...', 'How you do it ...', and 'What the model is
    // doing ...' are embedded/free-relative clauses, without question inversion.
    if question_subject(second)
        || matches!(
            second,
            "a" | "an" | "the" | "my" | "your" | "his" | "her" | "our" | "their"
        )
    {
        return false;
    }
    let Some(index) = tokens.iter().take(7).position(|word| auxiliary(word)) else {
        // WH subject questions have no inversion: 'Who knows the answer'.
        return matches!(first, "who" | "what")
            && question_verb(second)
            && !tokens.iter().skip(2).any(|word| auxiliary(word));
    };
    if index == 0
        || index + 1 == tokens.len()
        || tokens[1..index]
            .iter()
            .any(|word| question_subject(word) || finite_verb(word))
    {
        return false;
    }
    let after = tokens[index + 1].as_str();
    if question_subject(after) {
        return index + 2 < tokens.len()
            || matches!(tokens[index].as_str(), "am" | "is" | "are" | "was" | "were");
    }
    if matches!(
        after,
        "a" | "an" | "the" | "my" | "your" | "his" | "her" | "our" | "their"
    ) {
        return index + 2 < tokens.len() && !tokens[index + 1..].iter().any(|word| auxiliary(word));
    }
    // Subject WH questions such as 'What is happening' / 'Which model is better'.
    // A later copula instead indicates 'What is needed is ...'.
    matches!(tokens[index].as_str(), "is" | "are" | "was" | "were")
        && tokens[index + 1..]
            .iter()
            .any(|word| question_predicate(word))
        && !tokens[index + 1..].iter().any(|word| auxiliary(word))
}

fn has_internal_boundary(text: &str) -> bool {
    text.split_whitespace()
        .rev()
        .skip(1)
        .any(|word| word.ends_with(['.', '!', '?']))
}

pub(crate) fn single_complete_sentence(text: &str) -> bool {
    text.ends_with(['.', '?', '!']) && !has_internal_boundary(text) && !unfinished(text)
}

fn unfinished(text: &str) -> bool {
    needs_complement(text) && !direct_question(text)
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|word| {
            word.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '\'')
                .to_lowercase()
                .replace('’', "'")
        })
        .filter(|word| !word.is_empty())
        .collect()
}

// A streaming final can split "have a ton" from the following "of …".
// Keep explicit measurements such as "weighs a ton" on the normal path.
fn quantity_tail(tokens: &[String]) -> bool {
    matches!(tokens, [.., verb, article, noun]
        if matches!(verb.as_str(), "have" | "has" | "had" | "got")
            && article == "a" && noun == "ton")
}

// A repeated "no matter … and no matter" introduces another condition.
// Standalone "No matter." can be a complete reply.
fn parallel_condition(tokens: &[String]) -> bool {
    matches!(tokens, [prefix @ .., join, no, matter]
        if join == "and" && no == "no" && matter == "matter"
            && prefix.windows(2).any(|pair| pair == ["no", "matter"]))
}

// A run of partials can all end just before a noun. Show one useful
// prefix, leaving the actual pieces untouched for the join and final result.
// Never drop a qualifier such as "unless", "without", "must" or "might".
pub(crate) fn opening_preview(mut text: &str) -> Option<&str> {
    for _ in 0..2 {
        let (head, tail) = text.rsplit_once(' ')?;
        if !preview_tail(&tail.trim_end_matches(['.', ',']).to_ascii_lowercase()) {
            return None;
        }
        if !unfinished(head) {
            return Some(head);
        }
        text = head;
    }
    None
}

fn preview_tail(word: &str) -> bool {
    matches!(
        word,
        "a" | "an"
            | "the"
            | "my"
            | "your"
            | "our"
            | "their"
            | "his"
            | "her"
            | "at"
            | "by"
            | "from"
            | "in"
            | "on"
            | "to"
            | "with"
            | "into"
            | "of"
            | "for"
            | "and"
            | "or"
            | "that"
    )
}

fn needs_complement(text: &str) -> bool {
    if has_question_ending(text) {
        return false;
    }
    let tokens = words(text);
    let Some(last) = tokens.last().map(String::as_str) else {
        return true;
    };
    preview_tail(last)
        || matches!(
            last,
            "without"
                | "onto"
                | "about"
                | "than"
                | "as"
                | "between"
                | "because"
                | "whose"
                | "who"
                | "which"
                | "but"
                | "if"
                | "unless"
                | "although"
                | "while"
                | "when"
                | "whether"
                | "am"
                | "is"
                | "are"
                | "was"
                | "were"
                | "be"
                | "been"
                | "being"
                | "do"
                | "does"
                | "did"
                | "can"
                | "could"
                | "will"
                | "would"
                | "shall"
                | "should"
                | "may"
                | "might"
                | "must"
                | "have"
                | "has"
                | "had"
        )
        || quantity_tail(&tokens)
        || parallel_condition(&tokens)
        || (tokens.len() == 2
            && last == "name"
            && matches!(
                tokens[0].as_str(),
                "my" | "your" | "his" | "her" | "our" | "their"
            ))
}

fn finite_verb(word: &str) -> bool {
    matches!(
        word,
        "am" | "is"
            | "are"
            | "was"
            | "were"
            | "do"
            | "does"
            | "did"
            | "have"
            | "has"
            | "had"
            | "can"
            | "could"
            | "will"
            | "would"
            | "should"
            | "must"
            | "may"
            | "might"
            | "agree"
            | "know"
            | "like"
            | "love"
            | "want"
            | "need"
            | "think"
            | "feel"
            | "go"
            | "goes"
            | "say"
            | "says"
            | "work"
            | "works"
            | "live"
            | "lives"
            | "start"
            | "starts"
            | "end"
            | "ends"
            | "arrived"
            | "left"
            | "went"
            | "said"
            | "seems"
            | "looks"
            | "sounds"
    ) || word.ends_with("n't")
        || word.ends_with("ed")
}

// Initial ASR drafts are volatile. An isolated "yeah" can become a different
// word, so only treat it as a handoff after a pause and a trailing conjunction.
fn turn_restart(previous: &str, next: &str, gap_ms: i64) -> bool {
    let tail = words(previous);
    let head = words(next);
    let first = head.first().map(String::as_str);
    if matches!(head.as_slice(), [word] if matches!(word.as_str(), "ah" | "uh" | "um"))
        && matches!(tail.as_slice(), [.., verb, prep] if verb == "get" && prep == "to")
    {
        return true;
    }
    if quantity_tail(&tail) {
        return first != Some("of");
    }
    if parallel_condition(&tail) {
        return gap_ms >= 240
            || !matches!(
                first,
                Some("your" | "our" | "their" | "the" | "what" | "how" | "where" | "who")
            );
    }
    if gap_ms >= 240
        && tail.len() > 1
        && matches!(tail.last().map(String::as_str), Some("but" | "and" | "or"))
        && matches!(first, Some("yeah" | "yep" | "nope" | "i"))
    {
        return true;
    }
    gap_ms >= 600
        && next
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("well,"))
}

fn plausible_complement(text: &str) -> bool {
    let tokens = words(text);
    if tokens.is_empty() || tokens.len() > 8 {
        return false;
    }
    let first = tokens[0].as_str();
    let line = tokens.join(" ");
    if matches!(
        line.as_str(),
        "hello"
            | "hi"
            | "thanks"
            | "thank you"
            | "good morning"
            | "good evening"
            | "good night"
            | "goodbye"
            | "yes"
            | "no"
            | "okay"
            | "ok"
            | "sorry"
            | "the end"
    ) || matches!(
        first,
        "please"
            | "stop"
            | "wait"
            | "look"
            | "listen"
            | "run"
            | "go"
            | "i'm"
            | "you're"
            | "he's"
            | "she's"
            | "it's"
            | "we're"
            | "they're"
            | "that's"
            | "there's"
            | "here's"
            | "i've"
            | "you've"
            | "we've"
            | "they've"
            | "i'll"
            | "you'll"
            | "he'll"
            | "she'll"
            | "we'll"
            | "they'll"
    ) {
        return false;
    }
    // A pronoun followed by a finite verb starts its own clause, however short.
    if tokens.windows(2).any(|pair| {
        matches!(
            pair[0].as_str(),
            "i" | "you" | "he" | "she" | "it" | "we" | "they" | "this" | "that" | "there" | "here"
        ) && finite_verb(&pair[1])
    }) {
        return false;
    }
    let predicate_start = if matches!(
        first,
        "a" | "an" | "the" | "my" | "your" | "his" | "her" | "our" | "their"
    ) {
        2
    } else {
        1
    };
    // "Teresa Smith" is a complement; "Teresa arrived" is a new sentence.
    !tokens
        .iter()
        .skip(predicate_start)
        .any(|word| finite_verb(word))
}

#[cfg(test)]
#[path = "tests/sentences.rs"]
mod tests;
