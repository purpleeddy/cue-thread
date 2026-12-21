//! Align two independently revised Live transcripts. Timings are arrivals,
//! not word timestamps. A missing match leaves the current text visible.
use super::{BLOCK_CHARS, width};

#[derive(Clone, Copy)]
pub(super) struct Cut {
    pub(super) byte: usize,
    pub(super) end: i64,
    pause: i64,
    terminal: bool,
}

// Codex sometimes joins Korean sentences even across separate finals.
// A quoted ending ("합니다만", "입니다라고") is not a break.
pub(super) fn korean_transition(left: &str, right: &str) -> bool {
    if !left.ends_with("니다") && !left.ends_with('죠') {
        return false;
    }
    let new_clause = right.starts_with(|c: char| c.is_ascii_uppercase())
        || ["그럼", "그리고", "그래서", "그러면", "하지만", "이제"]
            .iter()
            .any(|prefix| right.starts_with(prefix));
    if left.ends_with('죠') {
        return new_clause;
    }
    // The final consonant ㅂ precedes 니다 in formal sentence endings.
    left.chars()
        .rev()
        .nth(2)
        .is_some_and(|ch| ('가'..='힣').contains(&ch) && (ch as u32 - '가' as u32) % 28 == 17)
        && (new_clause
            || right.starts_with(|c: char| ('가'..='힣').contains(&c) || c.is_ascii_digit()))
        && !["만", "라고", "라는", "라며", "마는", "요"]
            .iter()
            .any(|s| right.starts_with(s))
}

// Relax the source boundary only as a long English transcript approaches
// the emergency block size. Short exchanges keep the stricter pause rules.
fn long_english(text: &str, len: usize) -> bool {
    len >= BLOCK_CHARS * 3 / 4
        && text
            .trim_start()
            .starts_with(|c: char| c.is_ascii_alphabetic())
}

// Automatic transcripts often keep capitalization but omit punctuation.
// A pronoun or discourse connective is more reliable than an arbitrary
// capitalized name inside a sentence.
fn clause_start(rest: &str) -> bool {
    let Some(word) = rest.split_whitespace().next() else {
        return false;
    };
    [
        "We", "We're", "We've", "They", "They're", "You", "The", "It", "It's", "There", "That's",
        "That", "This", "Do", "Is", "Are", "If", "But", "So", "Now", "And", "What", "How", "As",
        "Any", "Okay", "Yes", "No", "No,", "Right", "Thank", "Thanks",
    ]
    .contains(&word)
}

fn connector(rest: &str) -> bool {
    let Some(word) = rest.split_whitespace().next() else {
        return false;
    };
    [
        "so", "but", "and", "because", "then", "although", "while", "when", "which", "however",
        "whereas", "we", "we've", "we're", "they", "they're", "there", "this", "that's", "it's",
        "if",
    ]
    .contains(&word)
}

pub(super) fn cuts(text: &str, times: &[i64], source: bool) -> Vec<Cut> {
    let running = source && long_english(text, times.len());
    let mut result = Vec::new();
    let mut n = 0;
    for (at, c) in text.char_indices() {
        if c.is_whitespace() {
            continue;
        }
        n += 1;
        let byte = at + c.len_utf8();
        let after = &text[byte..];
        let before = &text[..at];
        let terminal = matches!(c, '!' | '?' | '。' | '！' | '？')
            || (c == '.'
                && (!after.starts_with(|x: char| x.is_ascii_alphanumeric() || x == '.')
                    || before.ends_with(char::is_whitespace)
                        && after.starts_with(char::is_alphabetic)
                    || after.starts_with(char::is_uppercase)
                        && before
                            .split_whitespace()
                            .next_back()
                            .is_some_and(|w| w.len() > 2 && !w.contains('.')))
                && !before.ends_with('.')
                && !matches!(
                    before.split_whitespace().next_back(),
                    Some("Mr" | "Mrs" | "Dr" | "Ms" | "Prof" | "vs")
                ));
        let end = if (terminal || c == ',') && n > 1 {
            times[n - 2]
        } else {
            times[n - 1]
        };
        let pause = times.get(n).map_or(0, |t| t - end);
        let boundary = after.is_empty() || after.starts_with(char::is_whitespace);
        let polite = (source && pause >= 300 && korean_transition(&text[..byte], after))
            || !after.is_empty()
                && (boundary || after.starts_with(|ch: char| ch.is_ascii_digit()))
                && [
                    "습니다",
                    "입니다",
                    "합니다",
                    "됩니다",
                    "줍니다",
                    "세요",
                    "해요",
                    "네요",
                    "까요",
                ]
                .iter()
                .any(|ending| text[..byte].ends_with(ending));
        let new_turn = source
            && n > 1
            && after.starts_with(char::is_whitespace)
            && ((after.trim_start().starts_with(char::is_uppercase)
                && (pause >= 500
                    || acknowledgement(&text[..byte])
                    || text[..byte].ends_with("please")))
                || text[..byte].ends_with("Thanks") && clause_start(after.trim_start())
                || after.trim_start().starts_with("Thank ")
                || running && clause_start(after.trim_start())
                || running && n >= 60 && connector(after.trim_start())
                || starts_vote(after.trim_start())
                || before_answer(&text[..byte], after.trim_start()));
        if terminal
            || new_turn
            || polite
            || (boundary && pause >= 700)
            || (source && c == ',' && !after.starts_with(|c: char| c.is_ascii_digit()))
        {
            result.push(Cut {
                byte,
                end,
                pause,
                terminal: terminal || polite,
            });
        }
    }
    result
}

