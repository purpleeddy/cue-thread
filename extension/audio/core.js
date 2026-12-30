const encoder = new TextEncoder();
const decoder = new TextDecoder();
const CAPACITY = 65536;

export function rules(core, target) {
  const en = target === 'en';
  const buffer = n => new Uint8Array(core.memory.buffer, core.buffer(), n);
  function write(bytes, offset = 0) {
    if (bytes.length + offset > CAPACITY) throw Error('Caption size limit exceeded');
    buffer(bytes.length + offset).set(bytes, offset);
    return offset + bytes.length;
  }
  function read(n) {
    if (!n) throw Error('Invalid caption');
    return decoder.decode(buffer(n));
  }
  return {
    maxUtterance: core.max_utterance_ms(),
    frame(pcm, at, flush, id) {
      write(new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength));
      return core.frame(at, pcm.length, flush, id);
    },
    silence: () => core.trailing_silence(),
    samples(count) {
      const pcm = new Int16Array(core.memory.buffer, core.samples(), count);
      const audio = new Float32Array(count);
      for (let i = 0; i < count; i++) audio[i] = pcm[i] / 32768;
      return audio;
    },
    assemble({ text = '', id = 0, start = 0, end, mode }) {
      const n = write(encoder.encode(text));
      return JSON.parse(read(core.assemble(n, id, start, end, en, mode)));
    },
    normalize(source) {
      const n = core.normalize(write(encoder.encode(source)), en);
      return { input: read(Math.abs(n)), direct: n < 0 };
    },
    retry(input) {
      const n = !en && core.currency_retry(write(encoder.encode(input)));
      return n ? JSON.parse(read(n)) : null;
    },
    measurementsChanged(previous, current) {
      if (previous === current) return false;
      const left = encoder.encode(previous), right = encoder.encode(current);
      // Two valid captions may exceed the shared buffer together. Clear conservatively.
      if (left.length + right.length > CAPACITY) return true;
      const n = write(left);
      return !!core.measurements_changed(n, write(right, n));
    },
    checked(source, translation) {
      const n = write(encoder.encode(source));
      const size = core.check_translation(n, write(encoder.encode(translation), n), en);
      return size < 0 ? '' : size > 0 ? read(size) : translation;
    }
  };
}
