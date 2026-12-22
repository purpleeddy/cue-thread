// Run with Playwright and branded Chrome. Uses synthetic text and an isolated profile.
const fs = require('node:fs'), path = require('node:path');
const dir = process.argv[2];
fs.mkdirSync(dir,{recursive:true});
const pairs = [
['Do not deploy version 0.1.2 until QA approves it.','QA 승인 전에는 버전 0.1.2를 배포하지 마세요.'],
['The budget is 150 million won, not yen.','예산은 엔화가 아니라 일억 오천만 원입니다.'],
['We rolled back the patch.','패치를 롤백했습니다.'],
['Did it fix the outage?','그걸로 장애가 해결됐나요?'],
['No, the cache is still stale.','아니요, 캐시에 여전히 예전 데이터가 남아 있어요.'],
['Latency dropped from 320 ms to 80 ms.','지연 시간이 320밀리초에서 80밀리초로 줄었습니다.'],
['Do not delete the backup.','백업은 삭제하면 안 됩니다.'],
['The error rate rose by 0.5 percentage points.','오류율이 0.5퍼센트포인트 올랐습니다.'],
['Merge the pull request after the build passes.','빌드가 통과하면 풀 리퀘스트를 병합하세요.'],
['We have fifteen minutes, not fifty.','오십 분이 아니라 십오 분 남았어요.'],
['The release was not delayed.','출시가 늦어진 건 아닙니다.'],
['It costs $3.25 per user per month.','한 명당 매월 3.25달러입니다.']
];
for (const [i,target] of ['ko','en'].entries()) {
 const list=pairs.map((p,index)=>({text:p[i],start_ms:index*3400,end_ms:index*3400+3000}));
 fs.writeFileSync(path.join(dir,target+'.jsonl'),list.map(x=>JSON.stringify(x)).join('\n')+'\n');
}
if (process.argv.includes('--inputs')) process.exit();
const {chromium}=require('playwright');
(async()=>{
 const context=await chromium.launchPersistentContext(path.resolve(dir,'profile'),{channel:'chrome',headless:true,ignoreDefaultArgs:['--disable-component-update','--disable-background-networking'],args:['--no-first-run']});
 try {
 const page=await context.newPage();
 await page.route('http://localhost:5489/**',r=>r.fulfill({contentType:'text/html',body:'<button>prepare</button>'}));
 await page.goto('http://localhost:5489/');
 page.on('console',m=>console.log(m.text()));
 for(const [i,target] of ['ko','en'].entries()){
 await page.evaluate(({target,lines})=>{
 document.querySelector('button').onclick=()=>{window.result=(async()=>{
 const tr=await Translator.create({sourceLanguage:target==='ko'?'en':'ko',targetLanguage:target,monitor:m=>m.addEventListener('downloadprogress',e=>console.log('download',e.loaded))});
 const rows=[];
 for(const text of lines){const start=performance.now();const translation=await tr.translate(text);rows.push({text,translation,ms:performance.now()-start})}
 tr.destroy();return rows;})();};
 },{target,lines:pairs.map(p=>p[i])});
 await page.click('button');
 const result=await page.evaluate(()=>Promise.race([window.result,new Promise((_,reject)=>setTimeout(()=>reject(Error('Download timed out')),150000))]));
 fs.writeFileSync(path.join(dir,'chrome-'+target+'.json'),JSON.stringify(result,null,2));
 console.log(result);
 }
 }finally{await context.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
