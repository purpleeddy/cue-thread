const CACHE = 'cue-thread-whisper-v1';
const REVISION = '5359861c739e955e79d9a303bcbc70fb988958b1';
const models = {
  base: ['ggml-base-q5_1.bin', 59707625, '422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898'],
  small: ['ggml-small-q8_0.bin', 264464607, '49c8fb02b65e6049d5fa6c04f81f53b867b5ec9540406812c643f177317f779f'],
};

export async function clearModels() {
  await caches.delete(CACHE);
}

async function valid(bytes, size, sha) {
  if (bytes.byteLength !== size) return false;
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
  return Array.from(digest, x => x.toString(16).padStart(2, '0')).join('') === sha;
}

async function loadModel(name, progress, signal, cachedOnly = false) {
  if (!Object.hasOwn(models, name)) throw new Error('Unknown Whisper model');
  const [file, size, sha] = models[name];
  const url = `https://huggingface.co/ggerganov/whisper.cpp/resolve/${REVISION}/${file}?download=true`;
  const cache = await caches.open(CACHE);
  const cached = await cache.match(url);
  if (cached) {
    const bytes = await cached.arrayBuffer();
    if (await valid(bytes, size, sha)) return bytes;
    await cache.delete(url);
  }
  if (cachedOnly) return null;

  progress(0, { name, loaded: 0, size });
  const response = await fetch(url, { credentials: 'omit', cache: 'no-store', signal });
  if (!response.ok) throw new Error(`Whisper model download failed (HTTP ${response.status})`);
  const reader = response.body.getReader();
  const buffer = new Uint8Array(size);
  let offset = 0;
  let reported = 0;
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    if (offset + value.length > size) {
      await reader.cancel();
      throw new Error('Unexpected Whisper model size');
    }
    buffer.set(value, offset);
    offset += value.length;
    if (offset - reported >= size / 100) {
      reported = offset;
      progress(0.9 * offset / size, { name, loaded: offset, size });
    }
  }
  if (offset !== size || !(await valid(buffer.buffer, size, sha))) {
    throw new Error('Whisper model integrity check failed');
  }
  progress(0.9);
  signal?.throwIfAborted();
  await cache.put(url, new Response(buffer));
  return buffer.buffer;
}

export function modelFor(preference, gpu, cores, memory) {
  if (preference === 'base' || preference === 'small') return preference;
  return gpu && cores >= 6 && (memory ?? 8) >= 8 ? 'small' : 'base';
}

export async function prepare(onProgress = () => {}, preference = 'auto', signal) {
  const adapter = await navigator.gpu?.requestAdapter().catch(() => null);
  const gpu = !!adapter && !adapter.info?.isFallbackAdapter;
  let name = modelFor(preference, gpu, navigator.hardwareConcurrency, navigator.deviceMemory);
  let model;
  signal?.throwIfAborted();
  onProgress(0);
  try {
    model = await loadModel(name, onProgress, signal);
  } catch (error) {
    // An offline upgrade can still use the Base model from a previous release.
    if (signal?.aborted || name !== 'small' || preference !== 'auto') throw error;
    name = 'base';
    model = await loadModel(name, onProgress, signal, true);
    if (!model) throw error;
  }
  onProgress(0.95);
  try {
    return await initialize(name, model, gpu, onProgress, signal);
  } catch (error) {
    if (!gpu || signal?.aborted) throw error;
    if (preference === 'auto') name = 'base';
    model = await loadModel(name, onProgress, signal);
    return initialize(name, model, false, onProgress, signal);
  }
}

async function initialize(name, model, gpu, onProgress, signal) {
  signal?.throwIfAborted();
  const worker = new Worker(new URL('./worker.js', import.meta.url), { type: 'module' });
  const pending = new Map();
  let sequence = 0;
  let closed = false;

  function close(error = new Error('Whisper closed')) {
    closed = true;
    worker.terminate();
    for (const job of pending.values()) job.reject(error);
    pending.clear();
  }

  worker.onerror = event => close(new Error(event.message || 'Whisper worker failed'));
  worker.onmessage = ({ data: { id, error, ...result } }) => {
    const job = pending.get(id);
    pending.delete(id);
    if (!job) return;
    if (error) job.reject(new Error(error));
    else job.resolve(result);
  };

  function request(data, transfer) {
    return new Promise((resolve, reject) => {
      if (closed) throw new Error('Whisper closed');
      const id = ++sequence;
      worker.postMessage({ id, ...data }, transfer);
      pending.set(id, { resolve, reject });
    });
  }

  const cancel = () => close(signal.reason);
  signal?.addEventListener('abort', cancel, { once: true });
  try {
    await request({ model, name, gpu }, [model]);
    onProgress(1);
    return { name, gpu, transcribe: (audio, final, turn) => request({ audio, final, turn }, [audio.buffer]), close };
  } catch (error) {
    close();
    throw error;
  } finally {
    signal?.removeEventListener('abort', cancel);
  }
}
