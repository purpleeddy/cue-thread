import assert from 'node:assert/strict';
import test from 'node:test';
import { setImmediate } from 'node:timers/promises';

function signal() {
  let handler;
  return {
    addListener(fn) { handler = fn; },
    emit(value) { return handler(value); }
  };
}

function port(name) {
  return {
    name, onMessage: signal(), onDisconnect: signal(), output: [],
    postMessage(message) { this.output.push(message); },
    disconnect() { this.disconnected = true; },
    message(type, fields) { return this.onMessage.emit({ type, ...fields }); }
  };
}

let instance = 0;
async function launch(mode, locale = 'en', prepareOnly = false) {
  const host = port('host'), audio = port('audio'), panel = port('panel');
  const onConnect = signal();
  globalThis.chrome = {
    runtime: {
      onConnect, getURL: path => path, getContexts: async () => [{}],
      connectNative: () => host, connect: () => audio
    },
    storage: { local: { get: async () => ({ paired: true }) }, session: { get: async () => ({ tab: 7 }) } },
    tabs: { onRemoved: signal(), onUpdated: signal() },
    action: { onClicked: signal(), setBadgeText() {} },
    i18n: { getUILanguage: () => locale }
  };
  await import('../../extension/background.js?session=' + ++instance);
  panel.sender = { url: 'panel/index.html' };
  onConnect.emit(panel);
  await panel.message(mode === 'share' ? 'share' : 'start', { preferApp: mode === 'start', target: 'ko' });
  await host.message('ready', { targets: ['ko', 'en'] });
  assert.deepEqual(host.output.map(m => m.type), ['hello', mode]);
  const state = () => panel.output.findLast(m => m.type === 'state');
  if (prepareOnly) return { audio, host, panel, state };
  await host.message('started', { target: 'ko' });
  await setImmediate();
  if (mode !== 'share') await audio.message('live');
  assert.equal(state().phase, 'live');
  return { audio, host, panel, state };
}

test('a rejected model selection stops before tab capture and keeps the app paired', async () => {
  for (const locale of ['ko', 'en']) {
    const { audio, host, state } = await launch('start', locale, true);
    const message = 'Check the selected models in CueThread before translating this tab.';
    await host.message('error', { code: 'models', message });
    host.onDisconnect.emit();
    assert.equal(state().phase, 'stopped');
    assert.equal(state().connected, true);
    assert.equal(state().canSave, false);
    assert.equal(audio.output.length, 0);
    if (locale === 'ko') assert.match(state().message, /선택한 모델/);
    else assert.equal(state().message, message);
  }
});

test('closing the desktop window ends app translation without a disconnect warning', async () => {
  for (const phase of ['live', 'finishing', 'stopped']) {
    const { audio, host, panel, state } = await launch('start');
    if (phase !== 'live') await panel.message('stop');
    if (phase === 'stopped') await host.message('stopped');
    assert.equal(state().phase, phase);
    await host.message('closed');
    host.onDisconnect.emit();
    assert.equal(state().phase, 'stopped');
    assert.equal(state().message, '');
    assert.equal(state().canSave, false);
    assert.ok(audio.disconnected);
  }
});

test('closing a mirrored window lets Chrome finish its own audio', async () => {
  for (const phase of ['live', 'finishing', 'drained']) {
    const { audio, host, panel, state } = await launch('mirror');
    if (phase !== 'live') await panel.message('stop');
    if (phase === 'drained') await audio.message('stopped');
    await host.message('closed');
    if (phase !== 'drained') {
      assert.equal(state().phase, phase);
      assert.ok(!audio.disconnected);
      if (phase === 'live') await panel.message('stop');
      await audio.message('stopped');
    }
    assert.equal(state().phase, 'stopped');
    assert.equal(state().canSave, false);
    assert.equal(state().message, '');
  }
});

test('a lost desktop connection still reports an error', async () => {
  const { host, state } = await launch('start');
  host.onDisconnect.emit();
  assert.equal(state().phase, 'stopped');
  assert.match(state().message, /desktop connection/);
});

test('only an app translation timeout warns about missing results and still allows saving', async () => {
  for (const locale of ['ko', 'en']) {
    for (const [mode, timed_out] of [['start'], ['start', false], ['start', true], ['mirror', true], ['share', true]]) {
      const { host, panel, state } = await launch(mode, locale);
      await host.message('stopped', { timed_out });
      assert.equal(state().phase, 'stopped');
      if (mode === 'start' && timed_out) {
        assert.match(state().message, locale === 'ko' ? /일부 번역/ : /translations may be missing/);
      } else assert.equal(state().message, '');
      await panel.message('save');
      assert.equal(host.output.some(m => m.type === 'save'), mode !== 'share');
      if (mode !== 'share') await host.message('saved');
      assert.equal(state().canSave, false);
    }
  }
});
