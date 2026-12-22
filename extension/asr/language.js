// A silent segment can follow real speech in the same Whisper window.
export function speechText(text) {
  return text.replace(/(?:^|\s)\[BLANK_AUDIO\.?\](?=\s|$)/g, '').trim();
}

// Only drop standalone sound cues. Keep words spoken over the sound.
export function soundCue(text) {
  return /^(?:(?:\[[^\]]*\]|\([^)]*\)|（[^）]*）)\s*)+$/u.test(text)
    || /^\* *(?:clears? throat|coughs?|sighs?|laughs?|laughter|applause|music) *\*$/iu.test(text)
    || /^[♪♫\s]+$/u.test(text);
}

// A longer window can clarify an accent. Music can also keep producing
// low-confidence words for the entire window. Only defer the preview.
export function uncertainDraft({ result, languageProb, segments }, hinted, samples) {
  const first = segments?.[0];
  const uncertainLanguage = !hinted && languageProb < 0.6;
  if (samples < 48000) return uncertainLanguage || first?.avgLogprob < -0.8;
  // Music can yield a few low-probability words even when Whisper reports
  // little silence. Keep short, clearly spoken replies regardless of wording.
  if (!hinted && first?.avgLogprob < -1.1 && result.trim().length <= 12) return true;
  return first?.noSpeechProb >= 0.15 && (uncertainLanguage || first.avgLogprob < -1);
}

// Whisper assigns a single language to the whole window. When it is unsure,
// look for one short, clean pause between two independently audible phrases.
function pause(audio) {
  const frame = 160; // 10 ms at 16 kHz
  let quiet = 0, longest = 0, cut = 0;
  for (let i = 0; i + frame <= audio.length; i += frame) {
    let power = 0;
    for (let j = i; j < i + frame; j++) power += audio[j] * audio[j];
    if (power < frame * 0.0032 ** 2) {
      quiet += frame;
      continue;
    }
    if (quiet >= 7 * frame && quiet <= 32 * frame && quiet > longest
        && i - quiet >= 80 * frame && i + 100 * frame <= audio.length) {
      longest = quiet;
      cut = i - quiet / 2;
    }
    quiet = 0;
  }
  return cut;
}

function hasWords(language, result) {
  if (language === 'ko') return /[가-힣].*[가-힣].*[가-힣]/u.test(result) && !/[a-z]/i.test(result);
  return language === 'en' && /[a-z]\s+[a-z]/i.test(result) && !/[가-힣]/u.test(result);
}

function confident({ result, language, languageProb, segments }) {
  const first = segments?.[0];
  return languageProb >= 0.85 && first?.avgLogprob >= -0.72 && first.noSpeechProb < 0.6
    && hasWords(language, result) && !soundCue(result.trim());
}

const looping = text => /(.{2,32})\1{3}/u.test(text);
const opening = text => text.toLowerCase().replace(/[^a-z가-힣]/gu, '').slice(0, 12);

// Short Korean clauses can have a low language score even when the words
// are clear. Only trust them if a second automatic pass agrees verbatim.
function koreanClause({ result, language, languageProb, segments }) {
  const first = segments?.[0];
  return language === 'ko' && languageProb >= 0.3 && first?.avgLogprob >= -0.8
    && first.noSpeechProb < 0.15 && /^[가-힣\s,.!?]+$/u.test(result)
    && result.replace(/[^가-힣]/gu, '').length >= 5 && !looping(result);
}

// An accent can flip the language on the last decode. An independent
// automatic reading is evidence for at most one adjacent turn. A forced
// reading must never establish the language of the next speaker.
export function languageEvidence() {
  let previous;
  return {
    // The automatic language tag can drift as the window grows. A matching
    // opening can guide the next draft, never the final or another turn.
    confirm(turn, { language, result, segments }) {
      if (previous?.turn !== turn || previous.prefix.length < 6
          || (language === 'ko' || language === 'en') && previous.language !== language) return;
      const first = segments?.[0];
      // A noisy continuation can lower the score for the whole segment.
      // Require a clear earlier reading before relaxing the draft threshold.
      if (first?.avgLogprob >= (previous.clear ? -0.9 : -0.8) && first.noSpeechProb < 0.15
          && hasWords(previous.language, result) && !looping(result)
          && opening(result).startsWith(previous.prefix)) return previous.language;
    },
    observe(turn, { language, languageProb, result, segments }, now) {
      const first = segments?.[0];
      if (languageProb >= 0.6 && first?.avgLogprob >= -0.6 && first.noSpeechProb < 0.5
          && hasWords(language, result) && !looping(result)) {
        const clear = first.avgLogprob >= -0.35 && first.noSpeechProb < 0.15;
        previous = { turn, language, at: now, prefix: opening(result), clear };
      }
    },
    async recover(turn, { language, result, segments }, now, decode, elapsed = 0, duration = 0) {
      if (!previous || turn < previous.turn || turn > previous.turn + 1 || now - previous.at > 14000
          || !language || language === 'ko' || language === 'en') return;
      const first = segments?.[0];
      if (!(first?.noSpeechProb < 0.15)) return;
      const repeated = looping(result);
      if (!repeated && !(first.avgLogprob < -0.8)) return;
      // A loop can consume the entire retry budget on a long window. Allow
      // one extra pass only if this very turn already had a clear opening.
      const slow = elapsed >= 900;
      if (slow && (!repeated || previous.turn !== turn || previous.prefix.length < 6
          || elapsed >= duration / 6)) return;
      const retry = await decode(previous.language);
      const alt = retry.segments?.[0];
      if (!(alt?.avgLogprob >= -0.6 && alt.noSpeechProb < 0.2)
          || slow && !opening(retry.result).startsWith(previous.prefix)
          || !repeated && alt.avgLogprob < first.avgLogprob + 0.3
          || !hasWords(previous.language, retry.result) || looping(retry.result) || soundCue(retry.result.trim())) return;
      return { text: retry.result.trim() };
    }
  };
}

export async function separateLanguages(audio, whole, previous, decode) {
  if (audio.length < 30400 || audio.length > 96000 || /[\d[\]]/.test(whole.result)) return;
  if (whole.languageProb >= 0.95 && (!previous || whole.language === previous)) return;
  const cut = pause(audio);
  if (!cut) return;
  // Give the short leading phrase the same 160 ms lead-in as a new turn.
  const lead = 160 * 16;
  const left = new Float32Array(lead + cut + 120 * 16);
  left.set(audio.subarray(0, cut), lead);
  const a = await decode(left);
  if (!confident(a) && !koreanClause(a)) return;
  const right = new Float32Array(audio.length - cut + 1280);
  right.set(audio.subarray(cut), 1280);
  const b = await decode(right);
  if (a.language === b.language) return;
  const [ko, en] = a.language === 'ko' ? [a, b] : [b, a];
  if (ko.language !== 'ko' || !confident(en)) return;
  if (!confident(ko)) {
    if (!koreanClause(ko)) return;
    const alt = ko === a ? left.subarray(lead) : new Float32Array(lead + audio.length - cut + 80 * 16);
    if (ko === b) alt.set(audio.subarray(cut), lead);
    const check = await decode(alt);
    const words = s => s.replace(/[\s,.!?]/gu, '');
    if (!koreanClause(check) || words(check.result) !== words(ko.result)
        || Math.max(check.segments[0].avgLogprob, ko.segments[0].avgLogprob) < -0.65) return;
  }
  const first = a.result.trim();
  const text = first + ' ' + b.result.trim();
  if (!/[\d[\]]/.test(text)) return { text, boundary: first.length };
}
