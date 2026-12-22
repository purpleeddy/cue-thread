// Real tab capture in a disposable Chrome for Testing profile.
const { chromium } = require('playwright');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const { execFileSync } = require('node:child_process');
const assert = require('node:assert/strict');
const standalone = process.argv[2] === '--standalone';
const korean = process.env.KOREAN_PCM;

async function run(root) {
  const extension = path.join(root, 'extension');
  const profile = path.join(root, 'user');
  const hosts = path.join(profile, 'NativeMessagingHosts');
  fs.cpSync(process.env.EXTENSION || 'extension', extension, { recursive: true });
  // Playwright's --mute-audio also silences tabCapture on macOS. Mute
  // only the return path in this disposable copy of the extension.
  const audio = path.join(extension, 'audio/stream.js');
  const playback = 'playback = new AudioContext();';
  const stream = fs.readFileSync(audio, 'utf8');
  assert.ok(stream.includes(playback));
  fs.writeFileSync(audio, stream.replace(playback, "playback = new AudioContext({ sinkId: { type: 'none' } });"));
  const origin = execFileSync('python3', ['support/chrome-host.py', 'origin'], { encoding: 'utf8' }).trim();
  const id = new URL(origin).hostname;
  if (standalone && process.argv[3]) {
    // Chrome for Testing can lack component downloads. Reuse only the test
    // language pack prepared by translation.cjs in branded Chrome.
    const fixture = path.resolve(process.argv[3], 'profile');
    const { on_device_translation } = JSON.parse(fs.readFileSync(path.join(fixture, 'Local State')));
    fs.mkdirSync(profile, { recursive: true });
    fs.cpSync(path.join(fixture, 'TranslateKit'), path.join(profile, 'TranslateKit'), { recursive: true });
    const language = JSON.stringify({ on_device_translation }, (_, value) =>
      typeof value === 'string' && value.startsWith(fixture + path.sep)
        ? path.join(profile, path.relative(fixture, value)) : value);
    fs.writeFileSync(path.join(profile, 'Local State'), language);
  }
  if (!standalone) {
    fs.mkdirSync(hosts, { recursive: true });
    const name = 'com.cuethread.chrome';
    fs.writeFileSync(path.join(hosts, name + '.json'), JSON.stringify({
      name, description: 'CueThread test', type: 'stdio',
      path: fs.realpathSync(process.argv[2]), allowed_origins: [origin]
    }));
    const file = path.join(extension, 'manifest.json');
    const manifest = JSON.parse(fs.readFileSync(file));
    manifest.permissions.push('nativeMessaging');
    manifest.optional_permissions = ['scripting'];
    fs.writeFileSync(file, JSON.stringify(manifest));
  }
  fs.appendFileSync(path.join(extension, 'background.js'), `
    globalThis.qa = {
      async start({standalone, target}) {
        await loaded;
        selected = (await chrome.tabs.query({active:true,lastFocusedWindow:true}))[0].id;
        state.connected = !standalone;
        if (!panels.size) panels.add({postMessage(message) {
          if (message.type === 'caption' && message.target_text) qa.first ??= Date.now();
        }});
        qa.first = null;
        await start({type:'start', target, preferApp:!standalone, model:'auto', speakers:true});
      },
      read: () => ({...state, first:qa.first, rows:[...rows.values()]}), stop, dropHost
    };`);
  const browser = await chromium.launchPersistentContext(profile, {
    executablePath: process.env.CHROME_FOR_TESTING || chromium.executablePath(),
    env: !standalone && process.env.SPEAKERS === '0'
      ? { ...process.env, CUETHREAD_SPEAKER_HOME: path.join(root, 'no-speaker-model') }
      : process.env,
    headless: true, ignoreDefaultArgs: ['--mute-audio','--disable-component-update','--disable-background-networking'],
    args: ['--disable-extensions-except=' + extension, '--load-extension=' + extension,
      '--allowlisted-extension-id=' + id, '--autoplay-policy=no-user-gesture-required']
  });
  try {
    const sw = browser.serviceWorkers()[0] || await browser.waitForEvent('serviceworker', { timeout: 6000 });
    const page = browser.pages()[0];
    if (standalone) {
      await page.goto(new URL('audio/stream.html',sw.url()).href);
      await page.evaluate(both => {
        const button = document.createElement('button');
        button.textContent = 'Prepare';
        button.onclick = () => {
          window.prepared = Promise.all((both ? ['ko','en'] : ['ko']).map(targetLanguage =>
            Translator.create({sourceLanguage:targetLanguage === 'ko' ? 'en' : 'ko', targetLanguage})
              .then(t => t.destroy())));
        };
        document.body.append(button);
      }, !!korean);
      await page.click('button');
      await page.evaluate(() => Promise.race([window.prepared,
        new Promise((_, reject) => setTimeout(() => reject(Error('Translator setup timed out')), 120000))]));
    }
    await page.route('http://localhost:8384/**', r => r.fulfill({ contentType:'text/html', body:'test' }));
    await page.goto('http://localhost:8384/');
    // App translation must work on a fresh profile without Chrome model downloads.
    if (!standalone) await browser.setOffline(true);
    async function until(phase) {
      for (let n = 0; n < (standalone ? 1200 : 180); n++) {
        const state = await sw.evaluate(() => qa.read());
        assert.equal(state.message, '');
        if (state.phase === phase) return state;
        assert.notEqual(state.phase, 'stopped');
        await new Promise(resolve => setTimeout(resolve, 250));
      }
      throw Error('Timed out waiting for ' + phase);
    }
    let model;
    async function capture(target, input) {
      const started = Date.now();
      await sw.evaluate(options => qa.start(options), { standalone, target });
      const live = await until('live');
      assert.equal(live.engine, standalone ? 'chrome' : 'app');
      assert.equal(live.target, target);
      assert.deepEqual(live.rows, []);
      if (standalone) {
        assert.ok(['small','base'].includes(live.model));
        model ??= live.model;
        assert.equal(live.model, model);
      } else assert.equal(live.model, undefined);
      const ready = Date.now();
      console.log({engine:live.engine, model, target, ready_ms:ready - started});
      if (input) {
        await page.evaluate(async bytes => {
          const context = new AudioContext();
          const data = new Int16Array(Uint8Array.from(atob(bytes), c => c.charCodeAt(0)).buffer);
          const source = context.createBufferSource();
          source.buffer = context.createBuffer(1, data.length, 16000);
          source.buffer.copyToChannel(Float32Array.from(data, x => x / 32768), 0);
          source.connect(context.destination);
          await new Promise(resolve => { source.onended = resolve; source.start(); });
          await context.close();
        }, fs.readFileSync(input, 'base64'));
      }
      await sw.evaluate(() => qa.stop());
      const result = await until('stopped');
      await sw.evaluate(() => qa.dropHost());
      if (!input) return;
      const rows = result.rows.filter(row => row.final);
      assert.equal(rows.length, result.rows.length);
      assert.ok(result.first);
      console.log({final:rows.length, first_ms:result.first - ready});
      const source = target === 'ko' ? /[a-z]/i : /[가-힣]/u;
      const translated = target === 'ko' ? /[가-힣]/u : /[a-z]/i;
      assert.ok(rows.some(row => source.test(row.source_text) && translated.test(row.target_text)
        && row.source_text !== row.target_text));
      if (standalone || process.env.SPEAKERS === '1') {
        const speaker = rows.find(row => row.speaker_profile)?.speaker_profile;
        assert.ok(speaker?.name && speaker.id && speaker.color < 8 && speaker.avatar < 12);
      } else if (process.env.SPEAKERS === '0') {
        assert.ok(rows.every(row => !row.speaker_profile));
      }
    }
    await capture('ko', 'support/sample.pcm');
    // Repeat offline to catch both a missing cache and a stale language direction.
    if (standalone) await browser.setOffline(true);
    if (korean || standalone) await capture(korean ? 'en' : 'ko', korean);
  } finally {
    await browser.close();
  }
}
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'cue-native-'));
run(root).finally(() => fs.rmSync(root, { recursive:true, force:true }))
  .catch(error => { console.error(error); process.exitCode = 1; });
