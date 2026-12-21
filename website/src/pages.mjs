import { labels } from './labels.mjs'
import { copy } from './copy.mjs'
import { speeches, examples } from './examples.mjs'
import { icon as i } from './icons.mjs'

const repo = 'https://github.com/purpleeddy/cue-thread'
const docs = repo + '/blob/main/docs/'
const releases = repo + '/releases/latest'
const files = releases + '/download/'
const variants = ['signal', 'paper', 'studio']
const names = ['Signal', 'Paper', 'Studio']
const conceptLabels = [
  '빛의 움직임으로 보여주는 실시간 번역',
  '일러스트로 풀어낸 일상의 영어',
  '직접 조작하는 자막 데모',
]
const logo = `<span class="logo"><img src="./mark.svg" width="32" height="32" alt="">CueThread</span>`
export function render(page, release = false) {
  const en = page === 'en'
  const lang = en ? 'en' : 'ko'
  const product = page === 'index' || en
  const v = product ? 'signal' : page
  const index = v === 'compare'
  const ui = labels[lang]
  const c = copy[lang]
  const speakers = ui.speakers
  const t = (ko, english) => (en ? english : ko)
  const home = `<a href="#top" aria-label="${t('CueThread 처음으로', 'CueThread home')}">${logo}</a>`
  const dl = `<a href="#download" class="primary">${i('down')}<span>${t('다운로드', 'Download')}</span></a>`
  const movie = `<button class="watch">${i('play', 16)} ${t('25초 데모 보기', 'Watch demo · 25s')}</button>`
  const os = `<div class="platforms"><a class="version" href="${releases}" hidden data-version></a>${i('mac', 17)} macOS <b></b> ${i('win', 14)} Windows <b></b> ${i('ubuntu', 17)} Ubuntu</div>`
  const switcher = product
    ? `<a class="language" lang="${t('en', 'ko')}" hreflang="${t('en', 'ko')}" href="./${t('en', 'index')}.html">${i('globe', 18)}${t('English', '한국어')}</a>`
    : ''
  const head = `<header><div class="wrap bar">${home}
<nav id="nav"><a href="#demo">${t('사용 예시', 'Demo')}</a><a href="#features">${t('주요 기능', 'Features')}</a><a href="#labs">${t('실험실', 'Labs')}</a><a href="#faq">${t('자주 묻는 질문', 'FAQ')}</a><a href="${docs}guide.md">${t('사용 가이드', 'Guide (in Korean)')} ${i('up', 14)}</a></nav>
<div class="tools"><a class="git" aria-label="${t('GitHub 저장소', 'CueThread on GitHub')}" href="${repo}">${i('github', 21)}</a>${switcher}${dl}
<button class="menu" aria-label="${t('메뉴', 'Menu')}" aria-controls="nav" aria-expanded="false">${i('menu', 24)}${i('close', 24)}</button></div>
</div></header>`
  const underline = `<svg class="underline" viewBox="0 0 300 28" preserveAspectRatio="none" aria-hidden="true"><path d="M4 19Q92 1 291 11Q180 7 52 24" fill="none" stroke="currentColor" stroke-width="5" stroke-linecap="round"/></svg>`
  const wave = `<span class="bars" aria-hidden="true">${Array.from({ length: 7 }, (_, n) => `<b style="--n:${n}"></b>`).join('')}</span>`
  const controls = `<button class="motion" aria-label="${ui.freeze}">${i('pause', 15)}${i('play', 15)}</button>`
  const signal = `<section class="hero">
<div class="space" aria-hidden="true"><picture><source media="(max-width:550px)" srcset="./threads-390.webp"><source media="(max-width:1000px)" srcset="./threads-800.webp"><img class="fallback" src="./threads-1440.webp" alt="" fetchpriority="high"></picture><canvas></canvas></div>
<div class="intro">
<a class="stage" href="#demo"><span data-stage>${ui.preview}</span> ${i('arrow', 15)}</a>
<h1>${c.headline}</h1>
<p>${c.intro}</p>
<div class="actions">${dl}${movie}</div>${os}</div>
<div class="exchange"><span lang="en">${wave} Let's get started.</span><span lang="ko">시작하죠. ${wave}</span></div>
<div class="horizon wrap"><a href="#demo" aria-label="${t('사용 예시로 이동', 'Go to the caption demo')}">${i('chevron', 22)}</a>${controls}</div></section>`
  const paper = `<section class="hero wrap"><div class="intro">
<h1>영어 회의가<br><em>한결${underline}</em> 편해집니다.</h1>
<p>해외 팀과의 회의부터 즐겨 보는 영상까지.<br>영어 원문과 한국어 자막을 나란히 읽어 보세요.</p>
<div class="actions">${dl}${movie}</div>${os}</div>
<img class="drawing" src="./listening.webp" alt="빨간 헤드폰을 쓰고 노트북 앞에서 미소 짓는 사람과 잠든 고양이" width="1429" height="1100" fetchpriority="high">
</section>`

  const scenes = [
    ['video', t('화상 회의', 'Meeting')],
    ['bookOpen', t('온라인 강의', 'Lecture')],
    ['film', t('해외 영상', 'Video')],
  ]
  function tabs() {
    return `<div class="tabs" role="group" aria-label="${t('자막 예시 선택', 'Choose a caption example')}">${scenes.map(([symbol, label], n) => `<button data-scene="${n}" aria-pressed="${n === 0}">${i(symbol, 17)}${label}</button>`).join('')}</div>`
  }
  function player() {
    return `<div class="player">
 <div class="window">
 <div class="titlebar"><span class="lights"><b></b><b></b><b></b></span>${logo}<select aria-label="${t('번역 언어', 'Translate to')}" class="target"><option value="ko">${t('한국어로 번역', 'Translate to Korean')}</option><option value="en"${en ? ' selected' : ''}>${t('영어로 번역', 'Translate to English')}</option></select></div>
 <div class="options"><span class="source">${ui.input[0]}</span><label><input type="checkbox" class="both" checked> ${ui.both}</label></div>
 <div class="lines">${speeches(0, lang, true, lang)}</div>
 <div class="transport"><button class="run" aria-label="${ui.play}">${i('play', 18)}${i('pause', 18)}</button>
 <time>00:10</time><input type="range" aria-label="${t('자막 예시 재생 위치', 'Seek in the caption example')}" min="0" max="12" value="10" step=".1"><span>00:12</span>${wave}</div>
 </div></div>`
  }
  const studio = `<section class="hero wrap">
<div class="intro"><div class="eyebrow">${wave} 실시간 영어 번역</div>
<h1>영어 회의도, 영상도<br><em>한국어 자막</em>으로.</h1>
<p>영어 원문과 번역을 한 화면에서 확인하세요.<br>컴퓨터에 설치한 모델로 번역할 때는 음성과 자막을 외부로 보내지 않습니다.</p>
<div class="actions">${dl}${movie}</div>${os}</div>
<div id="demo" class="desktop" style="--wall:url(/studio.webp)">${player()}${tabs()}<small>${t('자막 예시 · 무음', 'Sample captions · No audio')}</small></div>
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
 <div class="copy"><div class="over">${t('Mac용 0.1.2', '0.1.2 for Mac')}</div>
 <h2>${c.demoTitle}</h2>
 <p>${c.demoIntro}</p>
 ${tabs()}<small>${t('자막 예시 · 무음', 'Sample captions · No audio')}</small></div>${player()}</section>`
  }

  const features = c.features
  function illustration(n) {
    if (n === 0) return `<div class="local art">${wave}<b></b><span>${i('lock', 29)}</span><b></b>${wave}</div>`
    if (n === 1)
      return `<div class="people art"><span><img src="./speaker-0.svg" width="30" height="30" alt="">${speakers[0]}</span><span><img src="./speaker-1.svg" width="30" height="30" alt="">${speakers[1]}</span></div>`
    if (n === 2)
      return `<div class="term art"><span>CueThread</span> ${i('arrow')} <strong lang="ko">큐스레드</strong></div>`
    return `<div class="track art">${i('play', 20)}00:11 <div>${Array.from({ length: 48 }, (_, k) => `<b style="height:${Math.round(5 + Math.abs(Math.cos(k * 13) * Math.sin(k * 0.21)) * 30)}px"></b>`).join('')}</div></div>`
  }
  function benefits(v) {
    if (v === 'paper')
      return `<section id="features" class="paper-features wrap block"><div><h2>회의가 끝나도,<br>기억하고 싶은 말이<br>있으니까.</h2>
 <img src="./cat.webp" width="340" height="340" loading="lazy" alt="헤드폰을 끼고 책 위에 앉은 고양이"></div>
 <div>${features.map(([, h, p], n) => `<article><span>0${n + 1}</span><div><h3>${h}</h3><p>${p}</p></div></article>`).join('')}</div></section>`
    return `<section class="features" id="features"><div class="wrap block">
 <div class="over">${v === 'signal' ? t('주요 기능', 'Features') : 'FEATURES'}</div>
 <h2>${v === 'signal' ? c.featureTitle : '듣는 순간부터 다시 볼 때까지.'}</h2>
 <div class="grid">${features.map(([symbol, h, p], n) => `<article>${illustration(n)}<h3>${i(symbol, 21)}${h}</h3><p>${p}</p></article>`).join('')}</div></div></section>`
  }
  const labs = `<section id="labs" class="wrap block" aria-labelledby="labs-title">
 <div class="labs-intro">
  <div class="over">${t('실험실', 'Labs')}<span class="labs-platform">${i('mac', 14)}${t('Mac 전용', 'Mac only')}</span></div>
  <h2 id="labs-title">Codex Live</h2>
  <p>${c.labs}</p>
  <p class="labs-notice">${c.privateBuild}</p>
  <a href="${repo}/blob/develop/docs/build.md#개인용-cli-번역-실험">${t('Mac 개인용 빌드 설치 방법', 'Mac build instructions (in Korean)')} ${i('up', 16)}</a>
 </div>
 <div class="labs-example">
  <div class="labs-flow">
   <span>${i('volume', 25)}${ui.audio}<small>${t('또는 마이크', 'or microphone')}</small></span>
   ${i('arrow', 18)}
   <span>${i('cloud', 25)}Codex Live</span>
   ${i('arrow', 18)}
   <span>${i('cc', 25)}${ui.both}</span>
  </div>
  <div class="labs-caption"><small>${t('자막 예시 · 한국어로 번역', 'Sample captions · Korean → English')}</small>
   <strong lang="${lang}">${c.caption}</strong>
   <span lang="${t('en', 'ko')}">${copy[t('en', 'ko')].caption}</span>
  </div>
 </div>
 <div class="labs-info">
  <dl>
   <dt>${t('번역 시작', 'Start translation')}</dt><dd>${c.send}</dd>
   <dt>${t('녹음 끄기', 'Recording off')}</dt><dd>${c.record}</dd>
   <dt>${t('번역 중지', 'Stop translation')}</dt><dd>${c.stop}</dd>
  </dl>
  <details><summary>${t('Codex Live 사용 방법', 'How to use Codex Live')} ${i('plus', 19)}</summary>
   <ol>${c.steps.map((step) => `<li>${step}</li>`).join('')}</ol>
   <p>${c.limits}</p>
   <p>${c.platformNote}</p>
  </details>
 </div>
</section>`
  const film = `<section class="story wrap block">
 <button class="watch poster" aria-label="${t('실제 번역 영상 재생', 'Play the meeting demo')}"><img loading="lazy" src="./meeting.webp" width="1266" height="840" alt="${t('화상회의 옆 실제 CueThread 자막 창', 'CueThread captions next to a video call')}"><span>${i('play', 26)}</span><small>00:25</small></button>
 <div class="copy"><div class="over">${t('영어 → 한국어 · 25초', 'English → Korean · 25 seconds')}</div><h2>${c.filmTitle}</h2><p>${c.filmIntro}</p>${movie}
 <small><a href="${docs}third-party-notices.md#회의-영상">LWyatt (WMF) · CC BY-SA 4.0 · ${t('편집 내역', 'Editing notes')} ${i('up', 13)}</a></small></div></section>`
  const dialog = `<dialog aria-label="${t('실제 회의 데모', 'Meeting demo')}"><div><strong>${t('실시간 번역 데모', 'Live translation demo')}</strong><button aria-label="${t('닫기', 'Close')}">${i('close', 23)}</button></div>
<video controls playsinline preload="none" poster="./meeting.webp" src="./meeting.mp4" aria-label="${t('영어 원문과 한국어 자막이 포함된 회의 영상', 'Meeting with an English transcript and Korean captions')}"></video>
<a href="${docs}third-party-notices.md#회의-영상">LWyatt (WMF) · CC BY-SA 4.0 · ${t('출처와 편집 내역', 'Source and edits')} ${i('up', 14)}</a></dialog>`

  const platforms = [
    [
      'mac',
      'macOS',
      t('macOS 26 이상 · Apple Silicon', 'macOS 26+ · Apple silicon'),
      t(
        'DMG를 열고 CueThread를 응용 프로그램 폴더로 옮기세요.',
        'Open the DMG and drag CueThread to Applications.',
      ),
      [['DMG', 'macos-arm64.dmg']],
    ],
    [
      'win',
      'Windows',
      'Windows 11 · x64',
      t(
        '설치하려면 EXE를, 압축을 풀고 바로 쓰려면 ZIP을 받으세요.',
        'Run the EXE to install, or extract the ZIP for portable use.',
      ),
      [
        [t('설치형 EXE', 'EXE installer'), 'windows-x64-Setup.exe'],
        [t('포터블 ZIP', 'Portable ZIP'), 'windows-x64-Portable.zip'],
      ],
    ],
    [
      'ubuntu',
      'Ubuntu',
      'Ubuntu 24.04 · x64',
      t(
        'DEB 파일을 받은 폴더에서 터미널을 열고 apt로 설치하세요.',
        'Open a terminal in the download folder and install the DEB with apt.',
      ),
      [['DEB', 'linux-x64.deb']],
    ],
  ]
  const download = `<section id="download"><div class="wrap block">
<img class="download-logo" src="./mark.svg" width="56" height="56" alt=""><h2>${t('CueThread 다운로드', 'Download CueThread')}</h2>
<a class="release-label" href="${releases}">${t('최신 정식 버전', 'Latest release')}<span data-version hidden></span>${i('up', 15)}</a>
<p class="download-note"><span data-support>${ui.support}</span><br>${c.modelsNote}</p>
<div class="systems">${platforms
    .map(
      ([key, label, sys, hint, links]) => `<article data-os="${key}">
