'use strict';

// The host chooses the platform. Keep visible labels, keyboard handling and
// accessibility metadata in sync even when a keyboard uses a non-Latin layout.
function createShortcutControls({ $, dom, getState, post, setText, modalOpen, positionMenu, resetMicMeter }) {
  const platform = document.documentElement.dataset.desktop || 'macos';
  const mac = platform === 'macos';
  const modifier = mac ? 'Meta' : 'Control';
  const commandLabel = mac ? '⌘' : 'Ctrl';
  const defaultKey = mac ? 'AltRight' : 'F8';
  const commandText = key => commandLabel + (mac ? ' ' : ' + ') + (mac && key === 'Enter' ? '↵' : key);
  const enterName = mac ? 'Command + Return' : 'Ctrl + Enter';
  // Physical keys are stable across input languages. A single resolved key
  // prevents conflicting code/key pairs from dispatching two actions.
  const commandKeys = new Map([
    ['KeyN', 'N'], ['KeyF', 'F'], ['Digit1', '1'], ['Digit2', '2'], ['Comma', ','],
    ['Enter', 'Enter'], ['NumpadEnter', 'Enter']
  ]);
  function command(e) {
    const modified = mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
    if (!modified || e.altKey || e.shiftKey || e.repeat || e.isComposing || e.defaultPrevented) return '';
    return commandKeys.get(e.code) || (e.key.length === 1 ? e.key.toUpperCase() : e.key);
  }
  const rightKeys = {
    AltRight: [uiText('오른쪽 Option'), uiText('오른쪽 ⌥')],
    ControlRight: [uiText('오른쪽 Control'), uiText('오른쪽 ⌃')],
    MetaRight: [uiText('오른쪽 Command'), uiText('오른쪽 ⌘')]
  };
  const modifierFlag = { AltRight: 'altKey', ControlRight: 'ctrlKey', MetaRight: 'metaKey' };
  for (const el of document.querySelectorAll('[data-command]')) {
    const key = el.dataset.command;
    el.setAttribute('aria-keyshortcuts', modifier + '+' + key);
    const label = el.title || el.getAttribute('aria-label') || el.textContent.trim();
    el.title = label + ' (' + commandText(key) + ')';
  }
  $('command-key').textContent = commandLabel;
  $('enter-key').textContent = mac ? '↵' : 'Enter';
  dom.save.setAttribute('aria-label', dom.save.textContent.trim() + ' (' + enterName + ')');

  const mic = dom.microphoneInput;
  const options = $('microphone-options');
  const menu = $('microphone-menu');
  const capture = $('capture-key');
  const modes = Array.from(menu.querySelectorAll('[data-mic-mode]'));
  const ptt = () => getState().ptt;
  const holding = () => ptt()?.mode === 'hold';
  // A user can try the shortcut while viewing its settings. Capturing a new
  // binding or opening any other dialog must never start a window press.
  const enabled = () => !mic.disabled && holding() && ptt().session > 0 && !editing && (menu.open || !modalOpen());
  const isFunction = key => /^(Shift\+)?F([1-9]|1\d|20)$/.test(key)
    && (mac || !key.endsWith('F12'));
  const isModifier = key => mac && Object.hasOwn(rightKeys, key);
  const label = (key, short = false) => isModifier(key) ? uiText(rightKeys[key][short ? 1 : 0]) : key;
  // Portable bindings only exist while translating. In particular, a
  // Wayland portal can assign a different trigger for the next session.
  const display = (value, short = false) => value.session && value.label && value.label !== label(value.key)
    ? value.label : label(value.key, short);
  const limited = value => (value.session || isModifier(value.key)) && value.scope === 'window' && !!value.reason;
  const instructions = () => mac
    ? uiText('오른쪽 Option·Control·Command 또는 F1–F20을 누르세요. 기능 키는 Shift와 함께 사용할 수 있습니다.')
    : uiText('F12를 제외한 F1–F20을 누르세요. Shift와 함께 사용할 수 있습니다.');
  const reset = $('reset-key');

  let editing = false;
  let hold = null;
  let nativePress = null;

  function holdFeedback(value, pressing) {
    const { state, signal } = getState().inputs.microphone;
    if (!$('mic-lid-notice').hidden) return ['warning', uiText('덮개 닫힘')];
    if (state === 'error') return ['error', uiText('다시 연결')];
    if (value.held && state === 'active' && getState().phase === 'live') {
      return signal === 'stalled' ? ['warning', uiText('신호 없음')] : ['live', uiText('입력 중')];
    }
    if (value.held) return ['pressed', uiText('연결 중')];
    if (pressing) return ['pressed', uiText('눌림')];
    return ['idle', limited(value) ? uiText('이 창에서만') : uiText('길게 누르기')];
  }

  // Paint the keystroke before the host opens the device. Only the real
  // microphone state can turn this into the live, unmuted indicator.
  function showPress() {
    const value = ptt();
    const pressing = !!(hold || nativePress);
    if (value?.mode === 'hold' && !pressing && mic.classList.contains('pressing')) resetMicMeter();
    mic.classList.toggle('pressing', pressing);
    if (value?.mode !== 'hold') return;
    const [state, status] = holdFeedback(value, pressing);
    mic.dataset.holdState = state;
    const feedback = $('mic-feedback');
    setText(feedback, status);
    feedback.hidden = state === 'live';
    if (state !== 'error') setText(dom.microphoneState, display(value) + ' · ' + status);
    mic.setAttribute('aria-pressed', String(!!value.held && getState().inputs.microphone.state === 'active'));
  }
  window.cueShortcutPreview = (session, key, down) => {
    const value = ptt();
    if (!mac || !session || !holding() || session !== value.session || key !== value.key) return;
    nativePress = down ? { session, key } : null;
    showPress();
  };

  function start(origin, code, pointer = null) {
    if (!enabled() || hold) return;
    const session = ptt().session;
    const press = { origin, code, pointer, session, key: ptt().key, sent: false };
    hold = press;
    showPress();
    const send = () => {
      if (hold === press && enabled() && ptt().session === session) {
        press.sent = post('ptt_held', { session, origin, held: true });
      }
    };
    // Match the native grace period for ordinary Option/Command chords.
    if (isModifier(code)) press.timer = setTimeout(send, 80);
    else send();
  }
  function release() {
    if (!hold) return;
    const { timer, origin, session, sent } = hold;
    hold = null;
    showPress();
    clearTimeout(timer);
    if (sent) post('ptt_held', { session, origin, held: false });
  }
  function setEditing(value) {
    if (value === editing) return;
    release();
    editing = value;
    post('edit_ptt', { editing });
    render();
  }
  function change(key, fast) {
    if (ptt() && (key !== ptt().key || fast !== ptt().fast)) post('set_ptt', { key, fast });
    setEditing(false);
  }
  function keyCode(e) {
    if (e.code && e.code !== 'Unidentified') return e.code;
    // Some keyboard layouts expose only the modifier name and its side.
    if (mac && e.location === KeyboardEvent.DOM_KEY_LOCATION_RIGHT && isModifier(e.key + 'Right')) {
      return e.key + 'Right';
    }
    return e.key;
  }
  function keyFrom(e) {
    const code = keyCode(e);
    if (!e.shiftKey && isModifier(code)) {
      return Object.entries(modifierFlag).some(([key, flag]) => key !== code && e[flag]) ? '' : code;
    }
    const key = (e.shiftKey ? 'Shift+' : '') + code;
    return !e.metaKey && !e.ctrlKey && !e.altKey && isFunction(key) ? key : '';
  }
  function keyDown(e) {
    if (editing) {
      if (e.key === 'Tab') { setEditing(false); return; }
      e.preventDefault();
      e.stopImmediatePropagation();
      if (e.key === 'Escape') { setEditing(false); return; }
      if (e.isComposing || e.repeat || e.key === 'Shift') return;
      const key = keyFrom(e);
      if (key) change(key, ptt().fast);
      else setText($('key-guidance'), uiText('이 조합은 쓸 수 없습니다. ') + instructions());
      return;
    }
    const code = keyCode(e);
    if (hold?.origin === 'window' && code !== hold.code) release();
    if (!enabled() || e.isComposing || e.defaultPrevented) return;
    const buttonKey = e.target === mic && ['Space', 'Enter'].includes(e.code)
      && !e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey;
    const fallback = ptt().scope === 'window' && keyFrom(e) === ptt().key
      && !e.target.closest?.('input:not([type="checkbox"]), textarea, select, [contenteditable="true"]');
    if (!buttonKey && !fallback) return;
    if (!isModifier(code)) e.preventDefault();
    if (!e.repeat) start(buttonKey ? 'button' : 'window', code);
  }
  document.addEventListener('keydown', keyDown, true);
  document.addEventListener('keyup', e => {
    if (!hold) return;
    // On release a layout may omit the side or the physical code entirely.
    // Never leave a window microphone open after its modifier flag clears.
    const flag = modifierFlag[hold.code];
    const modifierUp = hold.origin === 'window' && ((flag && !e[flag])
      || (e.key === 'Shift' && ptt()?.key.startsWith('Shift+')));
    if (hold.code === keyCode(e) || modifierUp) release();
  }, true);
  function loseFocus() { release(); setEditing(false); }
  window.addEventListener('blur', loseFocus);
  document.addEventListener('visibilitychange', () => { if (document.hidden) loseFocus(); });
  document.addEventListener('compositionstart', release);
  mic.addEventListener('pointerdown', e => {
    if (!enabled() || e.button !== 0 || e.isPrimary === false || hold) return;
    e.preventDefault();
    mic.focus({ preventScroll: true });
    if (mic.hasPointerCapture?.(e.pointerId) === false) {
      try { mic.setPointerCapture(e.pointerId); } catch { /* Window release remains active. */ }
    }
    start('button', 'Pointer', e.pointerId);
  });
  for (const name of ['pointerup', 'pointercancel', 'lostpointercapture']) {
    document.addEventListener(name, e => { if (hold?.pointer === e.pointerId) release(); }, true);
  }
  mic.addEventListener('blur', () => { if (hold?.origin === 'button') release(); });
  mic.addEventListener('click', () => {
    if (!holding()) post('toggle_microphone');
    else if (getState().inputs.microphone.state === 'error') post('retry_microphone');
    else if (!ptt().session) options.click();
  });
  options.addEventListener('click', () => {
    if (modalOpen() || !ptt()) return;
    release();
    menu.showModal();
    render();
    options.setAttribute('aria-expanded', 'true');
    modes.find(b => b.getAttribute('aria-pressed') === 'true')?.focus();
  });
  menu.addEventListener('close', () => {
    setEditing(false);
    options.setAttribute('aria-expanded', 'false');
  });
  for (const button of modes) {
    button.addEventListener('click', () => {
      const mode = button.dataset.micMode;
      setEditing(false);
      if (mode !== ptt().mode) post('set_microphone_mode', { mode });
      menu.close();
    });
  }
  capture.addEventListener('click', () => setEditing(!editing));
  capture.addEventListener('blur', () => setEditing(false));
  reset.addEventListener('click', () => change(defaultKey, ptt().fast));
  $('shortcut-retry').addEventListener('click', () => {
    if (holding() && limited(ptt())) post('ptt_permission');
  });
  $('mic-fast').addEventListener('change', e => change(ptt().key, e.target.checked));

  function render() {
    const state = getState();
    const value = ptt();
    const mode = value?.mode;
    const armed = mode === 'hold';
    const key = $('mic-key');
    const alert = $('ptt-alert');
    options.hidden = !value;
    options.disabled = mic.disabled;
    if ((!value || options.disabled || dom.controls.hidden) && menu.open) menu.close();
    if (hold && (!enabled() || value.session !== hold.session ||
        (hold.origin === 'window' && (value.scope !== 'window' || hold.key !== value.key)))) release();
    if (nativePress && (!armed || value.session !== nativePress.session || value.key !== nativePress.key)) {
      nativePress = null;
    }
    showPress();
    alert.hidden = !value?.notice || dom.controls.hidden;
    setText(alert, uiText(value?.notice || ''));
    mic.dataset.mode = mode || '';
    mic.setAttribute('aria-label', armed ? uiText('누른 채 말하기') : uiText('마이크'));
    mic.setAttribute('aria-keyshortcuts', modifier + '+2');
    options.removeAttribute('aria-keyshortcuts');
    if (armed) {
      const name = display(value);
      const scope = limited(value) ? uiText(' · 이 창에서만') : '';
      setText(key, display(value, true));
      const error = state.inputs.microphone.state === 'error';
      mic.title = error ? uiText('마이크 다시 연결')
        : mic.dataset.holdState === 'live' ? uiText('마이크 · ') + dom.microphoneState.textContent + scope
        : uiPhrase('{key} 또는 마이크 버튼을 누른 채 말하세요', 'Hold {key} or the microphone button to speak', { key: name }) + scope;
      if (isFunction(value.key) && (name === value.key || platform === 'windows')) mic.setAttribute('aria-keyshortcuts', value.key);
      else mic.removeAttribute('aria-keyshortcuts');
      options.setAttribute('aria-keyshortcuts', modifier + '+2');
    }
    options.title = uiText('마이크 입력 방식 · 켜기/끄기 ') + commandText('2');
    if (!menu.open || !value) return;
    reset.title = uiText('단축키 기본값으로 복원 (') + label(defaultKey) + ')';
    reset.setAttribute('aria-label', reset.title);
    if (!mac) setText($('mic-fast-hint'), uiText('마이크를 연결해 두고 누르는 동안만 음성을 인식합니다.'));
    for (const button of modes) button.setAttribute('aria-pressed', String(button.dataset.micMode === mode));
    setText($('mic-mode-help'), armed ? uiText('번역 중 단축키나 마이크 버튼을 길게 누르세요.')
      : mode === 'always' ? uiText('번역 중 마이크를 계속 사용합니다.') : '');
    $('hold-options').hidden = !armed;
    if (armed) {
      capture.setAttribute('aria-pressed', String(editing));
      setText(capture, editing ? uiText('키 누르기…') : display(value));
      setText($('key-guidance'), editing ? instructions() + uiText(' · Esc 취소') : '');
      capture.title = editing ? uiText('단축키 변경 취소') : uiText('단축키 변경');
      reset.disabled = value.key === defaultKey;
      $('mic-fast').checked = value.fast;
      const monitoring = isModifier(value.key);
      const reason = limited(value) ? value.reason : '';
      setText($('shortcut-scope'), value.held ? $('mic-feedback').textContent :
        reason ? uiText('CueThread 창에서만 사용') :
        !value.session ? uiText('번역 시작 시 사용 범위 확인') :
        !value.label ? uiText('단축키 등록 확인 중') :
        value.scope === 'global' ? uiText('다른 앱에서도 사용 가능') : uiText('CueThread 창에서만 사용'));
      setText($('shortcut-reason'), uiText(reason));
      const retry = $('shortcut-retry');
      retry.hidden = !reason;
      setText(retry, monitoring ? uiText('권한 설정') : uiText('다시 확인'));
    }
    positionMenu(menu, options, true);
  }
  const holdKey = () => holding() ? display(ptt()) : '';
  return { command, commandText, enterName, holdKey, render };
}
