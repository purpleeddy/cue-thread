// One capture, one detector. Embeddings and voice history stay in this worker.
import * as ort from './ort.wasm.bundle.min.mjs';

ort.env.wasm.numThreads = 1;
ort.env.wasm.proxy = false;
ort.env.wasm.wasmPaths = { wasm: new URL('ort-wasm-simd-threaded.wasm', import.meta.url).href };

const decoder = new TextDecoder();
let core, identify, session;

async function embed(features, frames, output) {
  const values = new Float32Array(core.memory.buffer, features, frames * 80);
  const feats = new ort.Tensor('float32', values, [1, frames, 80]);
  const { embs } = await session.run({ feats });
  if (embs.data.length !== 256 || !embs.data.every(Number.isFinite)) return 0;
  new Float32Array(core.memory.buffer, output, 256).set(embs.data);
  return 1;
}

async function open() {
  const { instance } = await WebAssembly.instantiateStreaming(fetch('voices.wasm'), {
    voice: { embed: new WebAssembly.Suspending(embed) }
  });
  core = instance.exports;
  identify = WebAssembly.promising(core.identify);
  session = await ort.InferenceSession.create(new URL('wespeaker.onnx', import.meta.url).href, {
    executionProviders: ['wasm']
  });
  postMessage({ ready: true, minimum: core.minimum_ms(), previewMs: core.preview_ms() });
}

onmessage = async ({ data: { id, end, final, pcm } }) => {
  try {
    const ptr = core.audio(pcm.length);
    if (!ptr) throw Error('Invalid speaker window');
    new Int16Array(core.memory.buffer, ptr, pcm.length).set(pcm);
    const length = await identify(id, end, final);
    if (!length) throw Error('Speaker analysis failed');
    const bytes = new Uint8Array(core.memory.buffer, core.response(), length);
    const [profile, recovered] = JSON.parse(decoder.decode(bytes));
    postMessage({ id, profile, recovered, previewMs: core.preview_ms() });
  } catch {
    postMessage({ error: true });
  }
};

open().catch(() => postMessage({ error: true }));
