import { mountOverlay } from './overlay.js';
import { clearModels } from './asr/index.js';

const url = path => chrome.runtime.getURL(path);
const ko = chrome.i18n.getUILanguage().startsWith('ko');
const text = (k, e) => ko ? k : e;
const panels = new Set();
const rows = new Map();
const state = { phase: 'idle', engine: 'chrome', connected: false, overlay: false, message: '' };
const loaded = Promise.all([
  chrome.storage.local.get('paired').then(({ paired }) => state.connected = !!paired),
  chrome.storage.session.get('tab').then(({ tab }) => { if (selected === undefined) selected = tab; })
]);
let selected, session, overlay, pendingOverlay, preparingAudio, display = {};
const active = () => ['live', 'preparing', 'finishing'].includes(state.phase);

function send(message) {
  for (const panel of panels) panel.postMessage(message);
}
function update(change = {}, reset = false) {
  if (change.phase === 'live' && state.phase !== 'live') state.startedAt = Date.now();
  Object.assign(state, change);
  if (reset) rows.clear();
  send({ type: 'state', ...state, ...(reset && { rows: [] }) });
  chrome.action.setBadgeText({ text: state.phase === 'live' ? 'ON' : '' });
}
function report(error) {
  update({ message: error.message || String(error) });
}
function dropHost() {
  const host = session?.host;
  if (host) {
    session.host = null;
    host.disconnect();
  }
}
function clearOverlay() {
  pendingOverlay = null;
  overlay?.disconnect();
  overlay = null;
  if (state.overlay) update({ overlay: false });
}
function releaseSession() {
  if (panels.size || overlay || active()) return;
  dropHost();
  session = null;
  rows.clear();
  state.phase = 'idle';
  state.canSave = false;
}
function finish(message = state.message) {
  if (!active()) return;
  clearTimeout(session.timer);
  session.audio?.disconnect();
  session.audio = null;
  clearOverlay();
  update({ phase: 'stopped', message, canSave: !!session.host && state.engine !== 'mirror' });
  releaseSession();
}
function fail(error) {
  dropHost();
  finish(error.message || String(error));
}
function stop() {
  if (!active() || state.phase === 'finishing') return;
  if (state.phase === 'preparing' || state.engine === 'mirror') {
    dropHost();
    return finish();
  }
  update({ phase: 'finishing' });
  session.audio?.postMessage({ type: 'stop' });
  session.timer = setTimeout(() => fail(Error(text('종료 시간이 초과됐습니다.', 'Stop timed out.'))), 50000);
}
function lastView() {
  const row = session?.latest;
  const review = row?.final && !row.target_text;
  overlay?.postMessage({ ...display, target: state.target, row: row && {
    ...row, source_text: review || display.original ? row.source_text : ''
  } });
}
function caption(row) {
  if ((rows.get(row.id)?.revision ?? -1) >= row.revision) return;
  if (row.type === 'remove') {
    rows.delete(row.id);
    if (session.latest?.id === row.id) {
      session.latest = null;
      lastView();
    }
    return send(row);
  }
  if (rows.size >= 8192 && !rows.has(row.id)) {
    stop();
    return report(Error(text('저장 후 새 번역을 시작하세요.', 'Save and start a new session.')));
  }
  rows.set(row.id, row);
  if (!session.latest || row.start_ms >= session.latest.start_ms) {
    session.latest = row;
    lastView();
  }
  send(row);
}
function openHost(current, command) {
  const host = chrome.runtime.connectNative('com.cuethread.chrome');
  current.host = host;
  host.onDisconnect.addListener(() => {
    void chrome.runtime.lastError;
    if (current.host !== host) return;
    current.host = null;
    const error = Error(text('앱 연결을 확인하세요.', 'Check the desktop connection.'));
    if (command === 'connect') return report(error);
    if (current !== session) return;
    if (state.phase === 'preparing' && !current.audio) {
      chrome.storage.local.remove('paired');
      update({ connected: false, message: error.message });
      if (command === 'mirror') return prepareAudio(current).catch(e => { if (session === current) fail(e); });
      finish();
      if (command === 'start') send({ type: 'prepareChrome', target: state.target });
    } else if (state.phase === 'live' && state.engine === 'chrome' || !active()) {
      update({ canSave: false, message: error.message });
    } else fail(error);
  });
  host.onMessage.addListener(message => {
    if (current.host !== host) return;
    if (command === 'connect') {
      current.host = null;
      host.disconnect();
      if (message.type !== 'ready') return report(Error(message.message));
      chrome.storage.local.set({ paired: true });
      return update({ connected: true, message: '' });
    }
    if (current !== session) return;
    switch (message.type) {
      case 'ready':
        current.speakerProfiles = message.speaker_profiles === true;
        if (command === 'start' && !message.targets.includes(state.target)) {
          dropHost();
          finish('');
          send({ type: 'prepareChrome', target: state.target });
          return;
        }
        host.postMessage(command === 'share' ? { type: command } : { type: command, target: state.target });
        break;
      case 'started':
        if (command === 'share') update({ phase: 'live', target: message.target });
        else prepareAudio(current).catch(error => { if (current === session) fail(error); });
        break;
      case 'remove': case 'caption': caption(message); break;
      case 'closed':
        dropHost();
        if (!active() || (command === 'mirror' && !current.audioDone)) {
          return update({ canSave: false });
        }
        return finish();
      case 'stopped':
        if (command === 'share') dropHost();
        finish(message.timed_out && command === 'start'
          ? text('앱에서 처리가 늦어 일부 번역이 빠졌을 수 있습니다.',
            'The app timed out. Some translations may be missing.')
          : state.message);
        break;
      case 'saved':
        dropHost();
        update({ canSave: false });
        send(message);
        break;
      case 'error': {
        const reason = message.code === 'models'
          ? text('CueThread 앱에서 선택한 모델을 확인한 뒤 다시 시도하세요.', message.message)
          : message.message;
        if (!active()) report(Error(reason));
        else fail(Error(reason));
      }
    }
  });
  host.postMessage({ type: 'hello', version: 1 });
}

