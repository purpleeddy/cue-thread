import { speeches, examples, speakers } from './examples.mjs'
import { icon as i } from './icons.mjs'

const repo = 'https://github.com/purpleeddy/cue-thread'
const docs = repo + '/blob/main/docs/'
const releases = repo + '/releases/latest'
const files = releases + '/download/'
const variants = ['signal', 'paper', 'studio']
const names = ['Signal', 'Paper', 'Studio']
const labels = [
  '빛의 움직임으로 보여주는 실시간 번역',
  '일러스트로 풀어낸 일상의 영어',
  '직접 조작하는 자막 데모',
]
const logo = `<span class="logo"><img src="./mark.svg" width="32" height="32" alt="">CueThread</span>`
const home = `<a href="#top" aria-label="CueThread 처음으로">${logo}</a>`
const dl = `<a href="#download" class="primary">${i('down')}다운로드</a>`
const movie = `<button class="watch">${i('play', 16)} 25초 데모 보기</button>`
const os = `<div class="platforms"><a class="version" href="${releases}" hidden data-version></a>${i('mac', 17)} macOS <b></b> ${i('win', 14)} Windows <b></b> ${i('ubuntu', 17)} Ubuntu</div>`
const head = `<header><div class="wrap bar">${home}
<nav id="nav"><a href="#demo">사용 예시</a><a href="#features">주요 기능</a><a href="#labs">실험실</a><a href="#faq">자주 묻는 질문</a><a href="${docs}guide.md">사용 가이드 ${i('up', 14)}</a></nav>
<div class="tools"><a class="git" aria-label="GitHub 저장소" href="${repo}">${i('github', 21)}</a>${dl}
<button class="menu" aria-label="메뉴" aria-controls="nav" aria-expanded="false">${i('menu', 24)}${i('close', 24)}</button></div>
</div></header>`
const underline = `<svg class="underline" viewBox="0 0 300 28" preserveAspectRatio="none" aria-hidden="true"><path d="M4 19Q92 1 291 11Q180 7 52 24" fill="none" stroke="currentColor" stroke-width="5" stroke-linecap="round"/></svg>`
const wave = `<span class="bars" aria-hidden="true">${Array.from({ length: 7 }, (_, n) => `<b style="--n:${n}"></b>`).join('')}</span>`
const controls = `<button class="motion" aria-label="애니메이션 일시정지">${i('pause', 15)}${i('play', 15)}</button>`
const signal = `<section class="hero">
<div class="space" aria-hidden="true"><picture><source media="(max-width:550px)" srcset="./threads-390.webp"><source media="(max-width:1000px)" srcset="./threads-800.webp"><img class="fallback" src="./threads-1440.webp" alt="" fetchpriority="high"></picture><canvas></canvas></div>
<div class="intro">
<a class="stage" href="#demo"><span data-stage>Mac용 0.1.2 미리보기</span> ${i('arrow', 15)}</a>
<h1>두 언어로 말해도,<br><em>자막은 한 언어로.</em></h1>
<p>회의와 영상을 한국어 또는 영어 자막으로 보세요.<br>내 기기에서 음성을 인식하고 실시간으로 번역합니다.</p>
<div class="actions">${dl}${movie}</div>${os}</div>
<div class="exchange"><span lang="en">${wave} Let's get started.</span><span>시작해 볼까요? ${wave}</span></div>
<div class="horizon wrap"><a href="#demo" aria-label="사용 예시로 이동">${i('chevron', 22)}</a>${controls}</div></section>`
const paper = `<section class="hero wrap"><div class="intro">
<h1>영어 회의가<br><em>한결${underline}</em> 편해집니다.</h1>
<p>해외 팀과의 회의부터 즐겨 보는 영상까지.<br>영어 원문과 한국어 자막을 나란히 읽어 보세요.</p>
<div class="actions">${dl}${movie}</div>${os}</div>
<img class="drawing" src="./listening.webp" alt="빨간 헤드폰을 쓰고 노트북 앞에서 미소 짓는 사람과 잠든 고양이" width="1429" height="1100" fetchpriority="high">
</section>`

