// Use a fresh Chrome for Testing profile. Optional fixture: mono PCM16 WAV plus timed turns.
const assert = require('node:assert/strict');
const { chromium } = require('playwright');
const { execFileSync } = require('node:child_process');
const path = require('node:path');
const fs = require('node:fs');

const root = path.resolve(process.env.EXTENSION || 'extension');

async function run() {
  const browser = await chromium.launchPersistentContext('', {
    executablePath: process.env.CHROME_FOR_TESTING || chromium.executablePath(),
    headless: true,
    args: ['--disable-extensions-except=' + root, '--load-extension=' + root]
  });
  try {
    const page = browser.pages()[0];
    page.on('console', msg => console.log(msg.text().slice(0, 200)));
    page.on('pageerror', console.error);
    const sw = browser.serviceWorkers()[0] || await browser.waitForEvent('serviceworker', { timeout: 8000 });
    await page.goto(new URL('audio/stream.html', sw.url()).href);
    const sample = fs.readFileSync('support/sample.pcm');
    const samples = [];
    const turns = process.argv[3] && JSON.parse(fs.readFileSync(process.argv[3]));
    if (turns) {
      const pcm = execFileSync('python3',['-c',
        "import sys,wave; w=wave.open(sys.argv[1]); assert (w.getframerate(),w.getnchannels(),w.getsampwidth())==(16000,1,2);sys.stdout.buffer.write(w.readframes(w.getnframes()))",
        process.argv[2]],{ maxBuffer: 64*1024*1024 });
      for (const {start,end} of turns) samples.push({ pcm:pcm.subarray(start*32,end*32), end });
    }
    const analyze = clips => page.evaluate(async clips => {
      const worker = new Worker('../speaker/worker.js', { type: 'module' });
      function next() {
        return new Promise((resolve,reject) => {
          const timer = setTimeout(()=>reject(Error('Speaker worker timed out')),15000);
          worker.onmessage = ({data}) => {
            clearTimeout(timer);
            if (data.error) reject(Error('Speaker worker failed'));
            else resolve(data);
          };
          worker.onerror = event => reject(Error(event.message));
        });
      }
      try {
        const ready = await next();
        if (!ready.ready) throw Error('Speaker model did not load');
        let previewMs = ready.previewMs;
        let id = 0;
        const rows = [];
        for (const clip of clips) {
          const pcm = new Int16Array(Uint8Array.from(atob(clip.bytes), c=>c.charCodeAt(0)).buffer);
          const started = performance.now();
          id++;
          let preview;
          if (clip.end && pcm.length > previewMs * 16) {
            const opening = pcm.slice(0,previewMs * 16);
            worker.postMessage({id,end:clip.end - pcm.length/16 + previewMs,pcm:opening,final:false}, [opening.buffer]);
            preview = (await next()).profile;
          }
          worker.postMessage({id,end:clip.end || id*12000,pcm,final:true},[pcm.buffer]);
          const response = await next();
          previewMs = response.previewMs;
          const {profile,recovered} = response;
          if (recovered) rows[recovered-1].profile = profile;
          rows.push({profile,preview,ms:Math.round(performance.now()-started)});
        }
        return rows;
      } finally { worker.terminate(); }
    }, clips.map(({pcm,end}) => ({bytes:pcm.toString('base64'),end})));
    const rows = await analyze([{pcm:Buffer.alloc(32000 * 4)},{pcm:sample},{pcm:sample}]);
    console.log('Speaker worker',rows.map(r=>[r.profile?.id ?? '-',r.ms]));
    assert.equal(rows[0].profile,null);
    assert.ok(rows[1].profile?.name);
    assert.deepEqual(rows[1].profile,rows[2].profile);
    if (turns) {
      // The smoke-test speaker must not be part of the challenge session.
      const labels = await analyze(samples);
      const ids = new Map();
      let same=0, switches=0, mixed=0, previews=0, unknown=0;
      turns.forEach(({kind,a},i)=>{
        const id = labels[i].profile?.id;
        if (kind !== 'switch' && id) {
          if (ids.has(a)) assert.equal(ids.get(a),id);
          ids.set(a,id);
          if (kind === 'same') same++;
        }
        if (kind === 'enroll' && !id) unknown++;
        if (kind === 'switch') {
          switches++;
          if (id) mixed++;
          if (labels[i].preview) previews++;
        }
      });
      assert.ok(ids.size > 1 && new Set(ids.values()).size === ids.size);
      assert.ok(same > 0);
      assert.equal(unknown, 0, 'missing enrollment');
      assert.equal(mixed, 0, 'a handoff must not be attributed to one person');
      console.log({same,switches,mixed,previews,unknown});
    }
  } finally { await browser.close(); }
}
run().catch(e=>{console.error(e);process.exitCode=1});
