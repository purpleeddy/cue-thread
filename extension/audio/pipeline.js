import { rules } from './core.js';
import { startSpeakers } from '../speaker/index.js';

export async function createPipeline(options) {
  const { instance } = await WebAssembly.instantiateStreaming(fetch(new URL('core.wasm', import.meta.url)));
  return stream(options, rules(instance.exports, options.target));
}

const MAX_PENDING = 12;
const MAX_DISPLAYED = 129; // The assembler keeps 128 completed sentences and one open draft.

export async function translateChecked(core, translator, input, { current = () => true, confirmed = () => true } = {}) {
  const output = (await translator.translate(input)).trim();
  if (!output || !current()) return '';
  const checked = core.checked(input, output);
  if (checked) return checked;
  const retry = confirmed() && core.retry(input);
  if (!retry) return '';
  const [prompt, value] = retry;
  const translated = (await translator.translate(prompt)).trim();
  if (!current() || !/^[^\[\]\d]*\[A1\][^\[\]\d]*$/u.test(translated)) return '';
  const corrected = translated.replace('[A1]', value);
  return core.checked(input, corrected);
}

// Chrome expects one source language. Preserve the phrase already in the
// requested language when Whisper independently recognized both sides.
function prepareLine(core, source, boundary) {
  if (boundary) {
    const left = core.normalize(source.slice(0, boundary));
    const right = core.normalize(source.slice(boundary + 1));
    if (left.direct && !right.direct) return { ...right, prefix: left.input + ' ' };
    if (right.direct && !left.direct) return { ...left, suffix: ' ' + right.input };
  }
  return core.normalize(source);
}