const scenes = [
  ['video', '화상 회의'],
  ['bookOpen', '온라인 강의'],
  ['film', '해외 영상'],
]
function tabs() {
  return `<div class="tabs" role="group" aria-label="자막 예시 선택">${scenes.map(([symbol, label], n) => `<button data-scene="${n}" aria-pressed="${n === 0}">${i(symbol, 17)}${label}</button>`).join('')}</div>`
}
function player() {
  return `<div class="player">
 <div class="window">
 <div class="titlebar"><span class="lights"><b></b><b></b><b></b></span>${logo}<select aria-label="번역 언어" class="target"><option value="ko">한국어로 번역</option><option value="en">영어로 번역</option></select></div>
 <div class="options"><span class="source">한국어 + 영어</span><label><input type="checkbox" class="both"> 번역문 + 원문</label></div>
 <div class="lines">${speeches(0)}</div>
 <div class="transport"><button class="run" aria-label="예시 재생">${i('play', 18)}${i('pause', 18)}</button>
 <time>00:10</time><input type="range" aria-label="자막 예시 재생 위치" min="0" max="12" value="10" step=".1"><span>00:12</span>${wave}</div>
 </div></div>`
}
const studio = `<section class="hero wrap">
<div class="intro"><div class="eyebrow">${wave} 실시간 영어 번역</div>
<h1>영어 회의도, 영상도<br><em>한국어 자막</em>으로.</h1>
<p>영어 원문과 번역을 한 화면에서 확인하세요.<br>기기 번역에서는 음성과 자막을 외부로 보내지 않습니다.</p>
<div class="actions">${dl}${movie}</div>${os}</div>
<div id="demo" class="desktop" style="--wall:url(/studio.webp)">${player()}${tabs()}<small>자막 예시 · 무음</small></div>
</section>`

function demo(v) {
  if (v === 'studio') return ''
  if (v === 'paper')
    return `<section id="demo" class="sample wrap">${tabs()}
 <button class="sheet" aria-label="다음 예시 보기"><span lang="en">${examples[0][0][0]}</span>
 <svg viewBox="0 0 128 64" fill="none" aria-hidden="true"><path d="M4 17C101 16 96 61 63 55S60 0 118 27l-19-22m19 22-26 11" stroke="currentColor" stroke-width="3" stroke-linejoin="round" stroke-linecap="round"/></svg>
 <strong>${examples[0][0][1]}</strong></button>
 <div class="stepper"><button aria-label="이전 예시">${i('back')}</button><span>01 / 03</span><button aria-label="다음 예시">${i('arrow')}</button></div>
 </section>`
  return `<section class="demo wrap block" id="demo">
 <div class="copy"><div class="over">Mac용 0.1.2</div>
 <h2>한국어로 볼까요,<br>영어로 볼까요?</h2>
 <p>‘영어로 번역’을 선택해 보세요. 한국어 발언은 영어로 번역되고, 영어 발언은 그대로 표시됩니다.</p>
 ${tabs()}<small>자막 예시 · 무음</small></div>${player()}</section>`
}