// The source can lose the question mark after a name ("..., Jane Yes").
// Require the same name at the end of the translated question.
fn before_answer(prefix: &str, rest: &str) -> bool {
    if !matches!(
        rest.split(|c: char| !c.is_alphabetic()).next(),
        Some("Yes" | "Yeah" | "No" | "Sure" | "Okay")
    ) {
        return false;
    }
    let Some((_, name)) = prefix.rsplit_once(',') else {
        return false;
    };
    let name = name.trim();
    name.len() >= 3
        && name.starts_with(char::is_uppercase)
        && name.chars().all(|c| c.is_ascii_alphabetic())
}

fn weight(s: &str) -> i64 {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| if ('가'..='힣').contains(&c) { 2 } else { 1 })
        .sum()
}

// Short replies often cross a transcript final. Keep the next reply with
// its counterpart instead of accepting the nearest timestamp unconditionally.
pub(super) fn acknowledgement(sentence: &str) -> bool {
    ["감사합니다", "감사드립니다", "감사해", "고맙", "고마워"]
        .iter()
        .any(|word| sentence.contains(word))
        || sentence.split(|c: char| !c.is_alphabetic()).any(|w| {
            ["thanks", "thank", "cheers"]
                .iter()
                .any(|term| w.eq_ignore_ascii_case(term))
        })
}

// When one side ends with a short acknowledgement, the other must not have
// advanced into a new utterance. Several names may share a single thank-you.
#[derive(Clone, Copy)]
struct Replies {
    count: usize,
    at_end: bool,
}

fn replies(text: &str) -> Replies {
    let mut count = 0;
    let mut distance = usize::MAX;
    for token in text.split_whitespace() {
        if acknowledgement(token) {
            count += token
                .split(['.', '?', '!'])
                .filter(|w| acknowledgement(w))
                .count();
            distance = 0;
        } else {
            distance = distance.saturating_add(1);
        }
    }
    let tail = text
        .trim_end_matches(['.', '?', '!'])
        .rsplit(['.', '?', '!'])
        .next()
        .unwrap_or_default();
    Replies {
        count,
        at_end: distance <= 2 && acknowledgement(tail),
    }
}

fn continues_reply(text: &str) -> bool {
    let next = text.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
    acknowledgement(
        next.split(['.', '?', '!'])
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .next()
            .unwrap_or_default(),
    )
}

// Numerals survive reordering (including dates and times) more reliably
// than punctuation. Compare runs only when both streams contain digits.
fn first_number(text: &str) -> Option<&str> {
    text.split(|c: char| !c.is_ascii_digit())
        .find(|n| !n.is_empty())
}

fn shared_anchors(source: &str, target: &str) -> Vec<(usize, usize)> {
    // Use only unique verbatim terms, which can survive translation as names,
    // technical vocabulary or numbers. Never infer an identity from a name.
    let mut anchors = Vec::new();
    for word in source.split(|c: char| !c.is_ascii_alphanumeric()) {
        if !(word.len() >= 3 && word.starts_with(char::is_uppercase)
            || word.len() >= 2 && word.chars().all(|c| c.is_ascii_digit()))
        {
            continue;
        }
        let mut hits = target.match_indices(word);
        if let Some((offset, _)) = hits.next()
            && hits.next().is_none()
            && source.matches(word).count() == 1
        {
            anchors.push((source.find(word).unwrap(), offset));
        }
    }
    anchors
}
fn introduction(text: &str) -> bool {
    let mut name = false;
    for word in text.split_whitespace() {
        let word = word.trim_matches(|c: char| !c.is_alphabetic());
        if name && word.eq_ignore_ascii_case("speaking") {
            return true;
        }
        name = word.starts_with(char::is_uppercase);
    }
    false
}