async function ensureAudio() {
  const path = 'audio/stream.html';
  if (!(await chrome.runtime.getContexts({ documentUrls: [url(path)] })).length) {
    await chrome.offscreen.createDocument({ url: path, reasons: ['USER_MEDIA', 'WORKERS'],
      justification: 'Translate selected tab audio and preserve playback.' });
  }
}
async function prepareAudio(current) {
  preparingAudio ??= ensureAudio().finally(() => { preparingAudio = null; });
  await preparingAudio;
  if (current !== session || state.phase !== 'preparing' || current.audio) return;
  const audio = chrome.runtime.connect({ name: 'audio' });
  current.audio = audio;
  audio.onDisconnect.addListener(() => {
    if (current === session && current.audio === audio && active()) fail(Error(text('오디오 연결이 종료됐습니다.', 'Audio disconnected.')));
  });
  audio.onMessage.addListener(async message => {
    if (current !== session || current.audio !== audio || !active()) return;
    try {
      switch (message.type) {
        case 'progress': update({ progress: message.value, download: message.download || null }); break;
        case 'ready': {
          current.activeModel = message.model;
          const [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
          if (current !== session || current.audio !== audio) return;
          if (tab?.id !== current.tab) throw Error(text('번역할 탭을 다시 선택하세요.', 'Return to the selected tab.'));
          const id = await chrome.tabCapture.getMediaStreamId({ targetTabId: current.tab });
          if (current.audio === audio) audio.postMessage({ type: 'capture', id });
          break;
        }
        case 'live': update({ phase: 'live', model: current.activeModel }); break;
        case 'speakerUnavailable':
          update({ message: text('화자 구분 없이 번역을 계속합니다.', 'Continuing translation without speaker labels.') });
          break;
        case 'audio': current.host.postMessage(message); break;
        case 'remove':
          caption(message);
          current.host?.postMessage({ type: 'remove', id: message.id });
          break;
        case 'caption':
          caption(message);
          if (current.host) {
            const { speaker_profile, clear_translation, ...line } = message;
            current.host.postMessage(current.speakerProfiles ? message : line);
          }
          break;
        case 'stopped':
          current.audioDone = true;
          if (current.host) current.host.postMessage({ type: 'stop' });
          else finish();
          break;
        case 'ended': stop(); break;
        case 'error': fail(Error(message.message)); break;
      }
    } catch (error) { if (current === session && current.audio === audio) fail(error); }
  });
  audio.postMessage({ type: 'prepare', engine: state.engine, target: state.target,
    model: current.model, speakers: current.speakers });
}

async function start(request) {
  if (active()) return;
  const follow = request.type === 'share';
  if (follow && !state.connected) return;
  if (!follow && !selected) throw Error(text('번역할 탭에서 CueThread 아이콘을 누르세요.', 'Click CueThread on the tab to translate.'));
  dropHost();
  const current = session = { tab: follow ? null : selected, model: request.model, speakers: !!request.speakers };
  const engine = follow ? 'mirror' : state.connected && request.preferApp ? 'app' : 'chrome';
  update({ phase: 'preparing', target: request.target === 'en' ? 'en' : 'ko', engine,
    message: '', progress: 0, model: null, download: null, canSave: false }, true);
  try {
    if (state.connected) openHost(current, follow ? 'share' : engine === 'app' ? 'start' : 'mirror');
    else await prepareAudio(current);
  } catch (error) { if (session === current) fail(error); }
}

async function command(message) {
  await loaded;
  switch (message.type) {
    case 'start': case 'share': return start(message);
    case 'stop': return stop();
    case 'connect': if (!active()) openHost({}, 'connect'); break;
    case 'disconnect':
      if (active()) return;
      dropHost();
      await chrome.storage.local.remove('paired');
      await chrome.permissions.remove({permissions:['nativeMessaging']});
      update({ connected: false, canSave: false, message: '' });
      break;
    case 'dismiss': update({ message: '' }); break;
    case 'save':
      if (state.canSave && session?.host) session.host.postMessage({ type: 'save', title: '' });
      break;
    case 'clearModels':
      if (!active()) {
        await clearModels();
        update({ message: text('음성 인식 모델을 삭제했습니다.', 'Speech models removed.') });
      }
      break;
    case 'overlay':
      display = { size: message.size, opacity: message.opacity, original: message.original, language: message.language };
      if (!message.enabled) return clearOverlay();
      if (state.phase !== 'live' || !session.tab) return update({ overlay: false });
      if (overlay) return lastView();
      if (pendingOverlay) return;
      const mount = pendingOverlay = mountOverlay(session.tab);
      try {
        const port = await mount;
        if (mount !== pendingOverlay) return port.disconnect();
        overlay = port;
        port.onDisconnect.addListener(() => {
          if (overlay !== port) return;
          clearOverlay();
          if (!panels.size) stop();
        });
        update({ overlay: true });
        lastView();
      } finally {
        if (pendingOverlay === mount) pendingOverlay = null;
      }
      break;
  }
}
chrome.action.onClicked.addListener(tab => {
  if (!active()) {
    selected = tab.id;
    chrome.storage.session.set({ tab: selected });
  }
  chrome.sidePanel.open({ windowId: tab.windowId });
});
chrome.runtime.onConnect.addListener(port => {
  if (port.name === 'panel' && port.sender.url === url('panel/index.html') && !port.sender.tab) {
    panels.add(port);
    loaded.then(() => {
      if (panels.has(port)) port.postMessage({ type: 'state', ...state, rows: [...rows.values()] });
    });
    port.onMessage.addListener(m => command(m).catch(report));
    port.onDisconnect.addListener(() => {
      panels.delete(port);
      if (!panels.size && !overlay) stop();
      releaseSession();
    });
  }
});
function forgetTab(id) {
  loaded.then(() => {
    if (id === selected) {
      selected = null;
      chrome.storage.session.remove('tab');
    }
    if (id === session?.tab) stop();
  });
}
chrome.tabs.onRemoved.addListener(forgetTab);
chrome.tabs.onUpdated.addListener((id, change) => {
  if (change.status === 'loading' || change.url) forgetTab(id);
});
