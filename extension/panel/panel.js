'use strict';

const $ = id => document.getElementById(id);
const dialog = document.querySelector('dialog');
const progress = document.querySelector('progress');
const timeline = $('timeline');
const preview = { translation: $('sample').firstElementChild, translationText: '', highlightTimer: null };
const syncWelcome = createWelcome({
  $, modalOpen: () => dialog.open,
  reducedMotion: window.matchMedia('(prefers-reduced-motion: reduce)')
});
const port = globalThis.chrome?.runtime?.id && chrome.runtime.connect({name:'panel'});
const locale = navigator.language.startsWith('ko') ? 'ko' : 'en';
const displayLanguage = () => $('language').value === 'auto' ? locale : $('language').value;
const labels = {
  review:['Check original','원문 확인'], timeline:['Live captions','실시간 자막'],
  tabAudio:['Tab audio','탭 소리'], listening:['Listening','듣는 중'],
  korean:['Korean','한국어'], english:['English','영어'],
  shortKo:['To Korean','한국어로 번역'], shortEn:['To English','영어로 번역'],
  toEn:['Translate to English','영어로 번역'], toKo:['Translate to Korean','한국어로 번역'],
  downloading:['Preparing translator','번역기 준비 중'], connecting:['Connecting to app','앱에 연결 중'],
  overlayOff:['Available during live tab translation','탭 번역 중 사용할 수 있습니다'],
  settings:['Settings','설정'], target:['Translate to','다음 언어로 번역'],
  original:['Original','원문'], overlay:['Overlay','탭 자막'],
  originalTitle:['Show original text','원문 함께 보기'], overlayTitle:['Tab overlay','탭 위에 자막 표시'],
  size:['Text size','글자 크기'], opacity:['Background opacity','배경 불투명도'],
  desktop:['Desktop app','데스크톱 앱'],
  follow:['To follow a session, turn on “Share with Chrome” in the app.', '앱 세션을 보려면 앱에서 ‘Chrome에 공유’를 켜세요.'],
  connect:['Connect','연결'], disconnect:['Disconnect','연결 해제'], share:['Follow session','앱 세션 보기'],
  prefer:['Translate with the app','앱에서 번역'],
  sharing:['When connected, the app receives tab audio if it translates, or the transcript and translation if Chrome translates.', '연결 후 앱에서 번역하면 탭 소리를, Chrome에서 번역하면 원문과 번역문을 앱에 보냅니다.'],
  clearModels:['Delete speech models','음성 인식 모델 삭제'],
  recognition:['Speech model','음성 인식 모델'], auto:['Auto','자동'], speakers:['Speaker labels','화자 구분'],
  base:['Speed · Base','속도 우선 · Base'], small:['Accuracy · Small','정확도 우선 · Small'],
  downloadModel:['Downloading speech model','음성 인식 모델 다운로드 중'],
  general:['General','일반'], translation:['Translation','번역'], advanced:['Advanced','고급'],
  browserLanguage:['Chrome default','Chrome 언어 따르기'],
  language:['Display language','표시 언어'], theme:['Theme','테마'], system:['System','시스템 설정 따르기'], light:['Light','라이트'], dark:['Dark','다크'],
  dismiss:['Dismiss','닫기'], close:['Close settings','설정 닫기'],
  start:['Start translation','번역 시작'], stop:['Stop translation','번역 중지'], leave:['Leave','나가기'],
  before:['Ready','시작 전'], translating:['Translating','번역 중'], elapsed:['Elapsed time','번역 시간'],
  save:['Save to app','앱에 저장'], export:['Export TXT','TXT 내보내기'], latest:['↓ Latest','↓ 최신 자막'],
  idle:['Live translation','실시간 번역'], preparing:['Preparing models','모델 준비 중'], live:['Listening…','듣는 중…'],
  finishing:['Finishing…','마무리 중…'], stopped:['Session ended','번역 종료'],
  ready:['Translate speech from videos and meetings in this tab.', '이 탭에서 재생되는 음성을 번역합니다.'],
  firstUse:['Chrome downloads the models the first time you translate.', '처음 번역할 때 필요한 모델을 다운로드합니다.'],
  wait:['Captions will appear here as people speak.', '말소리가 들리면 여기에 자막이 표시됩니다.'],
  empty:['No captions were captured.','표시할 자막이 없습니다.'],
  chrome:['Chrome','Chrome'], app:['Desktop app','앱에서 번역'], mirror:['Following','앱 세션'],
  appModel:['App','앱'],
  preview:['Preview','미리보기'], simulate:['Preview a sample conversation without using tab audio.', '탭 소리 대신 예시 대화를 사용합니다.'],
  saved:['Saved to the desktop app.','앱에 저장했습니다.'], cleared:['Sample cache cleared.','예시 캐시를 삭제했습니다.'],
  fallback:['Select Start translation to translate in Chrome.','Chrome에서 번역하려면 번역 시작을 누르세요.'],
  scripting:['Allow script access to show captions on this tab.', '탭 위에 자막을 표시하려면 스크립트 권한을 허용하세요.'],
  denied:['App connection permission is required.','앱 연결 권한이 필요합니다.'],
  unavailable:['Chrome translation is unavailable. Check language support or connect the desktop app.', 'Chrome 번역을 사용할 수 없습니다. 언어 지원을 확인하거나 앱을 연결하세요.'],
  hostLost:['Check the desktop connection.', '앱 연결을 확인하세요.'],
  timeout:['Stop timed out.', '종료 시간이 초과됐습니다.'],
  limit:['Save and start a new session.', '저장 후 새 번역을 시작하세요.'],
  audioLost:['Audio disconnected.', '오디오 연결이 종료됐습니다.'],
  returnTab:['Return to the selected tab.', '번역할 탭을 다시 선택하세요.'],
  selectTab:['Click CueThread on the tab to translate.', '번역할 탭에서 CueThread 아이콘을 누르세요.'],
  modelsRemoved:['Speech models removed.', '음성 인식 모델을 삭제했습니다.'],
  overlayFailed:['CueThread overlay could not load.', '탭 위에 자막을 표시할 수 없습니다.'],
  noSpeakers:['Continuing translation without speaker labels.', '화자 구분 없이 번역을 계속합니다.'],
  slow:['Translation is falling behind. Try the desktop app.', '번역이 지연되고 있습니다. 데스크톱 앱을 사용해 보세요.'],
  reload:['Connection lost. Reopen the side panel.', '연결이 끊겼습니다. 사이드 패널을 다시 열어 주세요.']
};
const t = key => labels[key]?.[displayLanguage() === 'ko' ? 1 : 0] ?? key;
const modelName = name => name === 'small' ? 'Small' : 'Base';
// The next session’s language must survive stale worker snapshots and mirrored sessions.
let selectedTarget = localStorage.getItem('cue.panel.target');
const preferredTarget = () => selectedTarget || displayLanguage();
const state = {phase:'idle', connected:false, target:preferredTarget(), engine:'chrome', message:''};
const rows = new Map();
const revisions = new Map();
let preparation, forceChrome = false, saved = false, lost = false;
const busy = () => preparation || ['preparing','live','finishing'].includes(state.phase);
const send = message => port ? port.postMessage(message) : demo(message);
const time = ms => new Date(ms || 0).toISOString().slice(ms >= 3600000 ? 11 : 14,19);
const latest = () => { timeline.scrollTop = timeline.scrollHeight; $('latest').hidden = true; };
timeline.onscroll = () => {
  $('latest').hidden = timeline.scrollHeight - timeline.scrollTop - timeline.clientHeight < 36;
};
$('latest').onclick = latest;