// Preserve a change of topic even if the recognizer omitted punctuation.
// A vote request and its outcome may be several interpreter clauses apart.
fn starts_vote(text: &str) -> bool {
    ["all in favor", "all in favour"].iter().any(|term| {
        text.get(..term.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(term))
    })
}

fn vote_stage(text: &str) -> u8 {
    let lower = text.to_ascii_lowercase();
    if ["가결", "통과되", "통과됐"]
        .iter()
        .any(|w| lower.contains(w))
        || (lower.contains("carried")
            && [
                "motion",
                "contrary",
                "it's carried",
                "that's carried",
                "no carried",
                "in favou",
                "in favor",
            ]
            .iter()
            .any(|w| lower.contains(w)))
    {
        2
    } else if ["all in favour", "all in favor", "찬성하", "찬성인"]
        .iter()
        .any(|w| lower.contains(w))
    {
        1
    } else {
        0
    }
}

pub(super) fn compatible(left: &str, right: &str) -> bool {
    if right.ends_with(['?', '？']) && introduction(left) && !left.ends_with('?') {
        return false;
    }
    if width(left) >= BLOCK_CHARS {
        return true;
    }
    let (source_stage, target_stage) = (vote_stage(left), vote_stage(right));
    if source_stage != target_stage {
        return false;
    }
    // A later shared cue supersedes an omitted or compressed acknowledgement.
    if source_stage != 0 {
        // A fresh question after the outcome belongs with the next topic.
        return !(source_stage == 2
            && right.ends_with(['?', '？'])
            && left.trim_end_matches(['.', '!']).ends_with("carried"));
    }
    let (a, b) = (replies(left), replies(right));
    a.at_end == b.at_end && ((a.count == 0) == (b.count == 0) || width(left) > BLOCK_CHARS / 3)
}

// A short reply can start without punctuation or a pause. Only infer
// the missing break when the other stream starts the corresponding reply
// and there is a single possible location in the source.
fn response_boundary(source: &str, remainder: &str, times: &[i64]) -> Option<Cut> {
    fn word(s: &str) -> &str {
        s.split(|c: char| !c.is_alphabetic())
            .next()
            .unwrap_or_default()
    }
    let cues: &[&str] = match word(remainder) {
        "맞아요" | "맞습니다" | "그렇죠" => &["Right"],
        "아니요" | "아뇨" => &["No"],
        "Right" if !remainder.starts_with("Right now") => &["맞아요", "맞습니다", "그렇죠"],
        "No" if !remainder.starts_with("No longer") => &["아니요", "아뇨"],
        _ => return None,
    };
    let mut hits = source
        .match_indices(char::is_whitespace)
        .filter_map(|(i, space)| {
            let tail = &source[i + space.len()..];
            (cues.contains(&word(tail))
                && !tail.starts_with("Right now")
                && !tail.starts_with("No longer"))
            .then_some(i)
        });
    let left = source[..hits.next()?].trim_end();
    if hits.next().is_some() {
        return None;
    }
    let n = width(left);
    if n < 10 || left.ends_with(['.', '?', '!']) {
        return None;
    }
    Some(Cut {
        byte: left.len(),
        end: times[n - 1],
        pause: times[n] - times[n - 1],
        terminal: false,
    })
}

// After capture stops, late words can share one media timestamp. A lone
// hesitation echoed after a complete sentence cannot translate a preceding
// clause. Keep it on that sentence until either stream continues.
fn echoed_hesitation(source: &str, remainder: &str) -> bool {
    fn token(text: &str) -> &str {
        text.trim().trim_end_matches(['.', '。', '…']).trim_end()
    }
    let Some((sentence, tail)) = token(source).rsplit_once(['.', '!', '?', '。', '！', '？'])
    else {
        return false;
    };
    !sentence.trim().is_empty()
        && matches!(
            (tail.trim(), token(remainder)),
            ("Um" | "um" | "Uh" | "uh", "음" | "어") | ("음" | "어", "Um" | "um" | "Uh" | "uh")
        )
}