const features = [
  [
    'shield',
    '내 컴퓨터에서 번역',
    '기기 번역은 모델을 설치한 뒤 인터넷 없이도 쓸 수 있습니다. 음성, 자막, 등록한 용어는 기기에만 남습니다.',
  ],
  ['mic', '화자 구분', '화자 구분 모델을 설치하면 말하는 사람이 바뀔 때마다 자막에 별명과 아이콘이 표시됩니다.'],
  ['book', '용어와 이름', '한국어로 번역할 때 쓸 영어 용어와 이름을 원하는 한글 표기로 등록하세요.'],
  [
    'history',
    '문장별 다시 듣기',
    '저장한 번역을 제목으로 찾고, Mac에서는 녹음한 문장을 눌러 그 부분부터 다시 들을 수 있습니다.',
  ],
]
function illustration(n) {
  if (n === 0) return `<div class="local art">${wave}<b></b><span>${i('lock', 29)}</span><b></b>${wave}</div>`
  if (n === 1)
    return `<div class="people art"><span><img src="./speaker-0.svg" width="30" height="30" alt="">${speakers[0]}</span><span><img src="./speaker-1.svg" width="30" height="30" alt="">${speakers[1]}</span></div>`
  if (n === 2)
    return `<div class="term art"><span>CueThread</span> ${i('arrow')} <strong>큐스레드</strong></div>`
  return `<div class="track art">${i('play', 20)}00:11 <div>${Array.from({ length: 48 }, (_, k) => `<b style="height:${Math.round(5 + Math.abs(Math.cos(k * 13) * Math.sin(k * 0.21)) * 30)}px"></b>`).join('')}</div></div>`
}
function benefits(v) {
  if (v === 'paper')
    return `<section id="features" class="paper-features wrap block"><div><h2>회의가 끝나도,<br>기억하고 싶은 말이<br>있으니까.</h2>
 <img src="./cat.webp" width="340" height="340" loading="lazy" alt="헤드폰을 끼고 책 위에 앉은 고양이"></div>
 <div>${features.map(([, h, p], n) => `<article><span>0${n + 1}</span><div><h3>${h}</h3><p>${p}</p></div></article>`).join('')}</div></section>`
  return `<section class="features" id="features"><div class="wrap block">
 <div class="over">${v === 'signal' ? '주요 기능' : 'FEATURES'}</div>
 <h2>${v === 'signal' ? '기본 번역은 내 기기에서.' : '듣는 순간부터 다시 볼 때까지.'}</h2>
 <div class="grid">${features.map(([symbol, h, p], n) => `<article>${illustration(n)}<h3>${i(symbol, 21)}${h}</h3><p>${p}</p></article>`).join('')}</div></div></section>`
}
const labs = `<section id="labs" class="wrap block" aria-labelledby="labs-title">
 <div class="labs-intro">
  <div class="over">실험실<span class="labs-platform">${i('mac', 14)}Mac 전용</span></div>
  <h2 id="labs-title">Codex Live</h2>
  <p>ChatGPT를 구독 중이라면 Codex CLI에 로그인해 회의와 영상을 실시간으로 번역하세요. 한국어 또는 영어 번역문과 원문을 함께 볼 수 있습니다.</p>
  <p class="labs-notice">공개 설치 파일에는 포함되지 않습니다.</p>
  <a href="${repo}/blob/develop/docs/build.md#개인용-cli-번역-실험">Mac 개인용 빌드 설치 방법 ${i('up', 16)}</a>
 </div>
 <div class="labs-example">
  <div class="labs-flow">
   <span>${i('volume',25)}시스템 소리<small>또는 마이크</small></span>
   ${i('arrow',18)}
   <span>${i('cloud',25)}Codex Live</span>
   ${i('arrow',18)}
   <span>${i('cc',25)}번역문 + 원문</span>
  </div>
  <div class="labs-caption"><small>자막 예시 · 한국어로 번역</small>
   <strong>다음 회의는 목요일이에요.</strong>
   <span lang="en">Our next meeting is on Thursday.</span>
  </div>
 </div>
 <div class="labs-info">
  <dl>
   <dt>번역 시작</dt><dd>동의 후 연결되면 선택한 소리(시스템 소리 또는 마이크)를 OpenAI로 보냅니다.</dd>
   <dt>녹음 끄기</dt><dd>‘이번 번역 녹음’을 끄면 기기에 녹음 파일을 저장하지 않습니다. <strong>음성 전송은 계속됩니다.</strong></dd>
   <dt>번역 중지</dt><dd>음성 전송을 멈추고 기기 번역으로 돌아갑니다.</dd>
  </dl>
  <details><summary>Codex Live 사용 방법 ${i('plus', 19)}</summary>
   <ol>
    <li>Mac 개인용 빌드와 Live 실행 환경을 설치하세요. Windows와 Ubuntu에서는 기기 번역을 이용하세요.</li>
    <li>공식 Codex CLI에 구독 중인 ChatGPT 계정으로 로그인하세요. API 키 없이 구독 한도 내에서 이용합니다.</li>
    <li>번역 언어를 고른 뒤 모델 메뉴에서 <b>실험실 → Codex Live</b>를 선택하고 이번 번역에 한해 음성 전송을 허용하세요.</li>
    <li>시스템 소리와 항상 켜진 마이크 중 하나만 켜고 <b>번역 시작</b>을 누르세요.</li>
   </ol>
   <p>번역 언어는 음성과 함께 OpenAI로 보냅니다. 등록한 용어는 보내지 않습니다. 화자 구분과 누르고 말하기는 지원하지 않습니다. 원문과 번역문의 문장이 다른 위치에서 나뉘거나 말끝이 빠질 수 있습니다.</p>
  </details>
 </div>
</section>`
const film = `<section class="story wrap block">
 <button class="watch poster" aria-label="실제 번역 영상 재생"><img loading="lazy" src="./meeting.webp" width="1266" height="840" alt="화상회의 옆 실제 CueThread 자막 창"><span>${i('play', 26)}</span><small>00:25</small></button>
 <div class="copy"><div class="over">영어 → 한국어 · 25초</div><h2>실제 회의에서는<br>어떻게 보일까요?</h2><p>공개 회의 음성을 앱으로 번역했습니다. 영어 원문과 한국어 자막이 나타나는 과정을 실제 속도로 확인하세요.</p>${movie}
 <small><a href="${docs}third-party-notices.md#회의-영상">LWyatt (WMF) · CC BY-SA 4.0 · 편집 내역 ${i('up', 13)}</a></small></div></section>`
