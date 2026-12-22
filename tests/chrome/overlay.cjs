// A throwaway copy has access only to a local test page. Never capture the user's tab.
const assert = require('node:assert/strict');
const { chromium } = require('playwright');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');

async function check(root) {
  const extension = path.join(root,'extension');
  fs.cpSync(path.resolve(process.argv[2] || 'extension'), extension, {recursive:true});
  const file = path.join(extension,'manifest.json');
  const manifest = JSON.parse(fs.readFileSync(file));
  manifest.host_permissions = ['http://localhost/*'];
  manifest.permissions.push('scripting');
  manifest.optional_permissions = ['nativeMessaging'];
  fs.writeFileSync(file,JSON.stringify(manifest));
  fs.appendFileSync(path.join(extension,'background.js'), `
    globalThis.test = {
      async mount() {
        await loaded;
        const [tab] = await chrome.tabs.query({active:true,lastFocusedWindow:true});
        session = {tab:tab.id};
        state.phase = 'live';
        await command({type:'overlay',enabled:true,language:'ko',original:true,size:22,opacity:.8});
      },
      caption, command, clearOverlay
    };`);
  const context = await chromium.launchPersistentContext(path.join(root,'profile'),{
    executablePath:process.env.CHROME_FOR_TESTING || chromium.executablePath(), headless:true,
    args:['--disable-extensions-except='+extension,'--load-extension='+extension]
  });
  try {
    const page = context.pages()[0];
    const sw = context.serviceWorkers()[0] || await context.waitForEvent('serviceworker',{timeout:6000});
    await page.route('http://localhost:8384/**',r=>r.fulfill({contentType:'text/html',body:'video'}));
    await page.goto('http://localhost:8384/');
    await sw.evaluate(()=>test.mount());
    const frame = page.frames().find(frame=>frame.url().includes('overlay/frame.html'));
    assert.ok(frame,'overlay iframe');
    const get = sel=>frame.locator(sel);
    const post = row=>sw.evaluate(row=>test.caption(row),row);
    const row = {type:'caption',id:'1',revision:1,final:false,start_ms:0,end_ms:2600,
      speaker_profile:{id:'1',name:'아늑한 잎새',avatar:0,color:7},
      source_text:'The meeting is at 5.', target_text:'회의는 5시입니다.'};
    await post(row);
    await get('.speaker-name').waitFor({timeout:3000});
    assert.equal(await get('.speaker-name').textContent(),'아늑한 잎새');
    assert.ok(await get('.speaker-avatar use').evaluate(use=>use.getBBox().width>12));
    assert.equal(await page.textContent('body'),'video');
    await post({...row,revision:2,target_text:''});
    assert.equal(await get('#translation').textContent(),row.target_text);
    await post({...row,revision:3,target_text:'회의는 7시입니다.',source_text:'The meeting is at 7.'});
    await get('.caption-change').waitFor({timeout:2000});
    assert.equal(await get('.caption-change').textContent(),'7');
    await sw.evaluate(()=>test.command({type:'overlay',enabled:true,language:'en',original:false,size:30,opacity:.9}));
    await frame.waitForFunction(()=>document.documentElement.lang==='en');
    assert.equal(await get('.speaker-name').textContent(),'Cozy Leaf');
    assert.equal(await get('#source').textContent(),'');
    await post({...row,id:'2',revision:4,start_ms:3000,speaker_profile:null});
    await get('#voice').waitFor({state:'hidden',timeout:2000});
    assert.equal(await get('.caption-change').count(),0);
    await post({...row,id:'2',revision:5,start_ms:3000,final:true,target_text:'',speaker_profile:null});
    await frame.waitForFunction(()=>document.getElementById('translation').textContent==='Check original');
    assert.equal(await get('#source').textContent(),row.source_text);
    await sw.evaluate(()=>test.clearOverlay());
    console.log('Isolated overlay, speaker, correction, language and review checks passed.');
  } finally { await context.close(); }
}

const root = fs.mkdtempSync(path.join(os.tmpdir(),'cue-overlay-'));
check(root).finally(()=>fs.rmSync(root,{recursive:true,force:true})).catch(error=>{
  console.error(error);
  process.exitCode=1;
});