// Match a sentence in the interpreter stream to a nearby source pause or
// sentence end. The streams do not share turn IDs. Never pair by event index.
pub(super) fn paired_cut(
    source: &str,
    st: &[i64],
    target: &str,
    tt: &[i64],
    clock: &super::lag::Lag,
) -> Option<(Cut, Cut)> {
    let (&start, &spoken) = (st.first()?, tt.first()?);
    let translated = cuts(target, tt, false);
    if !translated
        .iter()
        .any(|c| c.terminal && !target[c.byte..].trim().is_empty())
    {
        return None;
    }
    let running =
        long_english(source, st.len()) && target.chars().any(|c| ('가'..='힣').contains(&c));
    let original = cuts(source, st, true);

    let anchors = shared_anchors(source, target);
    let number = first_number(source);
    let shared_number = number.is_some() && number == first_number(target);
    // A stale question or missing acknowledgement can veto all later
    // matches. If both streams already cover a full block, remember the
    // earliest plausible pair. A normal match always takes precedence.
    let overdue =
        running && st.last()? - start >= super::BLOCK_MS && tt.last()? - spoken >= super::BLOCK_MS;
    let mut reserve = None;
    for b in translated {
        let short = b.end - spoken < 1300 && width(&target[..b.byte]) < 18;
        let request = ["부탁드립니다.", "주세요.", "감사하겠습니다."]
            .iter()
            .any(|ending| target[..b.byte].ends_with(ending));
        if !b.terminal || (short && !request && !target[..b.byte].ends_with(['?', '？'])) {
            continue;
        }
        let lag = clock.estimate(b.end, spoken - start);
        let expected = b.end - lag;
        // Near the end an interpreter may still be speaking for a turn whose
        // source is already complete. Wait rather than isolating its tail.
        if b.end - st.last()? > 2000 {
            continue;
        }
        let remainder = target[b.byte..].trim_start();
        if remainder.is_empty()
            || remainder.starts_with([',', '.', '!', '?'])
            || (b.end == *tt.last()? && echoed_hesitation(source, remainder))
        {
            continue;
        }
        if !target[..b.byte].ends_with(['.', '!', '?', '。', '！', '？'])
            && remainder.starts_with(char::is_uppercase)
        {
            continue;
        }
        let question = target[..b.byte].ends_with(['?', '？']);
        let target_sentences = target[..b.byte]
            .split(['.', '!', '?'])
            .filter(|s| !s.trim().is_empty())
            .count();
        let target_size = weight(&target[..b.byte]);
        if overdue && reserve.is_none() && b.end - spoken >= 4500 {
            let target_stage = vote_stage(&target[..b.byte]);
            reserve = original
                .iter()
                .filter(|a| {
                    let left = &source[..a.byte];
                    a.end - start >= 4000
                        && a.end <= b.end
                        && (a.terminal
                            || a.pause >= 1000
                            || clause_start(source[a.byte..].trim_start()))
                        && a.end.abs_diff(expected) <= 3500
                        && !source[a.byte..].trim().is_empty()
                        && !left.ends_with(['-', ':'])
                        && !anchors.iter().any(|&(x, y)| (x < a.byte) != (y < b.byte))
                        && (!shared_number
                            || first_number(left).is_some()
                                == first_number(&target[..b.byte]).is_some())
                        && vote_stage(left) == target_stage
                        && weight(left).abs_diff(target_size) <= (target_size * 2 / 3) as u64
                })
                .min_by_key(|a| {
                    (a.end - expected).abs() + (weight(&source[..a.byte]) - target_size).abs() * 35
                })
                .map(|&a| (a, b));
        }
        let translated_replies = replies(&target[..b.byte]);
        let reply = translated_replies.at_end;
        // A polite ending may be followed by a vocative before the
        // actual full stop. Keep the name with the acknowledgement.
        if reply
            && (continues_reply(&target[b.byte..])
                || target[..b.byte].ends_with("감사합니다")
                    && remainder.split(['.', '!', '?']).next().is_some_and(|word| {
                        word.split_whitespace().count() == 1 && width(word) <= 6
                    }))
        {
            continue;
        }
        let mut best = None;
        let mut source_sentences = 0usize;
        let response = response_boundary(source, remainder, st);
        for &a in original.iter().chain(response.iter()) {
            let matched_response = response.is_some_and(|r| r.byte == a.byte);
            source_sentences += usize::from(a.terminal);
            let delta = (a.end - expected).abs();
            // Interpretation can fall further behind over a long turn.
            // For a full sentence prefer a matching amount of text over
            // a much later comma, even if startup lag was small.
            let accumulating = a.terminal
                && !question
                && expected > a.end
                && a.end - start >= 8000
                && target_size >= 80
                && weight(&source[..a.byte]).abs_diff(target_size) <= (target_size / 3) as u64;
            let right = source[a.byte..].trim_start();
            let answer = question
                && a.pause >= 700
                && matches!(
                    (
                        right.split(|c: char| !c.is_alphabetic()).next(),
                        remainder.split(|c: char| !c.is_alphabetic()).next()
                    ),
                    (Some("Yes" | "Yeah"), Some("네" | "예"))
                        | (Some("No"), Some("아니요" | "아뇨"))
                );
            // Brisk replies can catch up with several seconds of delayed
            // interpretation. Weak pauses need a tighter timing match.
            let outcome = source[..a.byte]
                .split_whitespace()
                .next_back()
                .is_some_and(|word| word.eq_ignore_ascii_case("carried"))
                && vote_stage(&target[..b.byte]) == 2;
            // A short polite imperative can take less than a second to
            // speak. Its translation is a statement, not a question.
            let request_pair = request
                && source[..a.byte]
                    .split_whitespace()
                    .next_back()
                    .is_some_and(|word| {
                        word.trim_end_matches(['.', ','])
                            .eq_ignore_ascii_case("please")
                    });
            let tolerance = if reply || answer || matched_response || outcome || request_pair {
                10_000
            } else if accumulating {
                7200
            } else if a.terminal || question || lag > 5500 {
                4200
            } else {
                2600
            };
            if a.end - start < 700 && !reply && !question && !request_pair
                || delta > tolerance
                || a.end > b.end
            {
                continue;
            }
            if right.is_empty() {
                continue;
            }
            let named_question = question
                && before_answer(&source[..a.byte], right)
                && target[..b.byte]
                    .trim_end_matches(['?', '？'])
                    .split_whitespace()
                    .next_back()
                    == source[..a.byte].split_whitespace().next_back();
            // "I" is capitalized even in the middle of a sentence. Only
            // treat it as a restart after a hesitation
            // in delayed, unpunctuated speech. A name or acronym after
            // the same pause can still be the object of the previous verb.
            let restart = running
                && a.end - start >= 3000
                && (clause_start(right)
                    || (source_sentences == 0
                        && lag >= 5500
                        && a.pause >= 500
                        && matches!(
                            right.split_whitespace().next(),
                            Some("I" | "I'm" | "I'd" | "I've" | "I'll")
                        )
                        && matches!(
                            source[..a.byte].split_whitespace().next_back(),
                            Some("um" | "uh")
                        )));
            let continuation = running
                && !a.terminal
                && connector(right)
                && (!right.starts_with("and ") || st.last()? - start >= super::BLOCK_MS * 3 / 4)
                && a.end - start >= 4400
                && !reply
                && !question
                && target_size >= 44;
            let new_turn = right.starts_with(char::is_uppercase) || starts_vote(right);
            let clause = source[..a.byte].ends_with(',')
                && source[..a.byte].split_whitespace().count() >= 6
                && a.end - start >= 1200;
            if !a.terminal
                && a.pause < 700
                && a.end - start < 2500
                && !clause
                && !new_turn
                && !reply
                && !question
            {
                continue;
            }
            let left = source[..a.byte].trim_end();
            if reply
                && (continues_reply(right)
                    || (replies(left).count != translated_replies.count
                        && !anchors.iter().any(|&(x, y)| x < a.byte && y < b.byte)))
            {
                continue;
            }
            if anchors.iter().any(|&(x, y)| (x < a.byte) != (y < b.byte)) {
                continue;
            }
            if shared_number
                && first_number(left).is_some() != first_number(&target[..b.byte]).is_some()
            {
                continue;
            }
            if !reply
                && (left.ends_with(',') || left.ends_with('.') && continues_reply(right))
                && a.pause < 1200
                && left
                    .trim_end_matches([',', '.'])
                    .trim_end()
                    .rsplit_once(' ')
                    .is_some_and(|(_, word)| word.len() > 1 && word.starts_with(char::is_uppercase))
            {
                continue;
            }
            let last = left
                .trim_end_matches(['.', ','])
                .split_whitespace()
                .next_back()?
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_ascii_lowercase();
            if last.ends_with(|c: char| c.is_ascii_digit())
                && !a.terminal
                && right.starts_with(char::is_alphabetic)
            {
                continue;
            }
            let closing_reply = reply && last == "thanks" && clause_start(right);
            if matches!(last.as_str(), "thanks" | "thank") && !a.terminal && !closing_reply {
                continue;
            }
            // A complete, multi-sentence exchange can end on an acknowledgement.
            // Keep its next topic out of the preceding row.
            let exchange_end = a.terminal
                && source_sentences >= 2
                && target_sentences >= source_sentences
                && ["좋습니다.", "알겠습니다.", "괜찮아요.", "좋아요.", "네."]
                    .iter()
                    .any(|s| target[..b.byte].ends_with(s))
                && right.starts_with(char::is_uppercase)
                && matches!(last.as_str(), "right" | "okay" | "yes" | "ok" | "yeah");
            // Do not consume a free-standing response when the next
            // translated sentence is just starting to repeat it.
            if matches!(last.as_str(), "okay" | "ok")
                && (remainder.starts_with("알겠") || remainder.starts_with("좋아"))
            {
                continue;
            }
            if !exchange_end
                && !closing_reply
                && left.ends_with([',', '.'])
                && matches!(
                    last.as_str(),
                    "yes" | "okay" | "ok" | "right" | "thanks" | "well" | "yeah" | "no"
                )
            {
                continue;
            }
            if !a.terminal
                && matches!(
                    last.as_str(),
                    "a" | "an"
                        | "item"
                        | "there's"
                        | "say"
                        | "the"
                        | "at"
                        | "in"
                        | "to"
                        | "for"
                        | "of"
                        | "and"
                        | "or"
                        | "but"
                        | "is"
                        | "we"
                        | "i"
                        | "you"
                        | "with"
                        | "some"
                )
            {
                continue;
            }
            // Korean can attach the copula to an English name at the
            // end of an introduction. Avoid cutting just before that name.
            if !a.terminal
                && right
                    .split_whitespace()
                    .next()
                    .is_some_and(|w| w.ends_with('.') && w.starts_with(char::is_uppercase))
                && target[..b.byte].ends_with("입니다.")
            {
                continue;
            }
            if right.starts_with([',', '.', '?', '!'])
                || right.starts_with("please")
                || right.starts_with("Please,")
            {
                continue;
            }
            let ask = request_pair
                || answer
                || named_question
                || left.ends_with(['?', '？'])
                || last == "please";

            if question
                && !ask
                && left
                    .split_once("please ")
                    .is_some_and(|(_, next)| next.starts_with(char::is_uppercase))
            {
                continue;
            }
            // A trailing vocative ("..., Alex?") can arrive on the far
            // side of a pause in the source. Keep the exchange together.
            if left.ends_with(',')
                && right.starts_with(char::is_uppercase)
                && target[..b.byte].split_terminator('?').any(|sentence| {
                    sentence
                        .rsplit_once(',')
                        .is_some_and(|(_, tail)| tail.split_whitespace().count() == 1)
                })
                && target[..b.byte].contains('?')
            {
                continue;
            }
            if !a.terminal
                && left.ends_with(',')
                && left.split_whitespace().count() >= 14
                && right.starts_with("so ")
                && !reply
                && left.contains(|c: char| c.is_ascii_digit())
            {
                continue;
            }
            if short && !(request_pair || ask && question) {
                continue;
            }
            if !reply
                && a.end - start < 2000
                && !(clause
                    || ask && question
                    || request_pair
                    || (a.terminal
                        && b.end - spoken >= 1300
                        && (left.split_whitespace().count() >= 3
                            || korean_transition(left, right))))
            {
                continue;
            }
            if question
                && !ask
                && (right.split_whitespace().take(4).any(|s| s.ends_with('?'))
                    || left.ends_with('.') && a.pause < 1000
                    || left.ends_with(',') && a.pause < 700)
            {
                continue;
            }
            if (left.contains('?')
                || left
                    .split_once("please ")
                    .is_some_and(|(_, next)| next.starts_with(char::is_uppercase)))
                && !target[..b.byte].contains('?')
                && !question
            {
                continue;
            }
            // An early short translation often covers only the first clause.
            if !a.terminal
                && !question
                && target_sentences == 1
                && source_sentences == 0
                && left.split_whitespace().count() >= 12
                && target_size * 2 < weight(left)
            {
                continue;
            }
            if !compatible(left, &target[..b.byte]) {
                continue;
            }
            if ask && !question && !request {
                continue;
            }
            if (!a.terminal
                && left.ends_with(',')
                && question
                && a.pause > 700
                && !right.starts_with(char::is_uppercase))
                || !(a.terminal
                    || left.ends_with(',')
                    || ask
                    || a.pause >= 1000
                    || matched_response
                    || outcome
                    || restart
                    || continuation
                    || new_turn && reply)
            {
                continue;
            }
            if question && !ask && source_sentences >= 2 && !a.terminal {
                continue;
            }
            if !question
                && !reply
                && source_sentences > target_sentences
                && (a.terminal || source_sentences > target_sentences + 1 || a.end > expected + 800)
            {
                continue;
            }
            let diff = source_sentences.abs_diff(target_sentences) as i64;
            if a.terminal
                && !reply
                && anchors.is_empty()
                && !exchange_end
                && diff > 0
                && source_sentences > 1
                && !question
                && left.split_whitespace().count() < 10
            {
                continue;
            }
            let source_size = weight(left);
            if !reply && (source_size > target_size * 2 + 7 || target_size > source_size * 2 + 7) {
                continue;
            }
            if !reply
                && source_sentences > 0
                && source_sentences * 2 < target_sentences
                && !question
                && a.pause < 1000
                && !a.terminal
                && !outcome
            {
                continue;
            }
            if !a.terminal
                && left.ends_with(',')
                && !reply
                && right.starts_with(char::is_lowercase)
                && a.pause < 900
                && source_sentences > 0
                && target_sentences <= source_sentences
                && !clause
            {
                continue;
            }
            // A late translation can otherwise pull the opening words of
            // the next sentence into this one, leaving a one-word tail.
            if !a.terminal
                && !question
                && !reply
                && source_sentences > 0
                && left.ends_with(',')
                && a.pause < 700
                && right.starts_with(char::is_lowercase)
                && right.split_whitespace().nth(1).is_none()
            {
                continue;
            }
            let turn = a.pause >= 1000 && right.starts_with(char::is_uppercase);

            let crossed_turn = original.iter().any(|x| {
                x.byte < a.byte
                    && x.pause >= 1500
                    && !matches!(
                        source[..x.byte].split_whitespace().next_back(),
                        Some("been" | "were" | "was" | "is" | "are" | "the" | "and" | "to")
                    )
                    && source[x.byte..]
                        .trim_start()
                        .starts_with(char::is_uppercase)
                    && x.end >= a.end - 4600
            });
            // A hesitation after an auxiliary is not a new turn. Prefer
            // the following complete sentence over a mid-clause comma.
            if crossed_turn && !outcome && !reply && !ask && !question && !turn && !exchange_end {
                continue;
            }
            let timing_cost = if accumulating { delta.min(2600) } else { delta };
            // When the interpreter trails, avoid pulling a second clause
            // past a complete sentence just to reduce the timing difference.
            let mid_sentence = !a.terminal
                && left.ends_with(',')
                && a.pause < 400
                && source_sentences >= 2
                && !reply
                && !question;
            let trailing_question = !question
                && !a.terminal
                && left.rsplit_once('.').is_some_and(|(_, tail)| {
                    matches!(
                        tail.split_whitespace().next(),
                        Some(
                            "Do" | "Does"
                                | "Did"
                                | "Is"
                                | "Can"
                                | "Could"
                                | "Would"
                                | "Are"
                                | "What"
                                | "When"
                                | "How"
                        )
                    )
                });
            if trailing_question {
                continue;
            }
            // Word timings are arrival estimates. During extended speech the
            // interpreter may fall further behind or catch up, so give
            // comparable amounts of text more weight than a brief pause.
            let size_cost = if running {
                (source_size - target_size * 6 / 5).abs() * 75
            } else {
                (source_size - target_size).abs() * 35
            };
            let score = timing_cost + i64::from(continuation) * 900 - i64::from(restart) * 850
                + i64::from(mid_sentence) * 1800
                - i64::from(turn) * 2400
                + size_cost
                + diff * 550
                + (a.end - expected).max(0) / 2
                + i64::from(!a.terminal && !ask && left.ends_with(',') && a.pause < 650) * 400
                - if exchange_end || ask && question {
                    2300
                } else if a.terminal {
                    850
                } else {
                    a.pause.min(1400)
                };

            let score = (
                !(matched_response || outcome || request_pair || closing_reply),
                score,
            );
            if best.is_none_or(|(s, _)| score < s) {
                best = Some((score, a));
            }
        }
        if let Some((_, a)) = best {
            return Some((a, b));
        }
    }
    reserve
}