const dialog = `<dialog aria-label="실제 회의 데모"><div><strong>실시간 번역 데모</strong><button aria-label="닫기">${i('close', 23)}</button></div>
<video controls playsinline preload="none" poster="./meeting.webp" src="./meeting.mp4" aria-label="영어 원문과 한국어 자막이 포함된 회의 영상"></video>
<a href="${docs}third-party-notices.md#회의-영상">LWyatt (WMF) · CC BY-SA 4.0 · 출처와 편집 내역 ${i('up', 14)}</a></dialog>`

const platforms = [
  ['mac', 'macOS', 'macOS 26 이상 · Apple Silicon', [['DMG', 'macos-arm64.dmg']]],
  [
    'win',
    'Windows',
    'Windows 11 · x64',
    [
      ['설치형 EXE', 'windows-x64-Setup.exe'],
      ['포터블 ZIP', 'windows-x64-Portable.zip'],
    ],
  ],
  ['ubuntu', 'Ubuntu', 'Ubuntu 24.04 · x64', [['DEB', 'linux-x64.deb']]],
]
const download = `<section id="download"><div class="wrap block">
<img class="download-logo" src="./mark.svg" width="56" height="56" alt=""><h2>CueThread 다운로드</h2>
<a class="release-label" href="${releases}">최신 정식 버전<span data-version hidden></span>${i('up', 15)}</a>
<p><span data-support>Mac의 한영 양방향 번역은 0.1.2부터 지원합니다.</span><br>Windows와 Ubuntu는 영어를 한국어로 번역합니다.</p>
<div class="systems">${platforms
  .map(
    ([key, label, sys, links]) => `<article data-os="${key}">
<h3>${i(key, 26)}${label}</h3><p>${sys}</p>
<div>${links.map(([text, file]) => `<a href="${files}CueThread-${file}" aria-label="${label} ${text} 다운로드">${i('down', 16)}${text}</a>`).join('')}</div></article>`,
  )
  .join('')}</div>
<div class="refs"><a href="${docs}platform.md">설치 및 지원 환경 ${i('up', 15)}</a><a href="${releases}">릴리스 노트 ${i('up', 15)}</a><a href="${files}SHA256SUMS.txt">SHA-256 ${i('down', 15)}</a></div>
</div></section>`
const questions = [
  [
    '처음 설치할 때 용량이 얼마나 필요한가요?',
    '새 번역에서 추천 모델을 고르면 다운로드 용량과 필요한 여유 공간이 표시됩니다. 기본 Qwen3-ASR ‘가볍게’ 구성의 모델 다운로드는 Mac에서 약 2.36 GB, Windows와 Ubuntu에서 약 3.23 GB입니다. 설치 중에는 추가 공간이 필요합니다.',
    'models',
  ],
  [
    '회의 앱이나 영상에 어떻게 연결하나요?',
    '회의나 영상을 재생하고 CueThread에서 시스템 소리를 켠 뒤 번역 시작을 누르세요. 기기 번역에서는 마이크를 함께 켜 내 목소리도 번역할 수 있습니다. 처음에는 입력 권한을 허용해야 합니다.',
  ],
  [
    '인터넷 없이도 쓸 수 있나요?',
    '네. 앱과 모델을 처음 내려받을 때는 인터넷이 필요합니다. 설치 후에는 내 컴퓨터에서 음성 인식과 번역을 처리합니다. 실험실의 Codex Live는 인터넷 연결이 필요합니다.',
  ],
  [
    '영어와 한국어가 섞인 회의도 되나요?',
    'Mac용 0.1.2에서는 한국어와 영어를 자동으로 구분합니다. ‘영어로 번역’을 선택하면 한국어 발언은 영어로 번역하고 영어 발언은 그대로 보여 줍니다. 한 문장에 두 언어가 섞이면 정확도가 낮아질 수 있습니다.',
  ],
  [
    '번역문과 원문을 함께 볼 수 있나요?',
    'Mac용 0.1.2의 설정 → 번역 → 번역 표시에서 ‘번역문 + 원문’을 선택하세요. 번역이 필요 없는 문장은 한 번만 표시됩니다.',
  ],
  [
    '앱 메뉴와 번역 언어를 다르게 쓸 수 있나요?',
    '네. Mac용 0.1.2는 처음 실행할 때 시스템 언어에 따라 번역 언어를 정합니다. 이후에는 설정 → 일반 → 앱 표시 언어에서 메뉴 언어만 바꿀 수 있습니다.',
  ],
  [
    '녹음과 자막은 어디에 저장되나요?',
    '저장한 자막은 기기의 번역 기록에서 찾을 수 있습니다. 녹음과 문장별 재생은 Mac 전용이며 자동 녹음이 기본으로 켜져 있습니다. 참여자의 동의를 확인하고, 자막만 필요하면 시작 전에 ‘이번 번역 녹음’을 끄세요.',
    'playback',
  ],
]
const faq = `<section id="faq" class="wrap block"><div><h2>자주 묻는 질문</h2><a href="${docs}guide.md">사용 가이드 ${i('up', 16)}</a></div>
<div>${questions.map(([q, a, img]) => `<details><summary>${q}${i('plus', 21)}</summary><p>${a}</p>${img ? `<img loading="lazy" src="./${img}.png" alt="${img === 'models' ? '추천 모델 설치' : '문장별 다시 듣기'} 화면 예시">` : ''}</details>`).join('')}</div></section>`
const footer = (compare) =>
  `<footer><div class="wrap">${home}<a href="${repo}">GitHub ${i('up', 14)}</a><a href="${repo}/blob/main/LICENSE">Apache 2.0</a><a href="${docs}third-party-notices.md">라이선스</a>${compare ? '<a href="./compare.html">시안 비교 →</a>' : '<a href="./licenses.txt">오픈소스 고지</a>'}</div></footer>`