function combine({ input, prefix, suffix }, output) {
  // Whisper capitalizes the second phrase as a new sentence. Only join a
  // time or place cue followed by a clear instruction.
  if (prefix && /^(?:(?:before|after|during|starting|until) [\w' -]+|later (?:today|this (?:week|month|year)))[.,]? $/i.test(prefix)
      && /^Please [a-z]/.test(output)) {
    return prefix.replace(/[.,]? $/, ', ') + 'please' + output.slice(6);
  }
  if (suffix && /(?:에서|에|부터|까지|면)는?[,.]?$/u.test(input)
      && /^ (?:Call|Check|Close|Confirm|Open|Record|Restart|Review|Run|Send|Share|Test|Update) (?:the|your|my|our|this|these|a|an) /.test(suffix)) {
    return output.replace(/[,.]$/, '') + ', ' + suffix[1].toLowerCase() + suffix.slice(2);
  }
  return prefix + output + suffix;
}

// Keep one decode and one translation in flight. Each lane drops superseded
// drafts independently, so a slow translation cannot stall recognition.
export function stream({ asr, translator, emit, fail, speakers }, core) {
  const firstPreview = asr.gpu ? 1120 : 1440;
  const queue = [];
  const pending = new Map();
  const displayed = new Map();
  const frame = new Int16Array(1280);
  let filled = 0, elapsed = 0, id = 1, revision = 0, next = firstPreview;
  let running, translating, failed = false, last, closing;

  const unavailable = () => emit({ type: 'speakerUnavailable' });
  const send = row => emit({ ...row, revision: ++revision });
  let voices;
  if (speakers) {
    try { voices = startSpeakers(send, unavailable); }
    catch { unavailable(); }
  }

  function abort(error) {
    if (failed) return;
    failed = true;
    queue.length = 0;
    pending.clear();
    voices?.close();
    fail(error);
  }
  function publish(part, output, final) {
    const row = { ...part, type: 'caption', target_text: output, final };
    // A mirror can skip both the withdrawal and its first replacement.
    // Once a value changes, empty frames for this row must evict cached text.
    const previous = displayed.get(row.id);
    if (row.clear_translation || previous === null
        || previous && core.measurementsChanged(previous, row.source_text)) {
      if (!output) row.clear_translation = true;
      displayed.set(row.id, null);
    } else if (output) displayed.set(row.id, row.source_text);
    if (displayed.size > MAX_DISPLAYED) displayed.delete(displayed.keys().next().value);
    voices?.annotate(row);
    send(row);
  }
  const samePause = (id, end, silence) => closing?.id === id && closing.end >= end - silence;
  async function translate() {
    try {
      while (pending.size) {
        const job = pending.values().next().value;
        const { input } = job;
        const current = () => pending.get(job.part.id) === job;
        let output;
        try {
          output = await translateChecked(core, translator, input, { current, confirmed: () => job.part.final });
        } catch (error) {
          if (current()) throw error;
        }
        if (!current()) continue;
        const { part } = job;
        pending.delete(part.id);
        if (output) {
          last = { input, output };
          publish(part, combine(job, output), part.final);
        } else {
          publish({ ...part, clear_translation: true }, '', part.final);
        }
      }
    } catch (error) { abort(error); }
    finally { translating = null; }
  }
  function caption(part, boundary) {
    if (part.type === 'invalidate' || part.type === 'remove') {
      pending.delete(part.id);
      if (part.type === 'invalidate') return;
      displayed.delete(part.id);
      voices?.annotate(part);
      return send(part);
    }
    const { input, direct, prefix = '', suffix = '' } = prepareLine(core, part.source_text, boundary);
    // A final may arrive while the identical draft is still translating.
    // Upgrade its metadata without paying for a second translation.
    const existing = pending.get(part.id);
    if (!direct && existing?.input === input) {
      if (part.source_text !== existing.part.source_text) publish(part, '', false);
      Object.assign(existing, { part, prefix, suffix });
      return;
    }
    pending.delete(part.id);
    if (!/\p{L}/u.test(input)) {
      if (part.final) publish(part, input, true);
      return;
    }
    if (direct) return publish(part, input, part.final);
    const job = { part, input, prefix, suffix };
    if (last?.input === input) return publish(part, combine(job, last.output), part.final);
    if (pending.size >= MAX_PENDING) throw Error('Translation is falling behind. Try the desktop app.');
    publish(part, '', false);
    pending.set(part.id, job);
    translating ??= Promise.resolve().then(translate);
  }
  async function drain() {
    try {
      while (queue.length) {
        const job = queue.shift();
        if (job.audio) {
          const start = performance.now();
          // Decode the complete utterance during the end pause. Only a clean
          // silent tail may reuse it. Any resumed speech forces a fresh final.
          const reuse = job.mode === 1 && samePause(job.id, job.end, job.silence);
          const result = reuse ? closing.result : await asr.transcribe(job.audio, job.mode === 1 || job.closing, job.id);
          job.text = result.text;
          job.boundary = result.boundary;
          closing = job.closing ? { id: job.id, end: job.end, result } : null;
          const decode = performance.now() - start;
          if (job.mode === 0) {
            const duration = job.end - job.start;
            // Retry a weak opening quickly. Back off as the window grows or
            // inference gets slower so the last word can still arrive on time.
            const opening = duration < 3200;
            const retry = opening && !job.text;
            const interval = retry ? 400 : opening ? 560 : 1040;
            const retrySoon = retry && (!asr.gpu || decode <= 300);
            const budget = decode * (retrySoon ? 1.5 : asr.gpu ? 2 : 2.4);
            if (id === job.id) {
              next = duration + Math.min(5000, Math.max(interval, budget));
              // Leave room for the final decode at the hard window limit.
              // A real pause can still trigger a closing pass sooner.
              const reserve = asr.gpu ? Math.min(1200, Math.max(400, decode + 80))
                : Math.min(4200, 2 * decode + 80);
              if (next + reserve >= core.maxUtterance) next = Infinity;
            }
            // A queued CPU final can still be seconds away. Show the draft
            // unless the final can reuse this decode of the closing pause.
            if (!job.text || (asr.gpu || job.closing) && queue.some(item => item.id === job.id)) continue;
          }
        }
        if (failed) return;
        for (const part of core.assemble(job)) {
          const split = job.boundary && part.id === String(job.id)
            && part.source_text?.replace(/[.?!]$/, '') === job.text.replace(/[.?!]$/, '');
          caption(part, split ? job.boundary : null);
        }
        if (job.mode === 0 && id === job.id && elapsed > job.end) {
          // Speech may resume before the next frame. Check the pause with
          // the new draft, leaving any partial frame for the next turn.
          const count = core.frame(frame.subarray(0, 0), elapsed, false, id);
          if (count < 0) schedule(count);
        }
      }
    } catch (error) { abort(error); }
    finally { running = null; }
  }
  function enqueue(job) {
    if (failed) return;
    if (job.mode === 2 && (queue.length || running)) return;
    if (queue.at(-1)?.mode === 0 && queue.at(-1).id === job.id) queue.pop();
    if (queue.length >= MAX_PENDING) throw Error('Translation is falling behind. Try the desktop app.');
    if (job.audio) voices?.analyze(job);
    queue.push(job);
    running ??= Promise.resolve().then(drain);
  }
  function processFrame(flush) {
    const count = core.frame(frame.subarray(0, filled), elapsed, flush, id);
    elapsed += filled / 16;
    filled = 0;
    schedule(count);
  }
  function schedule(count) {
    const duration = Math.abs(count) / 16;
    const silence = count ? core.silence() : 0;
    const pause = count > 0 && silence >= 240 && silence < 480 && duration > 900;
    if (count < 0 || (!running && (duration >= next || pause) && !samePause(id, elapsed, silence))) {
      enqueue({ id, start: elapsed - duration, end: elapsed, mode: count < 0 ? 1 : 0,
        closing: pause, silence, audio: core.samples(Math.abs(count)) });
      if (count < 0) {
        id++;
        next = firstPreview;
      }
    } else if (!count && elapsed % 400 === 0) enqueue({ end: elapsed, mode: 2 });
  }
  return {
    push(packet) {
      frame.set(packet, filled);
      filled += packet.length;
      if (filled === frame.length) processFrame(false);
    },
    async finish() {
      processFrame(true);
      enqueue({ end: elapsed, mode: 3 });
      await running;
      await translating;
      await voices?.finish();
    },
    close() { voices?.close(); }
  };
}
