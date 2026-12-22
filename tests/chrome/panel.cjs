// Run against extension/ or an unpacked ZIP. The temporary profile never captures audio.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { chromium } = require('playwright');

const root = path.resolve(process.argv[2] || 'extension');
const panel = path.join(root, 'panel/index.html');
for (const asset of ['tokens.css', 'controls.css', 'welcome.css', 'welcome.js', 'caption-render.js', 'caption-render.css']) {
  assert.ok(fs.readFileSync(path.join('ui', asset)).equals(fs.readFileSync(path.join(root, 'panel', asset))),
    'Rebuild the panel to pick up ' + asset);
}

async function checkSidePanel(browser) {
  const sw = browser.serviceWorkers()[0] || await browser.waitForEvent('serviceworker', { timeout: 6000 });
  const page = browser.pages()[0];
  await page.goto(new URL('audio/stream.html', sw.url()).href);
  // A loader can pass localhost replay but fail under the extension's CSP.
  if (fs.existsSync(path.join(root, 'asr/whisper-node.wasm'))) {
    assert.equal(await page.evaluate(async () => {
      const { default: initialize } = await import('/asr/whisper-node.js');
      return typeof (await initialize()).__wasm_transcribe;
    }), 'function');
  }
  // Opening the real side panel requires a click in an extension view.
  await page.evaluate(async () => {
    const { id } = await chrome.windows.getCurrent();
    const button = document.createElement('button');
    button.onclick = () => chrome.sidePanel.open({ windowId: id });
    button.textContent = 'Open panel';
    document.body.append(button);
  });
  await page.getByRole('button', { name: 'Open panel' }).click();
  await page.waitForFunction(() => chrome.extension.getViews().some(view =>
    view.document.querySelector('#wave-mark path') && view.document.getElementById('title')?.textContent));
  assert.equal(await sw.evaluate(async () => (await chrome.runtime.getContexts({contextTypes:['SIDE_PANEL']})).length), 1);
  const result = await page.evaluate(() => {
    const view = chrome.extension.getViews().find(v => v.location.pathname === '/panel/index.html');
    const find = selector => view.document.querySelector(selector);
    const size = selector => view.getComputedStyle(find(selector)).fontSize;
    return {
      fonts: ['#target','#action','h1','#hint'].map(size),
      original: find('#original').checked, version: find('#version').textContent,
      width: view.innerWidth, status: find('#status').textContent,
      hint: find('#hint').textContent, title: find('#title').textContent,
      animate: view.document.hasFocus() && !view.matchMedia('(prefers-reduced-motion: reduce)').matches,
      path: find('#wave-input path').getAttribute('d')
    };
  });
  if (result.animate) {
    await page.waitForFunction(path => {
      const panel = chrome.extension.getViews().find(v => v.location.pathname === '/panel/index.html');
      return panel.document.querySelector('#wave-input path').getAttribute('d') !== path;
    }, result.path, { timeout: 2000 });
  }
  assert.deepEqual(result.fonts, ['13px', result.width > 350 ? '14px' : '13px', '24px', '15px']);
  assert.ok(result.original);
  assert.equal(result.version, 'CueThread ' + JSON.parse(fs.readFileSync(path.join(root,'manifest.json'))).version);
  assert.match(result.status, /Chrome/);
  assert.equal(result.title, '실시간 번역');
  assert.match(result.hint, /이 탭/);
}

