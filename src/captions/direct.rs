use super::{Caption, Captions, Finality, InputSource, Instant};
use crate::translation::foreign_script;

// These are emergency bounds, not the ordinary caption cadence.
const BLOCK_CHARS: usize = 320;
const BLOCK_MS: i64 = 24_000;

#[derive(Default)]
struct Stream {
    text: String,
    final_bytes: usize,
    last_done: String,
    // Timestamp of each non-space character. Final events often rewrite spacing.
    times: Vec<i64>,
}

fn width(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

// Only trust an ASCII merge when the draft itself contains the whole
// token and the final inserted the space precisely at a delta boundary.
// A change inside a single delta ("nowhere" → "now here") is a correction.
fn split_streamed_word(draft: &str, value: &str, times: &[i64]) -> bool {
    let mut offset = times.len() - width(draft);
    let mut words = value.split_whitespace();
    let mut split = false;
    for draft_word in draft.split_whitespace() {
        let Some(first) = words.next() else {
            return false;
        };
        let start = offset;
        offset += draft_word.chars().count();
        if draft_word == first {
            continue;
        }
        let Some(rest) = draft_word.strip_prefix(first) else {
            return false;
        };
        let at = start + first.chars().count();
        if first.ends_with(|c: char| c.is_ascii_alphabetic())
            && rest.starts_with(|c: char| c.is_ascii_lowercase())
            && words.next() == Some(rest)
            && times[at - 1] != times[at]
        {
            split = true;
        } else {
            return false;
        }
    }
    split && words.next().is_none()
}

impl Stream {
    // Keep provisional deltas for corrections without pairing a spurious
    // interjection (or its timestamps) with the other stream.
    fn visible(&self) -> (&str, &[i64]) {
        if foreign_script(&self.text[self.final_bytes..]) {
            let text = &self.text[..self.final_bytes];
            (text, &self.times[..width(text)])
        } else {
            (&self.text, &self.times)
        }
    }

    fn update(&mut self, done: bool, text: &str, original: bool, ms: i64) -> bool {
        if !done {
            self.text.push_str(text);
            self.times.extend(std::iter::repeat_n(ms, width(text)));
            return true;
        }
        let draft = &self.text[self.final_bytes..];
        let value = text.trim();
        if draft.is_empty() && self.last_done == value {
            return false;
        }
        // Keep streamed spacing when the final inserted spaces inside
        // words. Lexical corrections, including changed numbers, always win.
        let same = draft
            .split_whitespace()
            .flat_map(str::chars)
            .eq(value.split_whitespace().flat_map(str::chars));
        let keep = original
            && same
            && (split_streamed_word(draft, value, &self.times)
                || draft.trim().contains(' ')
                    && draft.chars().any(|c| ('가'..='힣').contains(&c))
                    && value.matches(' ').count() > draft.trim().matches(' ').count());
        let word = if keep || value.is_empty() {
            draft.trim()
        } else {
            value
        };
        let word = if foreign_script(word) { "" } else { word };
        let glue = !self.text[..self.final_bytes].is_empty()
            && !word.is_empty()
            && !word.starts_with(['.', ',', '!', '?', '。', '，'])
            && (draft.is_empty()
                || draft.starts_with(char::is_whitespace)
                || self.text[..self.final_bytes].ends_with(['.', '?', '!'])
                || !same);
        let mut replacement = String::with_capacity(word.len() + 1);
        if glue {
            replacement.push(' ');
        }
        replacement.push_str(word);
        value.clone_into(&mut self.last_done);
        self.text.truncate(self.final_bytes);
        self.text.push_str(&replacement);
        self.final_bytes = self.text.len();
        self.times.resize(width(&self.text), ms);
        true
    }

    fn consume(&mut self, bytes: usize) {
        self.times.drain(..width(&self.text[..bytes]));
        self.text.drain(..bytes);
        self.final_bytes -= bytes;
    }
}

// Deltas may deliver punctuation as its own word or omit the following space.
// Leave number separators, abbreviations and fragment spelling intact.
fn display(text: &str, out: &mut String) {
    out.clear();
    let mut prev = ' ';
    let text = text.trim();
    for (pos, c) in text.char_indices() {
        if matches!(c, ',' | '.' | '?' | '!') {
            while out.ends_with(' ') {
                out.pop();
            }
        } else if (matches!(prev, '다' | '죠') && alignment::korean_transition(out, &text[pos..]))
            || (matches!(prev, ',' | '?' | '!') && c.is_alphabetic())
            || (prev == '.'
                && (('가'..='힣').contains(&c)
                    || c.is_ascii_uppercase()
                        && out
                            .trim_end_matches('.')
                            .split_whitespace()
                            .next_back()
                            .is_some_and(|w| w.len() > 2 && !w.contains('.'))))
        {
            out.push(' ');
        }
        if c != ' ' || prev != ' ' {
            out.push(c);
        }
        prev = c;
    }
}

// Live may stay silent for speech already in the requested language. Never
// treat numbers, isolated product names or mixed-script phrases as a switch.
fn spoken_in(text: &str, english: bool) -> bool {
    let mut letters = 0;
    for ch in text.chars().filter(|ch| ch.is_alphabetic()) {
        let matches = if english {
            ch.is_ascii_alphabetic()
        } else {
            ('가'..='힣').contains(&ch)
        };
        if !matches {
            return false;
        }
        letters += 1;
    }
    letters >= if english { 4 } else { 2 }
        || matches!(
            text.trim_matches(|c: char| !c.is_alphabetic())
                .to_ascii_lowercase()
                .as_str(),
            "네" | "예" | "yes" | "no" | "ok" | "hi"
        )
}

// A language switch may be present in the middle of a single "done" event.
// Only separate runs with a clear script change and a pause. An English name
// inside a Korean sentence must not trigger this.
struct LanguageBreak {
    source: usize,
    translation: usize,
    end: i64,
}

fn language_break(
    text: &str,
    times: &[i64],
    translated: &str,
    tt: &[i64],
    english: bool,
) -> Option<LanguageBreak> {
    if !text.contains(|c: char| ('가'..='힣').contains(&c))
        || !text.contains(|c: char| c.is_ascii_alphabetic())
    {
        return None;
    }
    let letters = text.char_indices().filter(|(_, ch)| !ch.is_whitespace());
    for ((pos, ch), pair) in letters.zip(times.windows(2)) {
        if pair[1] - pair[0] < 1200 {
            continue;
        }
        let byte = pos + ch.len_utf8();
        let (first, second) = text.split_at(byte);
        if !second.starts_with(char::is_whitespace) || first.split_whitespace().count() < 3 {
            continue;
        }
        let boundary = |translation| {
            Some(LanguageBreak {
                source: byte,
                translation,
                end: pair[0],
            })
        };
        if spoken_in(first, english) && spoken_in(second, !english) {
            // If the interpreter echoed this run, retain the entire echo.
            // Otherwise the first response belongs to the other language.
            let start = first
                .trim_end()
                .rsplitn(4, char::is_whitespace)
                .nth(3)
                .map_or(0, str::len);
            let suffix = first[start..].trim();
            if suffix.len() >= 6
                && let Some((at, matched)) = translated.match_indices(suffix).next()
            {
                let punctuation = translated[at + matched.len()..]
                    .chars()
                    .take_while(|c| matches!(c, '.' | '?' | '!' | ','))
                    .count();
                return boundary(at + matched.len() + punctuation);
            }
            if second.split_whitespace().count() >= 2
                && tt.first().is_none_or(|t| *t >= pair[1])
                && (translated.trim().is_empty() || !first.trim().starts_with(translated.trim()))
            {
                return boundary(0);
            }
        }
        if second.split_whitespace().count() >= 2
            && spoken_in(first, !english)
            && spoken_in(second, english)
            && tt.first().is_some_and(|t| *t < pair[1] + 800)
            && tt
                .last()
                .is_some_and(|t| *t < pair[1] + 1800 && times.last().unwrap() - t >= 1200)
        {
            return boundary(translated.len());
        }
    }
    None
}

mod alignment;
mod lag;
use alignment::{compatible, paired_cut};

#[derive(Default)]
pub(crate) struct DirectRows {
    original: Stream,
    translation: Stream,
    // Only the unconfirmed tail may be reflowed. Earlier rows are immutable.
    provisional: usize,
    lag: lag::Lag,
    start: Option<i64>,
    last: i64,
}

impl DirectRows {
    pub(crate) fn push(
        &mut self,
        captions: &mut Captions,
        source: InputSource,
        ms: i64,
        assistant: bool,
        done: bool,
        text: &str,
    ) {
        let stream = if assistant {
            &mut self.translation
        } else {
            &mut self.original
        };
        if !stream.update(done, text, !assistant, ms) {
            return;
        }
        if !done && !captions.english_target {
            self.lag.observe(ms, assistant, text);
        }
        self.last = ms;
        self.render(captions, source, false, done && assistant);
    }

    fn render(&mut self, c: &mut Captions, source: InputSource, finishing: bool, translated: bool) {
        let mut at = c.entries.len() - self.provisional;
        self.provisional = 0;
        let mut si = 0;
        let mut ti = 0;
        let mut start = *self.start.get_or_insert(self.last);
        loop {
            let (s, t) = (&self.original, &self.translation);
            let (original, times) = s.visible();
            let (translation, translated_times) = t.visible();
            let (left, right) = (&original[si..], &translation[ti..]);
            if left.trim().is_empty() && right.trim().is_empty() {
                break;
            }
            let st = &times[width(&original[..si])..];
            let tt = &translated_times[width(&translation[..ti])..];
            let switch = language_break(left, st, right, tt, c.english_target);
            let split = paired_cut(left, st, right, tt, &self.lag).filter(|(x, y)| {
                switch.as_ref().is_none_or(|boundary| {
                    x.byte < boundary.source && y.byte <= boundary.translation
                })
            });
            let settled = s.final_bytes == s.text.len() && t.final_bytes == t.text.len();
            let paired = !left.trim().is_empty() && !right.trim().is_empty();
            let sentence = paired
                && [left, right]
                    .iter()
                    .all(|x| x.trim().ends_with(['.', '!', '?', '。', '！', '？']));
            // Independent finals may be entire turns apart. Only fall back to
            // them for unpunctuated speech without any reliable paired cut.
            let full =
                self.last - start >= BLOCK_MS || st.len() >= BLOCK_CHARS || tt.len() >= BLOCK_CHARS;
            // Independent finals can represent different clauses. Keep
            // rendering a lagging translation until a paired break appears.
            let lagging = !c.english_target
                && (60..=BLOCK_CHARS * 3).contains(&st.len())
                && tt.first().is_some_and(|t| *t - st[0] >= 1500);
            let mut end = self.last;
            let mut close = finishing
                || (translated
                    && settled
                    && sentence
                    && left.trim().ends_with(['?', '？']) == right.trim().ends_with(['?', '？'])
                    && compatible(left.trim(), right.trim())
                    && st.last().unwrap().abs_diff(*tt.last().unwrap()) <= 4500);
            let (mut a, mut b) = (original.len(), translation.len());
            if let Some((x, y)) = split {
                a = si + x.byte;
                b = ti + y.byte;
                end = x.end.max(start);
                close = finishing || (a <= s.final_bytes && b <= t.final_bytes);
            } else if let Some(boundary) = switch {
                a = si + boundary.source;
                b = ti + boundary.translation;
                end = boundary.end.max(start);
                // Keep provisional until the remote response is settled.
                close = finishing || (a <= s.final_bytes && b <= t.final_bytes && !tt.is_empty());
            } else if tt.is_empty() && spoken_in(left, c.english_target) {
                // Split a silent echo provisionally. A late server response
                // must still be able to align with the entire source.
                if let Some((bytes, ms)) = alignment::verbatim_cut(left, st) {
                    a = si + bytes;
                    end = ms.max(start);
                    close = finishing;
                }
            } else if full
                && !lagging
                && !finishing
                && si < s.final_bytes
                && ti < t.final_bytes
                && compatible(
                    s.text[si..s.final_bytes].trim(),
                    t.text[ti..t.final_bytes].trim(),
                )
                && !left.contains(['.', '!', '?', '。', '！', '？'])
                && !right.contains(['.', '!', '?', '。', '！', '？'])
            {
                a = s.final_bytes;
                b = t.final_bytes;
                close = true;
            }
            let stable = close && self.provisional == 0;
            if at == c.entries.len() {
                let id = c.entries.last().map_or(1, |r| r.id + 1);
                let mut row = Caption::draft(source, id, start, end, false, Instant::now());
                row.direct = true;
                row.automatic_closed = true;
                row.english_target = c.english_target;
                at = c.append(row);
            }
            let row = &mut c.entries[at];
            row.start_ms = start;
            row.onset_ms = start;
            row.end_ms = end;
            display(&s.text[si..a], &mut row.english);
            display(&t.text[ti..b], &mut row.korean);
            if row.korean.is_empty() && spoken_in(&row.english, c.english_target) {
                row.korean.clone_from(&row.english);
            }
            row.discard_cached_translation = row.korean.is_empty();
            row.revision += 1;
            at += 1;
            start = end;
            if stable {
                row.finality = Finality::LocalOnly;
                row.failed = row.korean.is_empty();
                row.translated_source.clone_from(&row.english);
                if !row.failed {
                    row.translated_as_final = true;
                }
                self.original.consume(a);
                self.translation.consume(b);
                self.start = Some(end);
            } else {
                self.provisional += 1;
                si = a;
                ti = b;
            }
        }
        if at < c.entries.len() {
            c.entries.truncate(at);
            c.history_order.take();
        }
        if self.provisional == 0 {
            self.start = None;
        }
    }

    pub(crate) fn finish(&mut self, c: &mut Captions) {
        if self.provisional > 0 {
            self.original.final_bytes = self.original.visible().0.len();
            self.translation.final_bytes = self.translation.visible().0.len();
            self.render(c, c.entries.last().unwrap().source, true, true);
        }
        *self = Self::default();
    }
}
#[cfg(test)]
mod tests {
    use super::alignment::{acknowledgement, cuts};
    use super::*;
    use crate::captions::CaptionStatus;
    use InputSource::System;

    #[test]
    fn foreign_deltas_wait_for_correction_without_hiding_the_other_stream() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        for part in ["我", "啊", ". ."] {
            rows.push(&mut c, System, 100, false, false, part);
            assert!(c.entries.is_empty());
        }
        rows.push(&mut c, System, 200, true, true, "나야.");
        assert_eq!(c.entries[0].english, "");
        assert_eq!(c.entries[0].korean, "나야.");
        rows.push(&mut c, System, 300, false, true, "It's me.");
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].english, "It's me.");
        assert_eq!(saved[0].korean, "나야.");
    }

    #[test]
    fn foreign_tail_cannot_return_on_stop_or_join_the_next_turn() {
        for done in [false, true] {
            let mut c = Captions::default();
            let mut rows = DirectRows::default();
            rows.push(&mut c, System, 100, false, true, "Hello.");
            rows.push(&mut c, System, 200, false, done, "我啊. .");
            rows.push(&mut c, System, 300, true, true, "안녕하세요.");
            rows.push(&mut c, System, 400, true, done, "嗯。");
            rows.finish(&mut c);
            let saved = c.archive();
            assert_eq!(saved.len(), 1);
            assert_eq!(saved[0].english, "Hello.");
            assert_eq!(saved[0].korean, "안녕하세요.");
        }
    }

    #[test]
    fn overlapping_fragments_replace_only_their_own_drafts() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        rows.push(&mut c, System, 1, false, false, "the");
        rows.push(&mut c, System, 2, true, false, " 서");
        rows.push(&mut c, System, 3, false, true, "The server");
        rows.push(&mut c, System, 4, false, false, " is");
        rows.push(&mut c, System, 5, true, true, " 서버가");
        rows.push(&mut c, System, 6, true, false, " 빠");
        rows.push(&mut c, System, 7, true, false, "릅");
        let (views, _) = c.history_page();
        assert_eq!(views.len(), 1);
        assert_eq!(
            (views[0].english, views[0].korean),
            ("The server is", "서버가 빠릅")
        );
        assert!(views[0].status == CaptionStatus::Partial);
        assert!(c.next_translation(Instant::now()).is_none());
        rows.push(&mut c, System, 8, false, true, " is fast.");
        rows.push(&mut c, System, 9, true, true, " 빠릅니다.");
        rows.push(&mut c, System, 10, true, true, " 빠릅니다.");
        assert!(c.automatic_line(1, 0).is_none());
        let saved = c.archive();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].english, "The server is fast.");
        assert_eq!(saved[0].korean, "서버가 빠릅니다.");
        assert!(saved[0].status == CaptionStatus::Final);
        assert_eq!((saved[0].at_ms, saved[0].end_ms), (1, 9));
    }

    #[test]
    fn continuous_speech_carries_open_fragment_and_flushes_on_disconnect() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        rows.push(&mut c, System, 0, false, true, "first");
        rows.push(&mut c, System, 1, false, false, "sec");
        rows.push(&mut c, System, BLOCK_MS, true, true, "첫째");
        assert_eq!(c.history_page().0.len(), 2);
        rows.push(&mut c, System, BLOCK_MS + 1, false, true, "second");
        rows.push(&mut c, System, BLOCK_MS + 2, true, false, "둘째");
        rows.finish(&mut c);
        c.stop();
        let saved = c.archive();
        assert_eq!(saved[0].english, "first");
        assert_eq!(saved[0].korean, "첫째");
        assert_eq!(saved[1].english, "second");
        assert_eq!(saved[1].korean, "둘째");
    }

    #[test]
    fn assistant_first_and_unpunctuated_blocks() {
        let mut c = Captions {
            english_target: true,
            ..Default::default()
        };
        let mut rows = DirectRows::default();
        rows.push(&mut c, System, 0, true, true, "The fastest");
        rows.push(&mut c, System, 1, false, true, "가장 빠른");
        rows.push(&mut c, System, 2, true, true, " server");
        rows.push(
            &mut c,
            System,
            3,
            false,
            true,
            &"서버".repeat(BLOCK_CHARS / 2),
        );
        rows.push(&mut c, System, 4, false, true, "다음");
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].korean, "The fastest server");
        assert!(saved[0].english.starts_with("가장 빠른 서버"));
        assert_eq!(saved[1].english, "다음");
    }

    #[test]
    fn lagging_translation_does_not_split_a_sentence_in_the_original() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        rows.push(&mut c, System, 0, false, true, "Hello. I lead the");
        rows.push(&mut c, System, 1, true, true, "안녕하세요.");
        rows.push(&mut c, System, 2, false, true, "project.");
        rows.push(&mut c, System, 3, true, true, "프로젝트를 맡고 있어요.");
        rows.finish(&mut c);
        assert_eq!(c.archive().len(), 1);
    }

    #[test]
    fn original_does_not_break_words_on_final_or_duplicate_a_replayed_final() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        for part in [" 사", "내", " 빌", "드 서버", "가 있", "었습니다"] {
            rows.push(&mut c, System, 0, false, false, part);
        }
        for _ in 0..2 {
            rows.push(
                &mut c,
                System,
                1,
                false,
                true,
                "사 내 빌 드 서버 가 있 었습니다",
            );
        }
        assert_eq!(c.history_page().0[0].english, "사내 빌드 서버가 있었습니다");
        rows.push(&mut c, System, 2, false, false, " 15분 소요");
        rows.push(&mut c, System, 3, false, true, " 16분 소요");
        rows.finish(&mut c);
        assert_eq!(
            c.archive()[0].english,
            "사내 빌드 서버가 있었습니다 16분 소요"
        );
    }

    #[test]
    fn paired_pause_can_reflow_until_both_finals_arrive() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        for (ms, assistant, text) in [
            (0, false, "please wait"),
            (1200, true, "잠시"),
            (2600, false, " a moment"),
            (3900, true, " 기다려 주세요."),
            (4100, false, " we need more time"),
            (5600, true, " 시간이 더 필요합니다."),
        ] {
            rows.push(&mut c, System, ms, assistant, false, text);
        }
        assert_eq!(c.history_page().0.len(), 2);
        rows.push(
            &mut c,
            System,
            6000,
            false,
            true,
            "please wait a moment we need more time",
        );
        rows.push(
            &mut c,
            System,
            6500,
            true,
            true,
            "잠시 기다려 주세요. 시간이 더 필요해요.",
        );
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].english, "please wait a moment");
        assert_eq!(saved[0].korean, "잠시 기다려 주세요.");
        assert_eq!(saved[1].english, "we need more time");
        assert_eq!(saved[1].korean, "시간이 더 필요해요.");
        assert_eq!(saved[0].end_ms, saved[1].at_ms);
    }

    #[test]
    fn overdue_break_keeps_a_compressed_vote_with_its_outcome() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        for (ms, assistant, text) in [
            (0, false, "All in favor of the updated proposal"),
            (5000, true, "프로젝트를 연기하자는"),
            (5100, false, " to postpone the project?"),
            (6000, false, " Aye."),
            (7800, false, " The motion carried."),
            (10100, true, " 수정 제안은 찬성으로 가결됐습니다."),
            (29000, false, &" new legal department business".repeat(10)),
            (31000, true, " 이제 다음 안건입니다."),
        ] {
            rows.push(&mut c, System, ms, assistant, false, text);
        }
        rows.finish(&mut c);
        let saved = c.archive();
        let result = saved.iter().find(|r| r.korean.contains("가결")).unwrap();
        assert!(result.english.contains("motion carried"));
    }

    #[test]
    fn short_request_does_not_block_the_following_presentation() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        for (ms, assistant, text) in [
            (0, false, "Next"),
            (950, false, " slide please"),
            (2350, false, " So our team"),
            (3300, true, "다음 슬라이드"),
            (4050, true, " 부탁드립니다."),
            (5200, false, " reviewed the plan"),
            (5400, true, " 저희 팀은 계획을 검토했습니다."),
        ] {
            rows.push(&mut c, System, ms, assistant, false, text);
        }
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].english, "Next slide please");
        assert_eq!(saved[0].korean, "다음 슬라이드 부탁드립니다.");
        assert_eq!(saved[1].english, "So our team reviewed the plan");
    }

    #[test]
    fn delayed_unpunctuated_final_waits_for_matching_clause() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        let first = "Our team finished reviewing all outstanding customer reports for the previous quarter and sent the updated estimates to the finance department";
        let next = "We discussed the remaining budget with regional directors and prepared a separate presentation for our partners in the European market for the annual convention";
        let target = "저희 팀은 지난 분기의 모든 고객 보고서 검토를 마치고 업데이트된 예상치를 재무 부서에 보냈습니다";
        rows.push(&mut c, System, 0, false, false, "Our team");
        rows.push(&mut c, System, 4200, true, false, "저희 팀은");
        rows.push(&mut c, System, 9900, false, true, first);
        rows.push(&mut c, System, 10000, false, false, " We");
        rows.push(
            &mut c,
            System,
            14500,
            true,
            false,
            target.strip_prefix("저희 팀은").unwrap(),
        );
        rows.push(&mut c, System, 21000, false, true, &format!(" {next}"));
        rows.push(&mut c, System, BLOCK_MS, true, true, target);
        // The final arrived late. Before its punctuation arrives both
        // streams must still be visible and correctable.
        assert_eq!(c.history_page().0[0].korean, target);
        rows.push(
            &mut c,
            System,
            BLOCK_MS + 100,
            true,
            false,
            ". 나머지 예산을 지역 책임자들과 논의했습니다.",
        );
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].english, first);
        assert_eq!(saved[1].english, next);
    }

    #[test]
    fn preserve_real_spacing_corrections_and_numbers() {
        for (draft, final_text) in [
            ("Budget is 2 million", "Budget is 3 million"),
            ("He is here", "He is here"),
            ("2024", "20 24"),
            ("Fridaytoday", "Friday today."),
            ("It is Fridaytoday", "It is Friday today"),
            ("We are nowhere.", "We are now here."),
            ("NewYork", "New York"),
        ] {
            let mut s = Stream::default();
            s.update(false, draft, true, 0);
            s.update(true, final_text, true, 500);
            assert_eq!(s.text, final_text);
        }
    }

    #[test]
    fn keep_streamed_word_when_final_splits_it() {
        let mut s = Stream::default();
        s.update(false, " Contrary no. Car", true, 100);
        s.update(false, "ried", true, 200);
        s.update(true, " Contrary no. Car ried", true, 300);
        assert_eq!(s.text, "Contrary no. Carried");
        s.update(false, " Nextitem", true, 400);
        s.update(true, " Next topic", true, 500);
        assert!(s.text.ends_with("Next topic"));
    }

    #[test]
    fn unpunctuated_response_stays_with_its_translation() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        let first = "showing me that I was at that meeting, but my name's not recorded there";
        let translated =
            "제가 그 회의에 참석했다는 걸 보여주면서도, 제 이름은 기록돼 있지 않았어요.";
        for (ms, assistant, part) in [
            (0, false, "showing me that I was at that meeting,"),
            (2000, true, "제가 그 회의에 참석했다는 걸 보여주면서도,"),
            (4200, false, " but my name's not recorded there"),
            (4400, false, " Right Yeah, I was going"),
            (
                6000,
                false,
                " bring that up too so I think there's some mistake.",
            ),
            (6500, true, " 제 이름은 기록돼 있지 않았어요."),
            (6700, true, " 맞아요."),
            (7100, true, " 네, 저도 그걸 얘기하려고 했어요."),
        ] {
            rows.push(&mut c, System, ms, assistant, false, part);
        }
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved[0].english, first);
        assert_eq!(saved[0].korean, translated);
        assert!(
            saved[1]
                .english
                .starts_with("Right Yeah, I was going bring")
        );
        assert!(saved[1].korean.starts_with("맞아요. 네,"));
    }

    #[test]
    fn either_stream_can_arrive_first_without_waiting_for_a_boundary() {
        for assistant in [false, true] {
            let mut c = Captions::default();
            let mut rows = DirectRows::default();
            for (i, part) in ["one", " two", " three"].iter().enumerate() {
                rows.push(&mut c, System, i as i64, assistant, false, part);
                let view = &c.history_page().0[0];
                assert_eq!(
                    if assistant { view.korean } else { view.english },
                    ["one", "one two", "one two three"][i]
                );
            }
        }
        let mut out = String::new();
        display("네 ,맞습니다.지금  1,000원입니다. 0.1.2", &mut out);
        assert_eq!(out, "네, 맞습니다. 지금 1,000원입니다. 0.1.2");
    }

    #[test]
    fn separate_final_events_can_continue_a_word() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        rows.push(&mut c, System, 0, false, true, "Andrew, wait");
        for (ms, part) in [(2300, "Andrew, 잠깐"), (3700, "만요.")] {
            rows.push(&mut c, System, ms, true, false, part);
            rows.push(&mut c, System, ms, true, true, part);
        }
        rows.finish(&mut c);
        assert_eq!(c.archive()[0].korean, "Andrew, 잠깐만요.");
    }

    #[test]
    fn punctuation_inside_numbers_and_titles_is_not_a_boundary() {
        let text = "Dr. Kim shipped 1,000 copies of 0.1.2 at 1.30 today.";
        let points = cuts(text, &vec![0; width(text)], true);
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].byte, text.len());
    }

    #[test]
    fn independent_finals_do_not_move_an_introduction_into_a_question() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        for (time, assistant, value) in [
            (0, false, "Any further questions"),
            (2000, true, "추가 질문"),
            (3500, false, " about this project"),
            (5200, false, " Alice Morgan speaking."),
            (6500, true, " 있으신가요?"),
        ] {
            rows.push(&mut c, System, time, assistant, false, value);
        }
        rows.push(
            &mut c,
            System,
            7000,
            false,
            true,
            "Any further questions about this project Alice Morgan speaking.",
        );
        rows.push(
            &mut c,
            System,
            BLOCK_MS,
            true,
            true,
            "추가 질문 있으신가요?",
        );
        rows.push(
            &mut c,
            System,
            BLOCK_MS + 100,
            true,
            false,
            "앨리스 모건입니다.",
        );
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].english, "Any further questions about this project");
        assert_eq!(saved[0].korean, "추가 질문 있으신가요?");
        assert_eq!(saved[1].english, "Alice Morgan speaking.");
        assert_eq!(saved[1].korean, "앨리스 모건입니다.");
    }

    #[test]
    fn reply_belongs_to_the_sentence_that_contains_its_translation() {
        assert!(!compatible(
            "We will send that today. Thanks, Chris.",
            "오늘 보낼게요."
        ));
        assert!(compatible(
            "Thanks, Chris. Thanks, Kim.",
            "크리스, 감사합니다. 김 선생님도 감사합니다."
        ));
        assert!(!compatible(
            "Is that correct? Alex Lee speaking.",
            "맞나요?"
        ));
        let mut out = String::new();
        display("Right.I agree. Version 1.2.3", &mut out);
        assert_eq!(out, "Right. I agree. Version 1.2.3");
    }

    #[test]
    fn thank_you_cannot_steal_the_vote_or_the_result() {
        assert!(!compatible(
            "Thanks Lou, thanks Susan All in favour",
            "루, 수잔 감사합니다."
        ));
        assert!(compatible(
            "Thanks Lou, thanks Susan All in favour",
            "루, 수잔 감사합니다. 찬성하십니까?"
        ));
        assert!(!compatible("Contrary, no, it's carried", "반대 없으시죠?"));
        assert!(compatible(
            "Contrary, no, it's carried",
            "반대 없으시죠? 가결되었습니다."
        ));
        assert!(compatible(
            "I carried two boxes.",
            "상자 두 개를 옮겼습니다."
        ));
        assert!(!acknowledgement("제안해 주시면 감사하겠습니다."));
    }

    #[test]
    fn delayed_vote_keeps_both_sides_and_displays_every_update() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        let mut expected = [String::new(), String::new()];
        for (ms, assistant, part) in [
            (0, false, "Happy to move"),
            (1200, false, " Mike"),
            (2000, false, " Thanks Lou,"),
            (3300, false, " thanks Susan"),
            (4100, false, " All in favour"),
            (5400, false, " Aye."),
            (6000, true, "제가 제안할게요, 마이크."),
            (7200, false, " Contrary no, it's carried"),
            (7700, true, " 루, 감사합니다."),
            (8700, true, " 수잔, 고맙습니다."),
            (9100, false, " Disclosure of interests"),
            (9800, true, " 찬성하십니까?"),
            (10500, true, " 네."),
            (11900, true, " 반대 없으시니 가결됐습니다."),
            (13400, true, " 이해관계 신고입니다."),
        ] {
            rows.push(&mut c, System, ms, assistant, false, part);
            expected[assistant as usize].push_str(part);
            for (i, stream) in expected.iter().enumerate() {
                let displayed: String = c
                    .history_page()
                    .0
                    .iter()
                    .map(|r| if i == 0 { r.english } else { r.korean })
                    .collect();
                assert!(
                    displayed
                        .split_whitespace()
                        .flat_map(str::chars)
                        .eq(stream.split_whitespace().flat_map(str::chars)),
                    "dropped text at {ms}"
                );
            }
        }
        rows.finish(&mut c);
        let saved = c.archive();
        assert!(saved.len() >= 2);
        for (source, target) in [
            ("Susan", "수잔"),
            ("All in favour", "찬성"),
            ("carried", "가결"),
            ("Disclosure", "이해관계"),
        ] {
            assert!(
                saved
                    .iter()
                    .any(|r| r.english.contains(source) && r.korean.contains(target)),
                "{source}"
            );
        }
    }

    #[test]
    fn target_speech_is_immediate_even_if_live_sends_no_echo() {
        for (english, first, second) in [
            (true, "Next Monday at three.", " The budget is unchanged."),
            (false, "다음 주 월요일 세 시입니다.", " 예산은 그대로예요."),
        ] {
            let mut c = Captions {
                english_target: english,
                ..Default::default()
            };
            let mut rows = DirectRows::default();
            rows.push(&mut c, System, 0, false, false, first);
            assert_eq!(c.history_page().0[0].korean, first);
            rows.push(&mut c, System, 3300, false, false, second);
            rows.finish(&mut c);
            let saved = c.archive();
            assert_eq!(saved.len(), 2);
            assert!(
                saved
                    .iter()
                    .all(|r| r.english == r.korean && r.status == CaptionStatus::Final)
            );
        }
        assert!(!spoken_in("123.45", true));
        assert!(!spoken_in("이번 주 API", true));
        assert!(!spoken_in("See you tomorrow.", false));
    }

    #[test]
    fn missing_echo_before_or_after_switch_keeps_other_translation() {
        for english in [false, true] {
            let mut c = Captions {
                english_target: english,
                ..Default::default()
            };
            let mut rows = DirectRows::default();
            rows.push(&mut c, System, 0, false, false, "The meeting has started.");
            if !english {
                rows.push(&mut c, System, 850, true, true, "회의가 시작됐어요.");
            }
            rows.push(&mut c, System, 3100, false, false, " 예산은 그대로입니다.");
            if english {
                rows.push(&mut c, System, 4800, true, true, "The budget is unchanged.");
            }
            rows.finish(&mut c);
            let saved = c.archive();
            assert_eq!(saved.len(), 2);
            assert_eq!(
                saved[0].korean,
                if english {
                    "The meeting has started."
                } else {
                    "회의가 시작됐어요."
                }
            );
            assert_eq!(
                saved[1].korean,
                if english {
                    "The budget is unchanged."
                } else {
                    "예산은 그대로입니다."
                }
            );
        }
    }

    #[test]
    fn korean_ending_before_a_number_stays_readable() {
        let mut out = String::new();
        display("서버가 있었습니다12코어입니다. 1.2.3", &mut out);
        assert_eq!(out, "서버가 있었습니다 12코어입니다. 1.2.3");
    }

    #[test]
    fn korean_sentences_joined_by_the_transcriber_still_pair() {
        let mut c = Captions {
            english_target: true,
            ..Default::default()
        };
        let mut rows = DirectRows::default();
        for (ms, assistant, part) in [
            (1000, false, "첫 번째"),
            (3000, false, " 지표입니다"),
            (3700, false, "로그를"),
            (3900, true, "This is"),
            (5200, true, " the first metric."),
            (5500, false, " 확인하죠"),
            (6100, false, "그럼 다음으로 가겠습니다"),
            (6200, true, " Let's check"),
            (8100, true, " the logs."),
            (8900, true, " Let's move on."),
        ] {
            rows.push(&mut c, System, ms, assistant, false, part);
        }
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 3);
        assert_eq!(saved[1].english, "로그를 확인하죠");
        assert_eq!(saved[1].korean, "Let's check the logs.");
        for text in [
            "괜찮습니다만",
            "갑니다라고",
            "바뀝니다라는",
            "가방을 메고 다니다가",
        ] {
            let mut out = String::new();
            display(text, &mut out);
            assert_eq!(out, text);
            assert!(
                cuts(
                    text,
                    &(0..width(text) as i64).map(|i| i * 500).collect::<Vec<_>>(),
                    true
                )
                .is_empty()
            );
        }
    }

    #[test]
    fn an_unpunctuated_question_ends_before_the_answer() {
        let mut rows = DirectRows::default();
        let mut c = Captions::default();
        for (ms, assistant, part) in [
            (1000, false, "Can you"),
            (6700, true, "문서를"),
            (8600, false, " edit the document"),
            (9800, true, " 수정할 수 있나요?"),
            (13200, false, " Yes, I can."),
            (14600, true, " 네, 가능합니다."),
        ] {
            rows.push(&mut c, System, ms, assistant, false, part);
        }
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[1].english, "Yes, I can.");
        assert_eq!(saved[1].korean, "네, 가능합니다.");
    }

    #[test]
    fn vocative_is_part_of_the_question_even_without_a_question_mark() {
        let mut rows = DirectRows::default();
        let mut c = Captions::default();
        for (ms, assistant, part) in [
            (1000, false, "Would you like me to"),
            (2400, false, " take over,"),
            (2600, false, " Jane"),
            (2800, true, "제가"),
            (2900, false, " Yeah, please."),
            (4600, true, " 대신할까요, Jane?"),
            (4700, true, " 네, 부탁해요."),
        ] {
            rows.push(&mut c, System, ms, assistant, false, part);
        }
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 2);
        assert!(saved[0].english.ends_with("Jane"));
        assert_eq!(saved[1].english, "Yeah, please.");
    }

    #[test]
    fn later_topic_stays_after_an_acknowledgement_in_both_streams() {
        let mut rows = DirectRows::default();
        let mut c = Captions::default();
        for (ms, assistant, part) in [
            (1000, false, "I agree"),
            (1800, false, ". Second"),
            (2700, true, "동의합니다."),
            (5200, false, " All right"),
            (5500, true, " 재청합니다."),
            (5700, false, ". Regarding"),
            (6500, false, " costs,"),
            (6800, false, " I've updated the report."),
            (7200, true, " 네, 좋습니다."),
            (7600, true, " 비용은 보고서에 반영했습니다."),
        ] {
            rows.push(&mut c, System, ms, assistant, false, part);
        }
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 2);
        assert_eq!(
            saved[1].english,
            "Regarding costs, I've updated the report."
        );
        assert_eq!(saved[1].korean, "비용은 보고서에 반영했습니다.");
    }

    #[test]
    fn growing_lag_prefers_a_complete_sentence_over_a_later_comma() {
        let mut rows = DirectRows::default();
        let mut c = Captions::default();
        for (ms, assistant, part) in [
            (1000, false, "The engineers will report to the new manager"),
            (2500, true, "엔지니어들은 새로 합류한 관리자에게 보고하고"),
            (6400, false, " and the platform team will be responsible"),
            (12000, false, " for all of the maintenance work"),
            (12600, false, ". The next release will include"),
            (
                14500,
                true,
                " 플랫폼 팀은 추후 진행될 모든 유지 보수 작업을",
            ),
            (17600, false, " that project as well,"),
            (18400, false, " including this patch."),
            (19100, true, " 전담하게 됩니다."),
            (
                20000,
                true,
                " 다음 배포에는 이 패치와 해당 프로젝트가 포함됩니다.",
            ),
        ] {
            rows.push(&mut c, System, ms, assistant, false, part);
        }
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 2);
        assert!(saved[0].english.ends_with("maintenance work."));
        assert!(saved[1].korean.starts_with("다음 배포"));
    }

    #[test]
    fn a_later_hesitation_starts_a_row_after_the_answer() {
        let mut rows = DirectRows::default();
        let mut c = Captions::default();
        for (ms, assistant, part) in [
            (1633, false, "Well, okay."),
            (2758, false, " Can you see"),
            (2758, true, "음, 알겠어요."),
            (3397, true, " 제 화면"),
            (3557, false, " my screen"),
            (4359, true, " 보이세요?"),
            (6357, false, " Okay"),
            (7638, false, ". Um"),
            (7638, true, "네."),
            (7798, true, " 음"),
        ] {
            rows.push(&mut c, System, ms, assistant, false, part);
        }
        assert_eq!(c.entries.len(), 2);
        assert!(c.entries[0].english.ends_with("Okay."));
        assert!(c.entries[0].korean.ends_with("네."));
        assert_eq!(c.entries[1].english, "Um");
        assert_eq!(c.entries[1].korean, "음");
    }

    #[test]
    fn a_trailing_hesitation_cannot_take_a_whole_clause() {
        let mut rows = DirectRows::default();
        let mut c = Captions::default();
        // At end of capture, several late translation deltas share the last
        // media timestamp. The earlier comma is not a translation boundary.
        for (ms, assistant, part) in [
            (7045, false, "Okay, um. So, a running agenda item"),
            (9385, true, "음, 네. 그러면,"),
            (11846, false, " that we have had for the past few meetings"),
            (12907, true, " 지난 몇 차례 회의에서 계속"),
            (14027, false, " is um"),
            (14287, true, " 다루고 있는 안건 중 하나는"),
            (14807, false, ", trying to get some more folks into the"),
            (16727, false, " German and the Vietnamese"),
            (17367, true, " 독일어와"),
            (18027, false, " localization. Um"),
            (
                18027,
                true,
                " 베트남어 현지화 팀에 더 많은 분들을 모시려는 것입니다.",
            ),
            (18027, true, " 음"),
            (18027, true, "."),
        ] {
            rows.push(&mut c, System, ms, assistant, false, part);
            assert!(
                c.entries
                    .iter()
                    .any(|r| r.english.contains("German") && r.korean.contains("독일어"))
                    || ms < 17367
            );
        }
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 1);
        assert!(saved[0].english.ends_with("localization. Um"));
        assert!(saved[0].korean.ends_with("것입니다. 음."));
    }

    #[test]
    fn late_echo_replaces_preview_without_duplication() {
        let mut rows = DirectRows::default();
        let mut c = Captions {
            english_target: true,
            ..Default::default()
        };
        rows.push(&mut c, System, 0, false, false, "We are ready.");
        rows.push(&mut c, System, 2800, false, false, " 시작해도 될까요?");
        rows.push(&mut c, System, 2900, true, true, "We are ready.");
        rows.push(&mut c, System, 4300, true, true, "May we start?");
        rows.finish(&mut c);
        let saved = c.archive();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].korean, "We are ready.");
        assert_eq!(saved[1].korean, "May we start?");
    }

    #[test]
    fn missing_translation_stays_local_even_on_retry() {
        let mut c = Captions::default();
        let mut rows = DirectRows::default();
        rows.push(&mut c, System, 0, false, false, "No reply");
        rows.finish(&mut c);
        c.stop();
        c.retry_failed_translations();
        assert!(c.next_translation(Instant::now()).is_none());
        assert!(c.archive()[0].status == CaptionStatus::Untranslated);
        assert!(c.history_page().0[0].status == CaptionStatus::Untranslated);
    }
}

#[cfg(test)]
mod replay;