// Chrome builds the side panel while it is still hidden.
function showWelcome() {
  if (!document.hidden) syncWelcome(!$('empty').hidden, !preparation && state.phase === 'idle');
}
let clock;
function syncClock() {
  const live = state.phase === 'live' && state.engine !== 'mirror' && state.startedAt;
  $('elapsed').hidden = !live;
  if (!live || document.hidden) {
    clearInterval(clock);
    clock = null;
    return;
  }
  const tick = () => captions.setText($('elapsed'), time(Math.max(0, Date.now() - state.startedAt)));
  tick();
  clock ??= setInterval(tick, 1000);
}
document.addEventListener('visibilitychange', () => { showWelcome(); syncClock(); });

function render() {
  const phase = preparation ? 'preparing' : state.phase;
  const running = !!busy();
  const preferApp = state.connected && $('prefer').checked && !forceChrome;
  const engine = running && !preparation ? state.engine : preferApp ? 'app' : 'chrome';
  const model = phase === 'live' && state.model || $('model').value;
  $('model-label').textContent = engine !== 'chrome' ? t('appModel') : model === 'auto' ? t('auto') : modelName(model);
  $('model').disabled = lost || running || engine !== 'chrome';
  $('model').title = engine === 'chrome' ? t('recognition') + ' · ' + t(model) : t(engine);
  $('status').textContent = port ? t(engine) : t('preview');
  $('phase-label').textContent = t(phase === 'idle' ? 'before' : phase === 'live' ? 'translating' : phase);
  $('session-indicator').dataset.phase = phase === 'preparing' ? 'starting' : phase;
  syncClock();
  $('record-label').textContent = t(running ? engine === 'mirror' && !preparation ? 'leave' : 'stop' : 'start');
  $('action').dataset.phase = $('session-indicator').dataset.phase;
  $('action').disabled = lost || phase === 'finishing';
  $('target').disabled = running;
  $('target').value = running && !preparation ? state.target : preferredTarget();
  $('route-label').textContent = t($('target').value === 'ko' ? 'toKo' : 'toEn');
  $('route-short').textContent = t($('target').value === 'ko' ? 'shortKo' : 'shortEn');
  timeline.classList.toggle('tracking', phase === 'live');
  const title = preparation ? 'downloading' : phase === 'preparing' && engine !== 'chrome' ? 'connecting' : phase;
  const download = phase === 'preparing' && !preparation && state.download;
  $('title').textContent = t(download ? 'downloadModel' : title);
  $('hint').textContent = download
    ? `Whisper ${modelName(download.name)} · ${Math.floor(download.loaded / 1e6)} / ${Math.round(download.size / 1e6)} MB`
    : phase === 'idle' ? t(port ? 'ready' : 'simulate')
    : phase === 'preparing' && port && engine === 'chrome' ? t('firstUse')
    : phase === 'live' ? t('wait') : phase === 'stopped' ? t('empty') : '';
  $('notice').hidden = !state.message;
  $('message').textContent = localizeMessage(state.message);
  const showTimeline = rows.size > 0 && phase !== 'preparing';
  $('empty').hidden = showTimeline;
  showWelcome();
  timeline.hidden = !showTimeline;
  progress.hidden = phase !== 'preparing';
  if (download) progress.value = download.loaded / download.size;
  else if (state.progress > 0) progress.value = state.progress;
  else progress.removeAttribute('value');
  $('connect').textContent = t(state.connected ? 'disconnect' : 'connect');
  $('share').closest('.setting-row').hidden = $('prefer').closest('.setting-row').hidden = !state.connected;
  for (const id of ['share','connect','clearModels','prefer']) $(id).disabled = lost || running;
  $('speakers').disabled = $('model').disabled;
  $('exports').hidden = running || !rows.size;
  $('overlay').disabled = phase !== 'live' || state.engine === 'mirror';
  $('overlay').parentElement.title = $('overlay').disabled ? t('overlayOff') : t('overlayTitle');
  if ($('overlay').disabled) $('overlay').checked = false;
  $('save').hidden = state.canSave === false || !state.connected || saved || state.engine === 'mirror';
  timeline.classList.toggle('hide-source', !$('original').checked);
  const sample = $('sample');
  sample.hidden = !!port || !$('overlay').checked || !rows.size || !$('latest').hidden;
  if (!sample.hidden) {
    const {data,translationText} = rows.get(timeline.lastElementChild.dataset.id);
    const showSource = $('original').checked || needsReview(data);
    captions.updateTranslation(preview, translationText, '', preview.id !== data.id);
    preview.id = data.id;
    captions.setText(sample.lastElementChild, showSource && data.source_text !== translationText ? data.source_text : '');
    sample.style.fontSize = $('size').value + 'px';
    sample.style.background = 'rgb(0 0 0 / ' + $('opacity').value + '%)';
  }
}