async function checkPreview(browser) {
  const page = await browser.newPage();
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto(pathToFileURL(panel).href);
  const strand = page.locator('#wave-input path').first();
  const still = await strand.getAttribute('d');
  for (const language of ['en', 'ko']) {
    for (const theme of ['dark', 'light']) {
      await page.click('#settings');
      await page.selectOption('#language', language);
      await page.selectOption('#theme', theme);
      await page.click('#close');
      assert.equal(await page.textContent('#title'), language === 'ko' ? '실시간 번역' : 'Live translation');
      for (const [width, height] of [[260,360], [300,410], [335,600], [360,640], [382,690], [480,780]]) {
        await page.setViewportSize({ width, height });
        const issues = await page.evaluate(theme => {
          const issues = [];
          const find = selector => document.querySelector(selector);
          if (getComputedStyle(document.documentElement).colorScheme !== theme) issues.push('theme');
          if (find('header strong').offsetHeight > 26) issues.push('wrapped brand');
          for (const selector of ['body', '#bar', '#target', '#model', '#empty', 'footer', '#action']) {
            const node = find(selector);
            if (node.scrollWidth > node.clientWidth || node.scrollHeight > node.clientHeight) issues.push(selector);
          }
          if (find('#settings').getBoundingClientRect().right > innerWidth) issues.push('settings button');
          if (find('#action').getBoundingClientRect().top < find('main').getBoundingClientRect().bottom)
            issues.push('translation controls');
          const wave = find('.welcome-wave').getBoundingClientRect();
          const logo = find('#wave-mark').getBoundingClientRect();
          if (Math.abs(logo.x + logo.width / 2 - innerWidth / 2) > 5 ||
              Math.abs(wave.height - .3 * wave.width) > 1 || wave.bottom > find('h1').getBoundingClientRect().top)
            issues.push('artwork');
          for (const part of ['input','output','mark']) {
            if (document.querySelectorAll('#wave-' + part + ' path').length !== 96) issues.push(part);
          }
          const settings = find('dialog');
          settings.showModal();
          if (settings.scrollWidth > settings.clientWidth) issues.push('settings');
          settings.close();
          return issues;
        }, theme);
        assert.deepEqual(issues, [], [language, theme, width, height].join(' '));
      }
      await page.setViewportSize({ width: 300, height: 470 });
      for (const selector of ['#target','#model']) {
        await page.click(selector);
        const labelsFit = await page.locator(selector).evaluate(node => node.matches(':open')
          && Array.from(node.options).every(o => o.clientWidth && o.scrollWidth <= o.clientWidth
            && o.getBoundingClientRect().left >= 0 && o.getBoundingClientRect().right <= innerWidth));
        assert.ok(labelsFit, selector + ' menu');
        await page.keyboard.press('Escape');
      }
      await page.selectOption('#model','small');
      assert.equal(await page.textContent('#model-label'), 'Small');
      await page.selectOption('#model','auto');
      await page.selectOption('#target','en');
      assert.equal(await page.textContent('#route-label'), language === 'ko' ? '영어로 번역' : 'Translate to English');
      await page.selectOption('#target','ko');
    }
  }
  assert.equal(await strand.getAttribute('d'), still);
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await page.reload();
  await page.click('#action');
  const paused = await strand.getAttribute('d');
  await page.waitForSelector('#timeline article', { timeout: 5000 });
  assert.equal(await page.isVisible('.welcome-wave'), false);
  assert.equal(await strand.getAttribute('d'), paused);
  await page.click('#action');
  await checkCaptions(page);
}

