// Keep one model in a dedicated worker. Termination frees the entire WASM heap.
import createWhisper from './whisper-node.js';
import { languageEvidence, separateLanguages, soundCue, speechText, uncertainDraft } from './language.js';

let runtime, context, detected, cpuBase;
const evidence = languageEvidence();

function checked(result) {
  if (!result || result.ok === false) throw new Error(result?.error || 'Whisper failed');
  return result;
}

async function execute({ id, model, name, audio, final, turn, gpu }) {
  try {
    if (model) {
      cpuBase = !gpu && name === 'base';
      runtime = await createWhisper();
      runtime.FS.writeFile('/model.bin', new Uint8Array(model));
      context = checked(await runtime.__wasm_init_whisper('/model.bin', gpu, gpu, '', -1)).id;
      runtime.FS.unlink('/model.bin');
      postMessage({ id });
    } else {
      // A confident language guess is useful for nearby drafts of this turn
      // only. Recheck every final and every new speaker in auto mode.
      const recent = detected && detected.turn === turn && audio.length < detected.until ? detected.language : null;
      const hint = !final && recent;
      const options = {
        maxThreads: 1,
        language: hint || 'auto',
        // Limit encoder padding for the first CPU draft. Finals always use
        // the normal context, including when decoding an end pause early.
        audioCtx: cpuBase && !final && audio.length <= 32000 ? 192 : 'auto',
        // Bound decoder loops on music and trailing pauses. Preserve the
        // normal multi-segment decode and extra headroom on short finals.
        maxTokens: Math.max(final ? 48 : 30, Math.ceil(audio.length / 16000 * 12)),
        ...(!final && {
          singleSegment: audio.length <= 48000,
          suppressNst: true,
        }),
        translate: false,
        temperature: 0,
        temperatureInc: 0,
        bestOf: 1,
      };
      const decode = async (samples, language) => {
        const decoded = checked(await runtime.__wasm_transcribe(context, samples,
          language ? { ...options, language } : options));
        decoded.result = speechText(decoded.result);
        return decoded;
      };
      const start = performance.now();
      const whole = await decode(audio);
      const { result: text, language, languageProb, segments } = whole;
      const first = segments?.[0];
      const unsupported = language && language !== 'en' && language !== 'ko';
      const weak = !hint && languageProb < 0.6 || first?.avgLogprob < -0.8;
      const noise = soundCue(text) || first?.noSpeechProb > 0.85 && weak;
      // A few syllables often trigger the wrong language or a sound-effect tag.
      const skip = noise || unsupported || !final && (uncertainDraft(whole, hint, audio.length) || /(.{2,20})\1{3}/u.test(text));
      if (!hint) {
        const next = !skip && languageProb >= 0.95 ? language : !noise && !final && evidence.confirm(turn, whole);
        detected = !final && next ? { turn, language: next, until: audio.length + 48000 } : null;
        if (!skip) evidence.observe(turn, whole, start);
      }
      // Only spend extra work on complete windows when the decoder has
      // headroom. A failed refinement leaves the original reading intact.
      let refined;
      if (final && !noise) {
        if (performance.now() - start < 400) {
          refined = await separateLanguages(audio, whole, recent, decode).catch(() => null);
        }
        if (!refined && unsupported) {
          refined = await evidence.recover(turn, whole, start, lang => decode(audio, lang),
            performance.now() - start, audio.length / 16).catch(() => null);
        }
      }
      postMessage({ id, ...(refined || { text: skip ? '' : text }) });
    }
  } catch (error) {
    postMessage({ id, error: error.message || String(error) });
  }
}

// The native context is stateful and cannot decode overlapping calls concurrently.
let queue = Promise.resolve();
onmessage = ({ data }) => { queue = queue.then(() => execute(data)); };