function localizeMessage(message) {
  if (!message) return '';
  for (const key of Object.keys(labels)) {
    if (labels[key].includes(message)) return t(key);
  }
  return message;
}

function needsReview(data) {
  return data.final && !data.target_text?.trim() && data.source_text?.trim();
}

function captionLabels(line) {
  captions.setText(line.input.lastElementChild, t('tabAudio'));
  captions.setText(line.activity, t('listening'));
  if (!line.badge.hidden) captions.setText(line.badge, t('review'));
}

function caption(data, deferLayout = false) {
  const id = String(data.id);
  if ((revisions.get(id) ?? -1) >= data.revision) return;
  revisions.set(id,data.revision);
  let line = rows.get(id);
  if (data.type === 'remove') {
    if (line) {
      captions.clearCaptionHighlight(line);
      line.article.remove();
      rows.delete(id);
    }
    return;
  }
  if (!line) {
    const article = $('caption').content.firstElementChild.cloneNode(true);
    article.dataset.id = id;
    if (deferLayout) article.classList.add('history');
    const find = selector => article.querySelector(selector);
    line = {
      ...makeLine(article,find('.caption-text'),find('.caption-labels'),find('.caption-meta')),
      stamp:find('time'), source:find('.original-text'), badge:find('.review'),
      input:find('.caption-source'), activity:find('.caption-state')
    };
    captionLabels(line);
    line.input.hidden = state.engine === 'mirror';
    timeline.append(article);
    rows.set(id,line);
  }
  const {article,stamp,badge,translation,source} = line;
  badge.hidden = !needsReview(data);
  captions.setText(badge, badge.hidden ? '' : t('review'));
  captions.setText(stamp, time(data.start_ms));
  stamp.toggleAttribute('data-long', data.start_ms >= 3600000);
  renderLine(line, data);
  line.activity.hidden = data.final;
  translation.lang = state.target;
  captions.setText(source, data.source_text === line.translationText ? '' : data.source_text || '');
  source.lang = state.target === 'ko' ? 'en' : 'ko';
  article.classList.toggle('partial', !data.final);
  article.classList.toggle('streaming-speech', !line.translationText);
}