async function checkCaptions(page) {
  await page.setViewportSize({ width: 340, height: 660 });
  const post = event => page.evaluate(event => receive(event),event);
  await post({type:'state',phase:'preparing',engine:'chrome',download:{name:'small',loaded:75000000,size:264464607}});
  assert.equal(await page.textContent('#hint'),'Whisper Small · 75 / 264 MB');
  assert.ok(await page.locator('progress').evaluate(p => p.value > .28 && p.value < .29));
  await post({type:'state',phase:'stopped',download:null});
  const row = { type:'caption', id:'1', revision:1, start_ms:1000, end_ms:3100, final:false,
    source_text:'Meet me at the library at 3.', target_text:'3시에 도서관에서 만나요.',
    speaker_profile:{ id:'1', name:'아늑한 잎새', avatar:0, color:7 } };
  await post({ type:'state', phase:'live', target:'ko', engine:'chrome', model:'small',
    startedAt:Date.now()-12300, rows:[row] });
  assert.match(await page.textContent('#elapsed'), /^00:1[23]$/);
  assert.equal(await page.textContent('#record-label'), '번역 중지');
  assert.equal(await page.textContent('#model-label'), 'Small');
  assert.ok(await page.isDisabled('#model'));
  assert.ok(await page.isDisabled('#target'));
  assert.ok(await page.isVisible('article .caption-state'));
  assert.ok(await page.locator('article').evaluate(row =>
    row.querySelector('time').getBoundingClientRect().right < row.querySelector('.caption-text').getBoundingClientRect().left));
  const speaker = page.locator('article .speaker-name').first();
  const change = page.locator('article .caption-change');
  assert.equal(await speaker.textContent(), '아늑한 잎새');
  assert.ok(await page.locator('article .speaker-avatar use').evaluate(use=>use.getBBox().width > 14));
  assert.equal(await change.count(), 0);
  await post({ ...row, revision:2, target_text:'' });
  assert.equal(await page.textContent('article div'), row.target_text);
  const revised = { ...row, source_text:'Meet me at the library at 4.', target_text:'4시에 도서관에서 만나요.' };
  await post({ ...revised, revision:3 });
  assert.deepEqual(await change.allTextContents(), ['4']);
  await change.evaluate(span=>window.activePiece=span);
  await post({ ...revised, revision:4, target_text:revised.target_text+' 내일요.' });
  const latest = { ...revised, revision:5, target_text:revised.target_text+' 내일요.', final:true,
    speaker_profile:{id:'2',name:'선선한 블루베리',avatar:1,color:5} };
  await post(latest);
  assert.equal(await page.isVisible('article .caption-state'),false);
  await post({ ...row, revision:2 });
  assert.ok(await change.evaluate(span=>span===window.activePiece));
  assert.equal(await speaker.textContent(),'선선한 블루베리');
  await page.click('#settings');
  await page.selectOption('#language','en');
  const overflow = await page.locator('dialog').evaluate(node=>node.scrollWidth-node.clientWidth);
  assert.equal(overflow,0);
  await page.click('#close');
  assert.equal(await speaker.textContent(),'Breezy Blueberry');
  assert.ok(await change.evaluate(span=>span===window.activePiece));
  await post({ ...row, id:'2', start_ms:5000, speaker_profile:null, speaker:'Mic' });
  assert.equal(await page.locator('article:last-child .speaker-avatar').isVisible(),false);
  assert.equal(await change.count(),1);
  await change.waitFor({state:'detached',timeout:4000});
  assert.equal(await page.locator('article div').first().textContent(),latest.target_text);
  await post({ ...row, id:'2', revision:2, target_text:'', final:true, speaker_profile:null });
  assert.equal(await page.locator('article:last-child div').textContent(),'');
  assert.ok(await page.locator('article:last-child p').isVisible());
  await post({type:'remove',id:'2',revision:3});
  await post({ ...row, id:'2', revision:1 });
  assert.equal(await page.locator('article').count(),1);
  await post({type:'state',phase:'live',target:'en',rows:[]});
  const english = { ...row, target_text:'Ship it on Friday.', source_text:'금요일에 출시해요.' };
  await post(english);
  await post({...english,revision:2,target_text:'Ship it on Monday.'});
  assert.deepEqual(await change.allTextContents(),['Monday']);
  await post({...english,revision:3,target_text:'',clear_translation:true});
  assert.equal(await change.count(),0);
  await post({...english,revision:4,target_text:'<script>Data</script>'});
  assert.equal(await page.locator('article script').count(),0);
  await post({type:'state',phase:'live',target:'ko',rows:[]});
  await page.uncheck('#original');
  await post({...row, target_text:''});
  assert.equal(await page.isVisible('article p'), false);
  await post({...row, revision:2, target_text:'예산은…'});
  await post({...row, revision:3, target_text:'예산은 300만 원이에요.'});
  assert.equal(await change.count(), 0);
  await post({...row, revision:4, target_text:'예산은 350만 원이에요.'});
  assert.deepEqual(await change.allTextContents(), ['350']);
  await post({...row, revision:5, target_text:'', final:true});
  assert.ok(await page.isVisible('article p'));
  assert.ok(await page.isVisible('.review'));
  assert.equal(await change.count(),0);

  const history = Array.from({length:500}, (_,i) => ({
    ...row, id:String(i), start_ms:i*4000, end_ms:i*4000+3600, final:true,
    target_text:row.target_text.repeat(1+i%4)
  }));
  await post({type:'state', phase:'live', rows:history});
  const list = page.locator('#timeline');
  const scroll = () => list.evaluate(async element => {
    for (let i=0; i<4; i++) await new Promise(resolve=>requestAnimationFrame(resolve));
    return Math.round(element.scrollHeight-element.clientHeight-element.scrollTop);
  });
  assert.equal(await scroll(),0);
  await list.evaluate(element => { element.scrollTop = element.scrollHeight / 2; });
  await page.waitForSelector('#latest:visible');
  await scroll();
  const position = await list.evaluate(element=>element.scrollTop);
  await post({...row,id:'500',start_ms:2000000});
  assert.equal(await list.evaluate(element=>element.scrollTop),position);
  await page.click('#latest');
  assert.equal(await scroll(),0);
  assert.equal(await page.locator('article').count(),501);
}

(async () => {
  const browser = await chromium.launchPersistentContext('', {
    executablePath: process.env.CHROME_FOR_TESTING || chromium.executablePath(),
    headless: true, locale: 'ko-KR',
    args: ['--disable-extensions-except=' + root, '--load-extension=' + root]
  });
  try {
    await checkSidePanel(browser);
    await checkPreview(browser);
    console.log('Chrome side panel, 24 preview layouts, language and model menus, localized speakers and live revisions passed.');
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
