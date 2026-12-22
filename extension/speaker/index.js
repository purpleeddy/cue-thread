const MAX_PENDING = 4;
const HISTORY = 24;

export function startSpeakers(changed, unavailable) {
  const worker = new Worker(new URL('./worker.js', import.meta.url), { type: 'module' });
  return trackSpeakers(worker, changed, unavailable);
}

// A late label can refine a caption, but never block or replace its latest text.
export function trackSpeakers(worker, changed, unavailable) {
  const queue = [];
  const turns = new Map();
  const rows = new Map();
  let loading = true, active, closed = false, done;
  let minimum = 0, previewMs = Infinity;
  let timeout = setTimeout(fail, 15000);

  function close() {
    if (closed) return;
    closed = true;
    clearTimeout(timeout);
    worker.terminate();
    queue.length = 0;
    turns.clear();
    rows.clear();
    done?.();
  }
  function fail() {
    if (closed) return;
    close();
    unavailable();
  }
  function drain() {
    if (closed || loading || active) return;
    active = queue.shift();
    if (!active) return done?.();
    timeout = setTimeout(fail, 6000);
    try { worker.postMessage(active, [active.pcm.buffer]); }
    catch { fail(); }
  }
  function attach(row) {
    // An assembled sentence can span several utterances. Withhold its label
    // if a later utterance is unresolved or belongs to a different speaker.
    const first = turns.get(+row.id);
    let profile = first?.profile;
    if (profile) {
      for (const turn of turns.values()) {
        if (turn.start > first.start && turn.start < row.end_ms && turn.profile?.id !== profile.id) {
          profile = null;
          break;
        }
      }
    }
    if (profile) row.speaker_profile = profile;
    else delete row.speaker_profile;
  }
  worker.onerror = fail;
  worker.onmessage = ({ data }) => {
    if (closed) return;
    clearTimeout(timeout);
    if (data.error) return fail();
    previewMs = data.previewMs;
    if (data.ready) {
      minimum = data.minimum;
      loading = false;
    } else {
      if (data.id !== active?.id) return fail();
      const turn = turns.get(data.id);
      if (turn) turn.profile = data.profile;
      const previous = turns.get(data.recovered);
      if (previous) previous.profile = data.profile;
      for (const row of rows.values()) {
        const before = row.speaker_profile?.id;
        attach(row);
        if (before !== row.speaker_profile?.id) changed({ ...row });
      }
      active = null;
    }
    drain();
  };

  return {
    analyze({ id, start, end, mode, audio }) {
      if (closed) return;
      const turn = turns.get(id) || { start };
      turns.set(id, turn);
      if (turns.size > HISTORY) {
        const oldest = turns.keys().next().value;
        turns.delete(oldest);
        rows.delete(String(oldest));
      }
      const final = mode === 1;
      if (end - start < minimum || !final && (end - start < previewMs || turn.preview)) return;
      if (final) {
        const index = queue.findIndex(job => job.id === id);
        if (index >= 0) queue.splice(index, 1);
      }
      if (queue.length >= MAX_PENDING) return fail();
      if (!final) turn.preview = true;
      const pcm = new Int16Array(audio.length);
      for (let i = 0; i < pcm.length; i++) pcm[i] = audio[i] * 32768;
      queue.push({ id, end, final, pcm });
      drain();
    },
    annotate(row) {
      if (closed) return;
      if (row.type === 'remove') return rows.delete(row.id);
      attach(row);
      rows.set(row.id, { ...row });
    },
    async finish() {
      if (closed) return;
      if (active || queue.length) {
        await new Promise(resolve => {
          const timer = setTimeout(resolve, 2000);
          done = () => { clearTimeout(timer); resolve(); };
        });
      }
      close();
    },
    close
  };
}