const gallery = `<main class="wrap">
<div class="gallery-head">${logo}<a href="${repo}">${i('github', 20)} GitHub ${i('up', 14)}</a></div>
<div class="gallery-intro"><h1>세 가지 CueThread</h1>
<div class="tabs"><button data-view="desktop" aria-pressed="true">${i('screen', 16)}데스크톱</button><button data-view="mobile" aria-pressed="false"><svg width="13" height="17" aria-hidden="true" viewBox="0 0 14 20"><rect x="1" y="1" width="12" height="18" rx="3" stroke="currentColor" stroke-width="1.5" fill="none"/><path d="M5 16h4" stroke="currentColor"/></svg>모바일</button></div></div>
<div class="cards">${variants
  .map(
    (
      v,
      n,
    ) => `<a href="./${v}.html"><div class="thumb"><img src="./${v}-desktop.webp" alt="${names[n]} 첫 화면" data-page="${v}"></div>
<div class="caption"><div><small>0${n + 1}</small><h2>${names[n]}</h2></div>${i('up', 23)}</div><p>${labels[n]}</p></a>`,
  )
  .join('')}</div></main>`

export function render(page, release = false) {
  const v = page === 'index' ? 'signal' : page
  const index = v === 'compare'
  const title =
    page === 'index'
      ? 'CueThread — 한국어와 영어로 읽는 실시간 번역 자막'
      : index
        ? 'CueThread — 웹사이트 시안 3종'
        : `CueThread — 실시간 영어 번역과 한국어 자막 · ${names[variants.indexOf(v)]}`
  return `<!doctype html><html lang="ko"><head><meta charset="utf-8">
 <meta name="viewport" content="width=device-width,initial-scale=1">
 <title>${title}</title><meta name="description" content="Mac용 0.1.2에서 회의와 영상의 자막을 한국어 또는 영어로 읽어 보세요. 기본 번역은 내 컴퓨터에서 처리합니다.">
 ${
   release
     ? `<link rel="canonical" href="https://purpleeddy.github.io/cue-thread/">
 <meta property="og:type" content="website"><meta property="og:locale" content="ko_KR">
 <meta property="og:title" content="${title}"><meta property="og:site_name" content="CueThread">
 <meta property="og:description" content="Mac용 0.1.2에서 한국어와 영어를 원하는 한 언어로. 기본 번역은 내 컴퓨터에서 처리합니다.">
 <meta property="og:url" content="https://purpleeddy.github.io/cue-thread/">
 <meta property="og:image" content="https://purpleeddy.github.io/cue-thread/share.jpg">
 <meta property="og:image:width" content="1200"><meta property="og:image:height" content="630">
 <meta name="twitter:card" content="summary_large_image">`
     : ''
 }
 <meta name="theme-color" content="${v === 'signal' ? '#05050a' : v === 'paper' ? '#fbf8ef' : '#ffffff'}">
 <link rel="icon" href="./mark.svg"><link rel="stylesheet" href="./src/style.css">
 </head><body id="top" class="${v}">
 ${index ? gallery : `${head}<main>${{ signal, paper, studio }[v]}${demo(v)}${v === 'paper' ? film + benefits(v) : benefits(v) + film}${labs}${download}${faq}</main>${footer(!release && page !== 'index')}${dialog}`}
 <script type="module" src="./src/main.ts"></script></body></html>`
}