<h3>${i(key, 26)}${label}</h3><p>${sys}</p>
<dl>
 <dt>${t('번역', 'Translation')}</dt><dd${key === 'mac' ? ' data-direction' : ''}>${ui.direction}</dd>
 <dt>${t('저장', 'Saves')}</dt><dd>${key === 'mac' ? t('자막 + 녹음', 'Captions + audio') : t('자막만', 'Captions only')}</dd>
 <dt>${t('모델 다운로드', 'Model size')}</dt><dd>${key === 'mac' ? '2.36' : '3.23'} GB</dd>
</dl>
<div>${links.map(([text, file]) => `<a href="${files}CueThread-${file}" aria-label="${en ? 'Download ' + label + ' ' + text : label + ' ' + text + ' 다운로드'}">${i('down', 16)}${text}</a>`).join('')}</div><small>${hint}</small></article>`,
    )
    .join('')}</div>
<div class="refs"><a href="${docs}platform.md">${t('설치 및 지원 환경', 'Installation and requirements (in Korean)')} ${i('up', 15)}</a><a href="${releases}">${t('릴리스 노트', 'Release notes')} ${i('up', 15)}</a><a href="${files}SHA256SUMS.txt">SHA-256 ${i('down', 15)}</a></div>
</div></section>`
  const questions = c.questions
  const faq = `<section id="faq" class="wrap block"><div><h2>${t('자주 묻는 질문', 'Frequently asked questions')}</h2><a href="${docs}guide.md">${t('사용 가이드', 'Guide (in Korean)')} ${i('up', 16)}</a></div>
<div>${questions.map(([q, a, img]) => `<details><summary>${q}${i('plus', 21)}</summary><p>${a}</p>${img ? `<img loading="lazy" src="./${img}.png" alt="${img === 'models' ? c.modelsAlt : c.playbackAlt}">` : ''}</details>`).join('')}</div></section>`
  const footer = (compare) =>
    `<footer><div class="wrap">${home}<a href="${repo}">GitHub ${i('up', 14)}</a><a href="${repo}/blob/main/LICENSE">Apache 2.0</a><a href="${docs}third-party-notices.md">${t('라이선스', 'Third-party licenses')}</a>${compare ? '<a href="./compare.html">시안 비교 →</a>' : `<a href="./licenses.txt">${t('오픈소스 고지', 'Open-source notices')}</a>`}</div></footer>`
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
<div class="caption"><div><small>0${n + 1}</small><h2>${names[n]}</h2></div>${i('up', 23)}</div><p>${conceptLabels[n]}</p></a>`,
    )
    .join('')}</div></main>`

  const title = product
    ? c.title
    : index
      ? 'CueThread — 웹사이트 시안 3종'
      : `CueThread — 실시간 영어 번역과 한국어 자막 · ${names[variants.indexOf(v)]}`
  const base = 'https://purpleeddy.github.io/cue-thread/'
  const canonical = base + (en ? 'en.html' : 'index.html')
  return `<!doctype html><html lang="${lang}"><head><meta charset="utf-8">
 <meta name="viewport" content="width=device-width,initial-scale=1">
${
  page === 'index'
    ? `<script>
 // Only the directory URL negotiates language. Direct page links always win.
 if (location.pathname.endsWith('/')) {
   let preferred
   try { preferred = localStorage.getItem('cuethread.site.language') } catch {}
   if (preferred === 'en' || (preferred !== 'ko' && navigator.language && !/^ko(-|$)/i.test(navigator.language))) {
     location.replace('./en.html' + location.search + location.hash)
   }
 }
 </script>`
    : ''
}
 <title>${title}</title><meta name="description" content="${c.description}">
 ${
   release
     ? `<link rel="canonical" href="${canonical}">
 <link rel="alternate" hreflang="ko" href="${base}index.html">
 <link rel="alternate" hreflang="en" href="${base}en.html">
 <link rel="alternate" hreflang="x-default" href="${base}">
 <meta property="og:type" content="website"><meta property="og:locale" content="${t('ko_KR', 'en_US')}">
 <meta property="og:title" content="${title}"><meta property="og:site_name" content="CueThread">
 <meta property="og:description" content="${c.description}">
 <meta property="og:url" content="${canonical}">
 <meta property="og:image" content="${base}${t('share.jpg', 'share-en.jpg')}">
 <meta property="og:image:alt" content="CueThread — ${c.headline.replace(/<br>/g, ' ').replace(/<[^>]+>/g, '')}">
 <meta property="og:image:width" content="1200"><meta property="og:image:height" content="630">
 <meta name="twitter:card" content="summary_large_image">`
     : ''
 }
 <meta name="theme-color" content="${v === 'signal' ? '#05050a' : v === 'paper' ? '#fbf8ef' : '#ffffff'}">
 <link rel="icon" href="./mark.svg"><link rel="stylesheet" href="./src/style.css">
 </head><body id="top" class="${v}">
 ${index ? gallery : `${head}<main>${{ signal, paper, studio }[v]}${demo(v)}${v === 'paper' ? film + benefits(v) : benefits(v) + film}${labs}${download}${faq}</main>${footer(!product)}${dialog}`}
 <script type="module" src="./src/main.ts"></script></body></html>`
}