function receive(event) {
  const follow = $('latest').hidden;
  const hadRows = !!rows.size;
  if (event.type === 'state') {
    const {rows: snapshot, ...update} = event;
    Object.assign(state,update);
    if (typeof event.overlay === 'boolean') $('overlay').checked = event.overlay;
    if (Array.isArray(snapshot)) {
      saved = false;
      $('latest').hidden = true;
      for (const line of rows.values()) captions.clearCaptionHighlight(line);
      rows.clear();
      revisions.clear();
      timeline.replaceChildren();
      // Measure the live end immediately so opening a long session stays pinned.
      snapshot.forEach((row, i) => caption(row, i + 48 < snapshot.length));
    }
  } else if (event.type === 'prepareChrome') {
    forceChrome = true;
    Object.assign(state,{phase:'idle',target:event.target,message:t('fallback')});
  } else if (event.type === 'saved') {
    saved = true;
    state.message = t('saved');
  } else if (event.type === 'caption' || event.type === 'remove') {
    caption(event);
    if (port && hadRows === !!rows.size && state.phase === 'live') {
      if (follow) latest();
      return;
    }
  }
  render();
  if (follow || $('latest').hidden) latest();
}

$('action').onclick = async () => {
  if (preparation) return preparation.abort();
  if (busy()) return send({type:'stop'});
  const target = preferredTarget();
  const preferApp = !forceChrome && state.connected && $('prefer').checked;
  if (port && !preferApp) {
    preparation = new AbortController();
    const {signal} = preparation;
    state.message = '';
    state.progress = 0;
    render();
    try {
      // Only model downloads need a gesture in the visible panel.
      const pair = {sourceLanguage:target === 'ko' ? 'en' : 'ko', targetLanguage:target};
      if (await Translator.availability(pair) !== 'available') {
        const translator = await Translator.create({
          ...pair, signal,
          monitor(monitor) {
            monitor.addEventListener('downloadprogress', e => {
              state.progress = e.loaded;
              render();
            }, {signal});
          }
        });
        translator.destroy();
      }
      if (signal.aborted) return;
    } catch {
      if (!signal.aborted) state.message = t('unavailable');
      return;
    } finally {
      preparation = null;
      render();
    }
  }
  saved = forceChrome = false;
  send({type:'start',target,preferApp,model:$('model').value,speakers:$('speakers').checked});
};
$('target').onchange = () => {
  selectedTarget = $('target').value;
  localStorage.setItem('cue.panel.target',selectedTarget);
  if (forceChrome) {
    forceChrome = false;
    state.message = '';
  }
  render();
};
$('settings').onclick = () => {
  dialog.showModal();
  dialog.scrollTop = 0;
};
$('close').onclick = () => dialog.close();
$('dismiss').onclick = () => { state.message = ''; render(); if (!lost) send({type:'dismiss'}); };
$('connect').onclick = async () => {
  dialog.close();
  if (state.connected) return send({type:'disconnect'});
  try {
    if (!port || await chrome.permissions.request({permissions:['nativeMessaging']})) {
      forceChrome = false;
      return send({type:'connect'});
    }
  } catch {}
  state.message = t('denied');
  render();
};
for (const type of ['share','clearModels','save']) $(type).onclick = () => {
  dialog.close();
  send({type});
};
$('export').onclick = () => {
  const lines = Array.from(rows.values(), ({data,speakerValue,legacy}) => [
    [time(data.start_ms),speakerValue ? captions.speakerDisplayName(speakerValue) : legacy.textContent,needsReview(data) && t('review')].filter(Boolean).join(' '),
    data.target_text,data.target_text === data.source_text ? '' : data.source_text
  ].filter(Boolean).join('\n'));
  const link = document.createElement('a');
  link.href = URL.createObjectURL(new Blob([lines.join('\n\n')],{type:'text/plain;charset=utf-8'}));
  link.download = 'CueThread-' + new Date().toISOString().slice(0,10) + '.txt';
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href),10000);
};