pub(super) fn verbatim_cut(text: &str, times: &[i64]) -> Option<(usize, i64)> {
    cuts(text, times, true)
        .into_iter()
        .find(|c| {
            c.terminal
                && text[..c.byte].ends_with(['.', '?', '!', '。', '？', '！'])
                && width(&text[..c.byte]) >= 10
                && !text[c.byte..].trim().is_empty()
        })
        .map(|c| (c.byte, c.end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_isolated_hesitations_match_in_either_direction() {
        for (source, tail) in [
            ("Finished. Um", "음."),
            ("Finished. uh.", "어"),
            ("완료했습니다. 음", "Um…"),
        ] {
            assert!(echoed_hesitation(source, tail));
        }
        for (source, tail) in [
            ("Finished. Umbrellas", "음"),
            ("Finished. Um", "음악"),
            ("Finished. Um", "음, 다음은"),
            ("Finished. UM", "음"),
            ("Finished um", "음"),
            ("Finished. Um, next", "음"),
            ("완료했습니다. 어", "Uh, next"),
        ] {
            assert!(!echoed_hesitation(source, tail));
        }
    }

    #[test]
    fn delayed_interpretation_keeps_the_last_clause_at_stop() {
        let prefix = "Okay, uh. The next item that we have on the project schedule is um,";
        let clause = "replacing the old emergency lights in both stairwells.";
        let translated = "네. 다음으로 프로젝트 일정에서 처리할 일은 양쪽 계단실의 오래된 비상등을 교체하는 것입니다.";
        for (en, ko) in [("Um", "음."), ("Uh", "어.")] {
            let source = format!("{prefix} {clause} {en}");
            let target = format!("{translated} {ko}");
            for delay in [2400, 2600, 2800, 3000, 3500] {
                for stop in [11000, 16000] {
                    let times = |text: &str, start: i64, end: i64| {
                        let n = text.split_whitespace().count() as i64;
                        text.split_whitespace()
                            .enumerate()
                            .flat_map(|(i, word)| {
                                let at = start + (end - start) * i as i64 / (n - 1).max(1);
                                std::iter::repeat_n(at.min(stop), width(word))
                            })
                            .collect::<Vec<_>>()
                    };
                    let mut st = times(prefix, 0, 6600);
                    st.extend(times(clause, 7150, 11200));
                    st.extend(times(en, 11600, 11600));
                    let mut tt = times(translated, delay, 14600);
                    tt.extend(times(ko, 15000, 15000));
                    if let Some((a, b)) =
                        paired_cut(&source, &st, &target, &tt, &Default::default())
                    {
                        assert_eq!(
                            source[..a.byte].contains("stairwells"),
                            target[..b.byte].contains("계단실")
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn delayed_unpunctuated_speech_can_restart_after_a_short_pause() {
        let split = |prefix: &str, next: &str, delay: i64| {
            let source = format!(
                "{prefix} {next} can review the remaining documents tomorrow morning \
                 before reporting the results of the inspection to the engineering team \
                 responsible for maintaining all of the equipment used at the facility \
                 throughout the upcoming winter season"
            );
            let target = "검사팀은 지난주에 제출된 서류를 모두 검토했습니다. 나머지 서류는 내일";
            let st: Vec<_> = (0..width(&source))
                .map(|i| i as i64 * 100 + if i >= width(prefix) { 500 } else { 0 })
                .collect();
            let tt: Vec<_> = (0..width(target)).map(|i| delay + i as i64 * 200).collect();
            paired_cut(&source, &st, target, &tt, &Default::default())
                .map(|(a, _)| source[..a.byte].to_owned())
        };
        let first = "the inspectors reviewed all the forms submitted last week uh";
        assert_eq!(split(first, "I", 7000).as_deref(), Some(first));
        assert_eq!(split(first, "I", 2000), None);
        assert_eq!(split(first, "API", 7000), None);
        assert_eq!(split(first, "Martin", 7000), None);
        assert_eq!(
            split(
                "the inspectors reviewed all the forms submitted last week so",
                "I",
                7000
            ),
            None
        );
        assert_eq!(
            split(
                "the inspectors reviewed all the forms submitted last week and",
                "I",
                7000
            ),
            None
        );
        assert_eq!(
            split(
                "the inspectors reviewed the forms submitted by Sam",
                "Smith",
                7000
            ),
            None
        );
    }

    #[test]
    fn reply_cues_require_an_unambiguous_counterpart() {
        let cut = |s: &str, t: &str| response_boundary(s, t, &vec![0; width(s)]).map(|c| c.byte);
        let prefix = "제 이름은 기록돼 있지 않았어요";
        assert_eq!(
            cut(&format!("{prefix} 맞아요. 저도요"), "Right. Me too."),
            Some(prefix.len())
        );
        for s in [
            "The name was missing Right now we need it",
            "The name was missing Right Yeah Right",
            "The name was missing Rightfully",
        ] {
            assert_eq!(cut(s, "맞아요."), None);
        }
        assert_eq!(
            cut("The name was missing Right Yeah", "다음 안건입니다."),
            None
        );
    }
}
