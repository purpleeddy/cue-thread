// Usage: node tests/chrome/replay.cjs work-dir whisper.bin [en|ko] [mono-16k-s16le.pcm]
const {chromium} = require('playwright');
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const { createHash } = require('node:crypto');
const [dir, model, target = 'ko', input = 'support/sample.pcm'] = process.argv.slice(2);
const cpu = process.env.ASR_CPU === '1';

// Run independent complete recordings through the packaged worker, without
// giving it a reference language, transcript or adjacent-turn evidence.
async function recognize(page, name, clips) {
  const results = await page.evaluate(async ({name, count}) => {
    const {prepare, clearModels} = await import('/asr/index.js');
    const asr = await prepare(() => {}, name);
    const rows = [];
    try {
      for (let i = 0; i < count; i++) {
        const response = await fetch('/clip/' + i);
        if (!response.ok) throw Error('Missing recording ' + i);
        const samples = new Int16Array(await response.arrayBuffer());
        const pcm = Float32Array.from(samples, x => x / 32768);
        const start = performance.now();
        const value = await asr.transcribe(pcm, true, 2 * i + 1);
        rows.push({result: typeof value === 'string' ? value : value.text, ms: Math.round(performance.now() - start)});
      }
      return rows;
    } finally {
      asr.close();
      await clearModels();
    }
  }, {name, count: clips.length});
  const output = path.join(dir, 'clips-' + name + '.json');
  fs.writeFileSync(output, JSON.stringify(results.map((r, i) => ({id: clips[i].id, sha: clips[i].sha, ...r}))));
  console.log({name, clips:results.length, empty:results.filter(r => !r.result).length, output});
}

(async () => {
  const clips = target === '--clips' ? JSON.parse(fs.readFileSync(input)) : null;
  if (clips) {
    if (!clips.length || new Set(clips.map(c => c.id)).size !== clips.length) throw Error('Expected distinct recordings');
    for (const clip of clips) {
      clip.pcm = path.resolve(path.dirname(input), clip.pcm);
      const bytes = fs.readFileSync(clip.pcm);
      if (!bytes.length || bytes.length % 2 || createHash('sha256').update(bytes).digest('hex') !== clip.sha) {
        throw Error('Invalid PCM or checksum for ' + clip.id);
      }
    }
  }
  const browser = await chromium.launchPersistentContext(path.resolve(dir,'profile'), {
    channel:'chrome', headless:true,
    args: cpu ? ['--disable-gpu'] : [],
    ignoreDefaultArgs:['--disable-component-update','--disable-background-networking']
  });
  // Stream the model locally. A Small model exceeds the DevTools message limit.
  const name = fs.statSync(model).size > 100000000 ? 'small' : 'base';
  const server = http.createServer((request, response) => {
    const file = request.url.slice(1);
    if (!file) {
      response.setHeader('Content-Type','text/html');
      return response.end('<button>start</button>');
    }
    let src;
    if (!clips && file === 'test') src = input;
    else if (clips && /^clip\/\d+$/.test(file)) src = clips[Number(file.slice(5))]?.pcm;
    else if (file === 'model') src = model;
    else if (/^(asr|audio|speaker)\/[a-z0-9.-]+\.(js|mjs|wasm|onnx)$/.test(file)) src = path.join(process.env.EXTENSION || 'extension',file);
    if (!src || !fs.existsSync(src)) { response.writeHead(404); return response.end(); }
    response.setHeader('Content-Type', file.endsWith('.wasm') ? 'application/wasm'
      : file.endsWith('js') ? 'text/javascript' : 'application/octet-stream');
    fs.createReadStream(src).pipe(response);
  });
  try {
    await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
    const page = await browser.newPage();
    await page.addInitScript(cpu => {
      if (cpu) Object.defineProperty(navigator, 'gpu', {value:undefined});
      const fetch = window.fetch.bind(window);
      window.fetch = (url, options) => fetch(String(url).startsWith('https://huggingface.co/') ? '/model' : url, options);
    }, cpu);
    await page.goto('http://127.0.0.1:' + server.address().port);
    if (process.env.VERBOSE) page.on('console', m => console.log(m.text()));
    if (clips) return await recognize(page, name, clips);
    const pairs = JSON.parse(fs.readFileSync(path.join(dir,'chrome-'+target+'.json')));
    await page.evaluate(({pairs,target,name,speakers})=>{
      document.querySelector('button').onclick=()=>{
        window.run=(async()=>{
          const translator=await Translator.create({targetLanguage:target,sourceLanguage:target==='en'?'ko':'en'});
          const {rules}=await import('/audio/core.js');
          const {instance}=await WebAssembly.instantiateStreaming(fetch('/audio/core.wasm'));
          const core=rules(instance.exports,target);
          const {createPipeline,translateChecked}=await import('/audio/pipeline.js');
          const checked=[];
          for (const {text} of pairs) {
            const {input:normalized,direct}=core.normalize(text);
            const output=direct ? normalized : translateChecked
              ? await translateChecked(core,translator,normalized) : await translator.translate(normalized);
            const review = !direct && (!output || !translateChecked && core.review(normalized,output));
            checked.push({text,normalized,output,direct,review});
          }
          const {prepare,clearModels}=await import('/asr/index.js');
          const asr=await prepare(()=>{},name);
          // Each replay uses an ephemeral localhost origin with a separate model cache.
          await clearModels();
          const transcribe = asr.transcribe;
          const trace = [];
          asr.transcribe=async (audio,final,turn)=>{
            const at=performance.now(), duration=audio.length/16;
            const decoded=await transcribe(audio,final,turn);
            const result=typeof decoded === 'string' ? {text:decoded} : decoded;
            trace.push({turn,duration,at:Math.round(at-start),took:Math.round(performance.now()-at),...result,final});
            return decoded;
          };
          const pcm=new Int16Array(await (await fetch('/test')).arrayBuffer());
          const start=performance.now(), rows=[];
          let failure;
          const stream=await createPipeline({asr,translator,target,speakers,emit:row=>{
            rows.push({...row,ms:Math.round(performance.now()-start)});
          },fail:error=>{failure=error}});
          for(let i=0;i<pcm.length;i+=640) {
            if (failure) throw failure;
            stream.push(pcm.slice(i,i+640));
            await new Promise(resolve=>setTimeout(resolve,start+(i+640)/16-performance.now()));
          }
          await stream.finish();
          if (failure) throw failure;
          asr.close();
          translator.destroy();
          return {checked,rows,trace,gpu:asr.gpu,audio_ms:pcm.length/16,elapsed_ms:Math.round(performance.now()-start)};
        })();
      };
    },{pairs,target,name,speakers:process.env.SPEAKERS === '1'});
    await page.click('button');
    const result=await page.evaluate(()=>window.run);
    fs.writeFileSync(path.join(dir,'replay-'+target+'.json'),JSON.stringify(result,null,2));
    const first=result.rows.find(r=>r.target_text);
    const latest=new Map();
    for (const event of result.rows) {
      if (event.type === 'remove') latest.delete(event.id);
      if (event.type === 'caption') latest.set(event.id,event);
    }
    const finals=[...latest.values()].filter(r=>r.final);
    if (cpu && result.gpu) throw Error('Expected recognition without WebGPU');
    console.log({name,gpu:result.gpu,first:first?.ms,final:finals.length,translated:finals.filter(r=>r.target_text).length,
      reviewed:result.checked.filter(r=>r.review).length});
    if (process.env.ALLOW_EMPTY !== '1' && !finals.some(row=>row.target_text)) process.exitCode=1;
  } finally {server.close();await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