function preferences() {
  if (document.documentElement.lang !== displayLanguage()) {
    document.documentElement.lang = displayLanguage();
    for (const line of rows.values()) {
      labelLine(line, line.data);
      captionLabels(line);
    }
  }
  document.documentElement.dataset.theme = $('theme').value === 'light dark' ? 'system' : $('theme').value;
  document.querySelectorAll('[data-key]').forEach(node => node.textContent = t(node.dataset.key));
  for (const key of ['settings','target','dismiss','close','timeline','elapsed']) $(key).title = $(key).ariaLabel = t(key);
  $('target-options').label = t('target');
  $('model-options').label = $('model').ariaLabel = t('recognition');
  $('original').ariaLabel = $('original').parentElement.title = t('originalTitle');
  $('overlay').ariaLabel = t('overlayTitle');
  for (const key of ['save','export','latest']) $(key).textContent = t(key);
  $('size').nextElementSibling.value = $('size').value + 'px';
  $('opacity').nextElementSibling.value = $('opacity').value + '%';
  render();
}
$('version').textContent = port ? 'CueThread ' + chrome.runtime.getManifest().version : '';
for (const key of ['language','theme','size','opacity','original','prefer','overlay','model','speakers']) {
  const input = $(key);
  const field = input.type === 'checkbox' ? 'checked' : 'value';
  const pref = 'cue.panel.' + key;
  if (key !== 'overlay' && localStorage.getItem(pref) !== null) input[field] = JSON.parse(localStorage.getItem(pref));
  input.oninput = async () => {
    if (key === 'overlay' && input.checked && port) {
      let granted = false;
      try {
        granted = await chrome.permissions.request({permissions:['scripting']});
      } catch {}
      if (!granted) {
        input.checked = false;
        state.message = t('scripting');
        render();
        return;
      }
    }
    const follow = $('latest').hidden;
    if (key !== 'overlay') localStorage.setItem(pref,JSON.stringify(input[field]));
    preferences();
    if (follow) latest();
    if (!lost && ['size','opacity','original','overlay','language'].includes(key)) send({
      type:'overlay', enabled:$('overlay').checked, size:+$('size').value, language:displayLanguage(),
      opacity:$('opacity').value / 100, original:$('original').checked
    });
  };
}
preferences();
if (port) {
  port.onMessage.addListener(receive);
  port.onDisconnect.addListener(() => {
    lost = true;
    preparation?.abort();
    receive({type:'state',phase:'stopped',connected:false,message:t('reload')});
  });
}

// Opening index.html directly runs a local simulation without tab or app access.
let timer, correction;
function demo({type,preferApp,target = preferredTarget()}) {
  const update = values => receive({type:'state',message:'',...values});
  if (type === 'start' || type === 'share') {
    const engine = type === 'share' ? 'mirror' : preferApp ? 'app' : 'chrome';
    update({phase:'preparing',engine,target,rows:[],progress:0});
    const examples = [
      ['Let’s start with the new walking route.','새 산책로 이야기부터 시작해 볼까요?'],
      ['It begins at the library and follows the river.','도서관에서 출발해 강을 따라 걷는 길이에요.'],
      ['How long does it take to walk to the bridge?','다리까지는 얼마나 걸리나요?'],
      ['About ten minutes on foot.','걸어서 10분 정도예요.'],
      ['We can stop there for a coffee.','거기서 커피 한 잔 하고 가도 좋겠네요.']
    ];
    const speakers = [
      {id:'1',name:'아늑한 잎새',avatar:0,color:7},
      {id:'2',name:'선선한 블루베리',avatar:1,color:5}
    ];
    let tick = 0;
    timer = setInterval(() => {
      if (++tick < 6) return update({progress:tick/5});
      clearInterval(timer);
      update({phase:'live',startedAt:Date.now()});
      let i = 0;
      const next = () => {
        const index = i++ % examples.length;
        const pair = examples[index];
        const [source_text,target_text] = state.target === 'ko' ? pair : [...pair].reverse();
        const speaker_profile = $('speakers').checked ? speakers[index % 2] : null;
        const row = {type:'caption',id:String(i),revision:1,start_ms:(i-1) * 3000,source_text,target_text,speaker_profile,final:true};
        if (index !== 1) return receive(row);
        receive({ ...row, final:false,
          source_text:source_text.replace('library','museum').replace('도서관','박물관'),
          target_text:target_text.replace('library','museum').replace('도서관','박물관') });
        correction = setTimeout(() => receive({ ...row, revision:2 }), 1200);
      };
      next();
      timer = setInterval(next,3000);
    },180);
  } else if (type === 'stop') {
    clearInterval(timer);
    clearTimeout(correction);
    update({phase:'stopped'});
  } else if (type === 'connect' || type === 'disconnect') update({connected:type === 'connect'});
  else if (type === 'save') receive({type:'saved'});
  else if (type === 'clearModels') update({message:t('cleared')});
}
