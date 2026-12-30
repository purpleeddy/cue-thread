(() => {
  'use strict';
  const $ = (id) => document.getElementById(id);
  const dom = {
    titleBar: document.querySelector('.app-header'),
    library: $('session-library'), libraryTitle: $('library-title'), newSession: $('new-session'), firstSession: $('first-session'),
    libraryEmpty: $('library-empty'), libraryBrowser: $('library-browser'), libraryCount: $('library-count'), librarySearch: $('library-search'),
    libraryList: $('library-list'), noResults: $('library-no-results'), libraryMessage: $('library-message'),
    toolbar: $('session-toolbar'), back: $('library-back'), archiveActions: $('archive-actions'), reveal: $('reveal-session'),
    trash: $('trash-session'), trashDialog: $('trash-dialog'), trashTarget: $('trash-target'), confirmTrash: $('confirm-trash'),
    archivedHeading: $('archived-heading'), archiveTitle: $('archive-title'), archiveMeta: $('archive-meta'),
    conversation: $('conversation'), controls: $('session-controls'), review: $('session-review'), reviewTitle: $('review-title'),
    reviewDuration: $('review-duration'), titleInput: $('session-title'), save: $('save-session'), discardReview: $('discard-review'),
    discardDialog: $('discard-dialog'), discardTitle: $('discard-title'), discardHelp: $('discard-help'), confirmDiscard: $('confirm-discard'),
    models: $('models-dialog'), modelsButton: $('models-button'),
    settings: $('settings-dialog'), settingsButton: $('settings-button'), closeSettings: $('close-settings'),
    record: $('record-button'), recordLabel: $('record-label'), recordIcon: $('record-icon'),
    systemInput: $('system-input'), microphoneInput: $('microphone-input'),
    systemState: $('system-input-state'), microphoneState: $('microphone-input-state'),
    status: $('status-text'), indicator: $('session-indicator'), phase: $('phase-label'), elapsed: $('elapsed'),
    scroll: $('transcript-scroll'), list: $('caption-list'), empty: $('empty-state'),
    hint: $('listening-hint'), hintText: $('listening-text'), jump: $('jump-latest'), dropped: $('dropped-note'),
    history: $('history-controls'), older: $('load-older-captions'), newer: $('load-newer-captions'), historyRange: $('history-range'),
    notice: $('notice'), noticeTitle: $('notice-title'), noticeText: $('notice-text'), recovery: $('recovery-button'),
    speakerModel: $('speaker-model'), speakerNotice: $('speaker-notice')
  };
  const phases = new Set(['idle', 'starting', 'live', 'finishing', 'stopped', 'error']);
  const inputStates = new Set(['off', 'ready', 'starting', 'active', 'error']);
  const inputSignals = new Set(['waiting', 'quiet', 'speech', 'stalled']);
  const inputLabels = { get system() { return state.chrome ? 'Chrome' : uiText('시스템 소리'); }, get microphone() { return uiText('마이크'); } };
  const inputStateLabels = { get off() { return uiText('끔'); }, get ready() { return uiText('켬'); }, get starting() { return uiText('연결 중'); }, get active() { return uiText('연결됨'); }, get error() { return uiText('확인 필요'); } };
  const signalLabels = { get waiting() { return uiText('입력 대기'); }, get quiet() { return uiText('소리 대기'); }, get speech() { return uiText('음성 감지'); }, get stalled() { return uiText('신호 없음'); } };
  const captionStatuses = new Set(['partial', 'translating', 'checking', 'final', 'uncertain', 'untranslated']);
  const statusLabels = { get partial() { return uiText('듣는 중'); }, get translating() { return uiText('번역 중'); }, get checking() { return uiText('재확인 중'); }, get final() { return uiText('완료'); }, get uncertain() { return uiText('확인 필요'); }, get untranslated() { return uiText('원문'); } };
  const phaseLabels = { get idle() { return uiText('시작 전'); }, get starting() { return uiText('준비 중'); }, get live() { return uiText('번역 중'); }, get finishing() { return uiText('마무리 중'); }, get stopped() { return uiText('번역 종료'); }, get error() { return uiText('확인 필요'); } };
  const nodes = new Map();
  const finiteMs = (value) => Number.isFinite(value) && value >= 0 ? value : 0;
  const text = (value) => typeof value === 'string' ? value : '';
  const emptyLibrary = { audio: readAudio(), show: false, sessions: [], selected: null, message: '', busy: false, can_save: false };
  let state = { phase: 'idle', status: '', action: '', elapsed_ms: 0, models: { profiles: [], tiers: [], hy: false, qwen: false, installing: false, message: '' }, inputs: { system: { enabled: true, state: 'ready' }, microphone: { enabled: false, state: 'off' } }, captions: [], history: { older_count: 0, newer_count: 0, evicted: 0, translation_omitted: 0, preview_skipped: 0 }, library: { ...emptyLibrary, show: true } };
  let nativeReady = false;
  let elapsedAnchor = performance.now();
  let timer = null;
  let followLatest = true;
  let pendingFrame = 0;
  let bottomMotion = null;
  let bottomImmediate = false;
  let writtenScrollTop = null;
  let historyRequest = '';
  let historyRequestTimer = null;
  let displayedView = '';
  let libraryListKey = '';
  const libraryRows = new Map();
  let focusedSessionId = '';
  let savingDraft = false;
  let discardIntent = '';
  let trashSessionId = '', audioOnly = false;
  let prepareAfterDiscard = false;
  const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');
  const active = () => ['live', 'starting', 'finishing'].includes(state.phase);
  const speechLocked = () => state.speechService && active();
  function speechInputNotice() {
    if (!state.speechService || active()) return '';
    const { system, microphone } = state.inputs;
    if (system.enabled === microphone.enabled)
      return uiText('Codex Live에서는 시스템 소리 또는 항상 켜진 마이크 중 하나만 선택하세요.');
    if (microphone.enabled && state.ptt?.mode === 'hold')
      return uiPhrase('마이크 입력 방식을 ‘계속 켬’으로 변경하세요.', 'Set the microphone to “Always on” to start.');
    return '';
  }
  const noInputs = () => !state.inputs.system.enabled && !state.inputs.microphone.enabled;
  const modelsMissing = () => state.chrome !== 'mirror' && nativeReady &&
    (!state.models.hy || !state.models.qwen || state.models.retest_required || state.models.unsupported);
  const recoveryAction = () => state.action || (modelsMissing() ? 'models' : '');
  const dialogs = Array.from(document.querySelectorAll('dialog'));
  const modalOpen = () => dialogs.some(dialog => dialog.open);
  function positionMenu(menu, button, above) {
    const box = button.getBoundingClientRect();
    const edge = 12;
    const room = above ? box.top : innerHeight - box.bottom;
    menu.style.setProperty('--menu-room', Math.max(160, room - edge - 6) + 'px');
    menu.style.left = Math.max(edge, Math.min(box.right - menu.offsetWidth, innerWidth - menu.offsetWidth - edge)) + 'px';
    menu.style[above ? 'bottom' : 'top'] = (above ? innerHeight - box.top + 6 : box.bottom + 6) + 'px';
  }
  for (const [id, anchor, above] of [['microphone-menu', 'microphone-options', true], ['translation-menu', 'models-button', false]]) {
    const menu = $(id);
    menu.querySelector('.menu-close').addEventListener('click', () => menu.close());
    window.addEventListener('resize', () => { if (menu.open) positionMenu(menu, $(anchor), above); });
  }
  const nearBottom = () => dom.scroll.scrollHeight - dom.scroll.scrollTop - dom.scroll.clientHeight < 2;
  const currentView = () => {
    if (state.library.selected) return 'archive';
    if (state.library.show) return 'library';
    if (state.library.can_save && ['stopped', 'error'].includes(state.phase)) return 'review';
    return 'translation';
  };
  function observeTitleBar() {
    const bridge = window.webkit?.messageHandlers?.cueTitleBar;
    if (!bridge) return;
    const update = () => {
      if (modalOpen()) { bridge.postMessage(null); return; }
      // The native drag overlay must pass all title bar controls through to WebKit.
      const button = $('header-actions').getBoundingClientRect();
      bridge.postMessage({
        width: window.innerWidth, height: window.innerHeight,
        bottom: dom.titleBar.getBoundingClientRect().bottom,
        settingsX: button.left, settingsY: button.top,
        settingsWidth: button.width, settingsHeight: button.height,
      });
    };
    const resize = new ResizeObserver(update);
    resize.observe(dom.titleBar);
    resize.observe($('header-actions'));
    window.addEventListener('resize', update);
    const changes = new MutationObserver(update);
    for (const dialog of dialogs) changes.observe(dialog, { attributes: true, attributeFilter: ['open'] });
    update();
  }
  const formatTime = (value) => {
    const total = Math.floor(finiteMs(value) / 1000);
    const hours = Math.floor(total / 3600);
    const minutes = Math.floor(total / 60) % 60;
    const seconds = total % 60;
    return (hours ? String(hours).padStart(2, '0') + ':' : '') + String(minutes).padStart(2, '0') + ':' + String(seconds).padStart(2, '0');
  };
  const {
    setText, speakerAvatars, speakerValue, makeSpeaker, updateSpeaker,
    clearCaptionHighlight, translationState, updateTranslation
  } = createCaptionRenderer(speechLocked);
  const platform = document.documentElement.dataset.desktop || 'macos';
  const desktop = platform !== 'macos';
  const windows = platform === 'windows';
  const linux = platform === 'linux';
  const fileManager = () => windows ? uiText('파일 탐색기') : linux ? uiText('파일 관리자') : 'Finder';
  function renderFolderLabels() {
    const app = fileManager();
    setText($('reveal-session-label'), uiPhrase('{app}에서 보기', 'Show in {app}', { app }));
    dom.reveal.title = uiPhrase('번역 기록을 {app}에서 보기', 'Show session in {app}', { app });
    $('reveal-models').title = uiPhrase('모델 폴더를 {app}에서 보기', 'Show models folder in {app}', { app });
    for (const button of [dom.reveal, $('reveal-models')]) button.setAttribute('aria-label', button.title);
  }
  renderFolderLabels();
  let queue = Promise.resolve();
  function post(type, payload = {}) {
    if (desktop) {
      queue = queue.then(() => window.cueDesktop.post({ type, ...payload }))
        .catch(() => {
          if (type === 'save_vocabulary') receiveTerms({ error: uiText('저장하지 못했습니다. 앱 연결을 확인하고 다시 시도하세요.') });
          else if (type === 'set_language') renderLanguage();
          else showLibraryMessage(uiText('앱 연결을 확인해 주세요.'));
        });
      return true;
    }
    const handler = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.cue;
    if (!handler || typeof handler.postMessage !== 'function') {
      dom.notice.hidden = false;
      dom.notice.dataset.action = '';
      dom.notice.classList.add('error');
      dom.noticeTitle.textContent = uiText('앱에 연결할 수 없습니다');
      dom.noticeText.textContent = uiText('CueThread 앱 창에서 다시 열어 주세요.');
      dom.recovery.hidden = true;
      if (currentView() === 'library' || currentView() === 'archive') showLibraryMessage(uiText('앱에 연결할 수 없습니다. CueThread 앱 창에서 다시 열어 주세요.'));
      return false;
    }
    try { handler.postMessage({ type, ...payload }); return true; }
    catch (_) {
      dom.notice.hidden = false;
      dom.notice.dataset.action = '';
      dom.notice.classList.add('error');
      dom.noticeTitle.textContent = uiText('앱 연결을 확인해 주세요');
      dom.noticeText.textContent = uiText('CueThread를 다시 열어 연결하세요.');
      dom.recovery.hidden = true;
      if (currentView() === 'library' || currentView() === 'archive') showLibraryMessage(uiText('앱 연결을 확인해 주세요. CueThread를 다시 열어 연결하세요.'));
      return false;
    }
  }
  const controls = { $, dom, getState: () => state, post, setText, modalOpen, positionMenu };
  const shortcuts = createShortcutControls({ ...controls, resetMicMeter });
  const saveTitle = dom.save.title;
  const translationPicker = createTranslationPicker({
    ...controls, openModelSettings, modelWave, modelAction,
    componentOptions: (part, choices) => captionModels.options(part, state, {
      choices, size, space, enoughSpace: p => enoughSpace(p, state.models.free_bytes, state.phase === 'live'),
      modelLocked, busy: jobBusy() || pendingModel
    })
  });

  function updateTimer() {
    const elapsed = state.elapsed_ms + (state.phase === 'live' ? performance.now() - elapsedAnchor : 0);
    setText(dom.elapsed, formatTime(elapsed));
    if (state.library.audio.enabled) setText($('audio-elapsed'), formatTime(elapsed));
    dom.elapsed.setAttribute('datetime', 'PT' + Math.floor(elapsed / 1000) + 'S');
  }
  function syncTimer() {
    updateTimer();
    if (state.phase === 'live' && timer === null) timer = setInterval(updateTimer, 1000);
    else if (state.phase !== 'live' && timer !== null) { clearInterval(timer); timer = null; }
  }
  function makeCaption(id) {
    const article = document.createElement('article');
    article.className = 'caption';
    article.dataset.captionId = id;
    article.dataset.speakerId = '';
    const meta = document.createElement('div'); meta.className = 'caption-meta';
    const time = document.createElement('time'); time.className = 'caption-time';
    const status = document.createElement('span'); status.className = 'caption-state';
    const source = document.createElement('span'); source.className = 'caption-source';
    const bubble = document.createElement('div'); bubble.className = 'caption-bubble';
    const { speaker, avatar, avatarIcon } = makeSpeaker();
    meta.append(avatar, time);
    const labels = document.createElement('div'); labels.className = 'caption-labels'; labels.append(speaker, source, status);
    const translation = document.createElement('p'); translation.className = 'caption-text'; translation.lang = 'ko';
    const english = document.createElement('p'); english.className = 'original-text';
    const review = document.createElement('details'); review.className = 'caption-review';
    const summary = document.createElement('summary'); summary.textContent = uiText('확인 사유');
    const uncertain = document.createElement('p'); uncertain.className = 'uncertain-note';
    review.append(summary, uncertain);
    bubble.append(labels, translation, english, review);
    article.append(meta, bubble);
    return {
      article, meta, time, speaker, avatarIcon, source, status, translation, review, uncertain, english,
      caption: null, speakerValue: null, continued: false, reserveTranslation: false,
      translationText: '', translationValue: '', translationRevised: false, highlightTimer: null,
      listenTarget: null, jump: null
    };
  }
  function updateCaption(node, caption, continued, reserveTranslation) {
    const localeChanged = node.locale !== document.documentElement.lang;
    const speakerChanged = updateSpeaker(node, caption.speaker, localeChanged);
    const streaming = !!speechLocked() && caption.status === 'partial';
    const { text: korean, reflow } = translationState(node, caption.korean, caption.clear_translation,
      node.caption && node.caption.at_ms !== caption.at_ms);
    if (caption.clear_translation || reflow) node.translationRevised = false;
    else if (node.translationText && korean && node.translationText !== korean &&
      !(speechLocked() && korean.startsWith(node.translationText))) node.translationRevised = true;
    // Refining speaker identity must not touch the text, details state, or follow-latest control.
    reserveTranslation = reserveTranslation && !korean && state.language?.show_original !== false;
    const previous = node.caption;
    const showOriginal = state.language?.show_original !== false;
    const contentChanged = node.streaming !== streaming || node.showOriginal !== showOriginal || node.translation.lang !== state.captionTarget
      || localeChanged || !previous || previous.source !== caption.source || previous.at_ms !== caption.at_ms
      || previous.english !== caption.english || node.translationText !== korean || previous.status !== caption.status
      || previous.revised !== caption.revised || previous.reason !== caption.reason
      || node.continued !== continued || node.reserveTranslation !== reserveTranslation;
    if (!speakerChanged && !contentChanged) return false;
    const revised = caption.revised || node.translationRevised;
    const retainedTranslation = caption.status === 'untranslated' && Boolean(korean);
    const failed = caption.status === 'untranslated' && !retainedTranslation && !showOriginal;
    const statusLabel = failed ? uiText('번역 실패') : retainedTranslation ? uiText('이전 번역') : statusLabels[caption.status];
    const label = formatTime(caption.at_ms) + ', ' + (caption.speaker ? node.speaker.getAttribute('aria-label') + ', ' : '') + inputLabels[caption.source] + ', ' + statusLabel + (revised ? uiText(', 정정됨') : '');
    if (node.article.getAttribute('aria-label') !== label) node.article.setAttribute('aria-label', label);
    if (!contentChanged) return false;
    node.streaming = streaming;
    node.article.classList.toggle('streaming-speech', streaming);
    node.showOriginal = showOriginal;
    node.translation.lang = state.captionTarget;
    node.locale = document.documentElement.lang;
    node.caption = caption;
    node.continued = continued;
    node.article.classList.toggle('continued', continued);
    node.reserveTranslation = reserveTranslation;
    const pending = !['final', 'uncertain', 'untranslated'].includes(caption.status);
    const sourceOnly = showOriginal && !korean && Boolean(caption.english);
    node.article.dataset.status = caption.status;
    node.article.dataset.sourceOnly = String(sourceOnly);
    node.article.dataset.reserveTranslation = String(reserveTranslation);
    node.article.dataset.source = caption.source;
    node.article.setAttribute('aria-busy', String(pending));
    setText(node.time, formatTime(caption.at_ms));
    node.time.toggleAttribute('data-long', caption.at_ms >= 3600000);
    node.time.setAttribute('datetime', 'PT' + Math.floor(caption.at_ms / 1000) + 'S');
    setText(node.status, sourceOnly && caption.status === 'final' ? uiText('원문') : statusLabel);
    node.status.hidden = caption.status === 'final' && !sourceOnly;
    if (revised) node.time.title = uiText('정정됨');
    else node.time.removeAttribute('title');
    node.jump?.setAttribute('aria-label', node.time.textContent + uiText('부터 이어 듣기'));
    if (!previous || previous.source !== caption.source || localeChanged) {
      const button = caption.source === 'system' ? dom.systemInput : dom.microphoneInput;
      const icon = button.querySelector('svg').cloneNode(true);
      icon.querySelector('.input-muted')?.remove();
      node.source.replaceChildren(icon, inputLabels[caption.source]);
    }
    node.translation.hidden = sourceOnly && !reserveTranslation;
    node.translation.setAttribute('aria-hidden', String(reserveTranslation));
    const placeholder = failed ? caption.reason || uiText('번역하지 못했습니다')
      : pending ? uiText('번역 중') : uiText('번역 대기 중');
    updateTranslation(node, korean, reserveTranslation ? '' : placeholder, reflow);
    node.translation.classList.toggle('pending', !korean && !reserveTranslation);
    node.review.hidden = failed || !caption.reason || !['uncertain','untranslated'].includes(caption.status);
    if (localeChanged) setText(node.review.querySelector('summary'), uiText('확인 사유'));
    setText(node.uncertain, node.review.hidden ? '' : caption.reason);
    // The source language follows each utterance, independent of the current settings.
    const koreanSource = /\p{Script=Hangul}/u.test(caption.english);
    node.english.lang = koreanSource ? 'ko' : 'en';
    // During interpretation either stream can catch up and overtake the
    // other repeatedly. Keep the original anchored until the row is final.
    const same = caption.english.trim().normalize() === korean.trim().normalize();
    // When speech already matches the target, use the main line immediately.
    // Keep matching product names in the original while interpreting another language.
    const passthrough = streaming && same && node.english.lang === state.captionTarget;
    node.english.hidden = !showOriginal || !caption.english || (same && (!streaming || passthrough));
    if (streaming && showOriginal && same && !passthrough && caption.english) {
      node.article.dataset.reserveTranslation = 'true';
      node.translation.setAttribute('aria-hidden', 'true');
    }
    setText(node.english, caption.english);
    return true;
  }
  function reconcileCaptions() {
    const wasEmpty = nodes.size === 0;
    const remaining = new Set(state.captions.map(caption => caption.id));
    let changed = false;
    // Remove outgoing rows first so sliding the page never moves every retained row.
    for (const [id, node] of nodes) {
      if (!remaining.has(id)) { clearCaptionHighlight(node); node.article.remove(); nodes.delete(id); changed = true; }
    }
    let previous = null;
    let previousCaption = null;
    let groupStart = 0;
    const latest = state.captions[state.captions.length - 1];
    const reservedId = active() && !state.history.newer_count && latest && latest.english && !latest.korean && ['partial', 'translating', 'checking'].includes(latest.status) ? latest.id : '';
    for (const caption of state.captions) {
      if (!remaining.delete(caption.id)) continue;
      let node = nodes.get(caption.id);
      if (!node) { node = makeCaption(caption.id); nodes.set(caption.id, node); changed = true; }
      // Only collapse adjacent, identified turns. Keep every timed caption in the DOM.
      const gap = previousCaption ? caption.at_ms - previousCaption.at_ms : 0;
      const continued = Boolean(caption.speaker && previousCaption?.speaker?.id === caption.speaker.id &&
        previousCaption.source === caption.source && previousCaption.status === 'final' &&
        caption.status === 'final' && gap >= 0 && gap <= 12000 && caption.at_ms - groupStart <= 30000);
      if (!continued) groupStart = caption.at_ms;
      changed = updateCaption(node, caption, continued, caption.id === reservedId) || changed;
      changed = translationPicker.reviewButton(node, caption) || changed;
      previousCaption = caption;
      const expected = previous ? previous.nextElementSibling : dom.list.firstElementChild;
      if (expected !== node.article) dom.list.insertBefore(node.article, expected);
      previous = node.article;
    }
    const hasCaptions = state.captions.length > 0;
    if (!hasCaptions) dom.scroll.removeAttribute('tabindex');
    else if (dom.scroll.tabIndex !== 0) dom.scroll.tabIndex = 0;
    dom.empty.hidden = hasCaptions || active();
    dom.hint.hidden = !active() || hasCaptions || state.history.newer_count > 0;
    renderFollowState();
    if (changed && followLatest) scheduleBottom(wasEmpty);
  }
  function renderActivity() {
    const waiting = state.ptt?.mode === 'hold' && !state.ptt.held && state.inputs.microphone.enabled;
    const enabled = Object.entries(state.inputs).filter(([source, input]) => input.enabled && !(waiting && source === 'microphone'));
    const speaking = enabled.filter(([, input]) => input.state === 'active' && input.signal === 'speech');
    const starting = enabled.filter(([, input]) => input.state === 'starting');
    const stalled = enabled.filter(([, input]) => input.state === 'active' && input.signal === 'stalled');
    const latest = state.captions[state.captions.length - 1];
    const activityLabels = { partial: state.language?.target || state.bilingual ? uiText('음성 인식 중') : uiText('영어 음성 인식 중'), translating: uiText('번역 중'), checking: uiText('인식 결과를 확인하는 중') };
    const names = entries => entries.map(([source]) => inputLabels[source]).join(' · ');
    const activity = (entries, status) => [names(entries), uiText(status)].filter(Boolean).join(' · ');
    dom.hint.dataset.signal = speaking.length ? 'speech' : stalled.length === enabled.length && stalled.length ? 'stalled' : 'quiet';
    let message;
    if (state.phase === 'finishing') message = uiText('자막을 마무리하는 중');
    else if (state.phase === 'starting') message = state.speechService
      ? uiText('Codex Live에 연결하는 중입니다.') : uiText('선택한 입력과 음성 인식 모델을 준비하는 중');
    else if (waiting && !enabled.length) message = uiText('단축키나 마이크 버튼을 누른 채 말하세요.');
    else if (!enabled.length) message = uiText('아래에서 시스템 소리나 마이크를 켜세요.');
    else if (state.speechService && stalled.length) message = activity(stalled, '신호 없음 · 입력 장치를 확인해 주세요');
    else if (state.speechService && speaking.length && !latest)
      message = activity(speaking, uiPhrase('소리 수신 중 · 첫 자막을 기다리는 중', 'Receiving audio · Waiting for first caption'));
    else if (speaking.length) message = activity(speaking, '듣는 중');
    else if (latest && activityLabels[latest.status]) message = activityLabels[latest.status];
    else if (starting.length) message = activity(starting, '연결 중');
    else if (stalled.length === enabled.length) message = activity(stalled, '신호 없음 · 입력 장치를 확인해 주세요');
    else if (enabled.every(([, input]) => !input.signal)) message = activity(enabled, '연결됨');
    else if (enabled.every(([, input]) => input.signal === 'waiting' || input.signal === 'stalled')) message = activity(enabled.filter(([, input]) => input.signal === 'waiting'), '소리 입력을 기다리는 중');
    else if (state.captions.length) message = uiText('다음 음성 대기 중');
    else message = activity(enabled.filter(([, input]) => input.state === 'active' && input.signal !== 'stalled'),
      state.language?.target || state.bilingual ? '음성 대기 중' : '영어 음성 대기 중');
    setText(dom.hintText, message);
    return message;
  }
  function stopBottom() {
    if (pendingFrame) cancelAnimationFrame(pendingFrame);
    pendingFrame = 0; bottomMotion = null; bottomImmediate = false;
  }
  function pauseFollow(notifyNative = true) {
    const wasFollowing = followLatest;
    followLatest = false;
    stopBottom();
    renderFollowState();
    if (wasFollowing && notifyNative && state.captions.length && currentView() !== 'archive') post('pause_caption_follow');
  }
  function renderFollowState() {
    dom.list.classList.toggle('tracking', followLatest && state.phase === 'live' && !state.history.newer_count);
    dom.jump.hidden = !player.hidden || followLatest || state.captions.length === 0 || currentView() === 'archive';
    setText(dom.jump, uiText('↓ 최신 자막') + (state.history.newer_count ? ' · ' + state.history.newer_count.toLocaleString('ko-KR') + uiText('개') : ''));
  }
  function captureReadingAnchor() {
    if (followLatest) return null;
    const top = dom.scroll.getBoundingClientRect().top;
    const articles = Array.from(dom.list.children);
    const article = articles.find((item) => item.getBoundingClientRect().bottom > top) || articles[articles.length - 1];
    return article ? { article, top: article.getBoundingClientRect().top, scrollTop: dom.scroll.scrollTop } : null;
  }
  function restoreReadingAnchor(anchor) {
    if (!anchor || followLatest) return;
    if (anchor.article.isConnected) dom.scroll.scrollTop += anchor.article.getBoundingClientRect().top - anchor.top;
    else if (historyRequest === 'load_older_captions') dom.scroll.scrollTop = dom.scroll.scrollHeight - dom.scroll.clientHeight;
    else if (historyRequest === 'load_newer_captions') dom.scroll.scrollTop = 0;
    else dom.scroll.scrollTop = anchor.scrollTop;
    writtenScrollTop = dom.scroll.scrollTop;
  }
  function renderHistory() {
    const { older_count: older, newer_count: newer, evicted, translation_omitted: omitted, preview_skipped: skipped } = state.history;
    dom.history.hidden = older + newer === 0;
    dom.older.disabled = !older || Boolean(historyRequest);
    dom.newer.disabled = !newer || Boolean(historyRequest);
    setText(dom.older, uiText('↑ 이전 ') + older.toLocaleString('ko-KR') + uiText('개'));
    setText(dom.newer, uiText('다음 ') + newer.toLocaleString('ko-KR') + uiText('개 ↓'));
    dom.older.setAttribute('aria-label', uiText('이전 자막 보기, 앞에 ') + older.toLocaleString('ko-KR') + uiText('개'));
    dom.newer.setAttribute('aria-label', uiText('다음 자막 보기, 뒤에 ') + newer.toLocaleString('ko-KR') + uiText('개'));
    const first = state.captions[0];
    const last = state.captions[state.captions.length - 1];
    setText(dom.historyRange, first && last ? formatTime(first.at_ms) + '–' + formatTime(last.at_ms) : uiText('자막 기록'));
    const notes = [];
    if (evicted) notes.push(uiText('보관 한도로 오래된 자막 ') + evicted.toLocaleString('ko-KR') + uiText('개 정리'));
    if (omitted) notes.push((state.language?.target || state.bilingual ? uiText('원문으로 남긴 구간 ') : uiText('영어로 남긴 구간 ')) + omitted.toLocaleString('ko-KR') + uiText('개'));
    if (skipped) notes.push(uiText('중간 미리보기 ') + skipped.toLocaleString('ko-KR') + uiText('회 생략'));
    const note = notes.join(' · ');
    dom.dropped.hidden = !note;
    setText(dom.dropped, note);
    dom.dropped.title = note;
    dom.dropped.classList.toggle('attention', Boolean(evicted || omitted));
  }
  function requestHistory(type) {
    if (historyRequest) return;
    followAudio(false);
    pauseFollow(false);
    historyRequest = type;
    // Native snapshots normally arrive immediately. Avoid trapping controls if the bridge fails.
    historyRequestTimer = setTimeout(() => { historyRequest = ''; historyRequestTimer = null; renderHistory(); }, 3000);
    renderHistory();
    if (!post(type)) { clearTimeout(historyRequestTimer); historyRequestTimer = null; historyRequest = ''; renderHistory(); }
  }
  function settleBottom(now) {
    pendingFrame = 0;
    if (!followLatest) { bottomMotion = null; return; }
    const target = Math.max(0, dom.scroll.scrollHeight - dom.scroll.clientHeight);
    const distance = target - dom.scroll.scrollTop;
    // Only ease modest live growth. History loads, explicit jumps and reduced motion land immediately.
    if (bottomImmediate || reducedMotion.matches || !active() || distance < 1 || distance > Math.min(180, dom.scroll.clientHeight / 2)) {
      bottomImmediate = false; bottomMotion = null;
      dom.scroll.scrollTop = target; writtenScrollTop = dom.scroll.scrollTop;
      return;
    }
    if (!bottomMotion) bottomMotion = { from: dom.scroll.scrollTop, started: now };
    const progress = Math.min(1, (now - bottomMotion.started) / 140);
    dom.scroll.scrollTop = bottomMotion.from + (target - bottomMotion.from) * (1 - Math.pow(1 - progress, 3));
    writtenScrollTop = dom.scroll.scrollTop;
    if (progress < 1) pendingFrame = requestAnimationFrame(settleBottom);
    else bottomMotion = null;
  }
  function scheduleBottom(immediate = false) {
    bottomImmediate = bottomImmediate || immediate;
    // Bursts share one layout/scroll pass without delaying visible caption text.
    if (!pendingFrame) pendingFrame = requestAnimationFrame(settleBottom);
  }
  const stages = { get moving() { return uiText('모델 복사 중'); }, get downloading() { return uiText('다운로드 중'); }, get verifying() { return uiText('파일 확인 중'); }, get testing() { return uiText('성능 확인 중'); }, get paused() { return uiText('일시 정지됨'); }, get error() { return uiText('확인 필요'); }, get ready() { return uiText('준비 완료'); } };
  const awaitingTest = job => job?.stage === 'paused' && job.action === 'install' && job.awaiting_test === true;
  const readyForTest = job => job?.stage === 'ready' && (job.action === 'download' || job.test_deferred === true);
  const awaitingVerification = job => job?.stage === 'paused' && job.action === 'download' && job.staged === true;
  const stageLabel = job => awaitingTest(job) ? uiText('성능 검사 대기') :
    awaitingVerification(job) ? uiText('파일 확인 대기') :
    job.id === 'speaker' && job.stage === 'testing' ? uiText('실행 확인 중') : stages[job.stage];
  const size = (bytes) => {
    if (!Number.isFinite(bytes) || bytes < 0) return uiText('확인 중');
    if (bytes < 1000) return bytes + ' B';
    const [unit, divisor] = bytes >= 1e9 ? ['GB', 1e9] : bytes >= 1e6 ? ['MB', 1e6] : ['KB', 1e3];
    return Number((bytes / divisor).toFixed(2)) + ' ' + unit;
  };
  const requiredSpace = (profile, stage) => stage ? profile.stage_required_bytes ?? profile.required_bytes : profile.required_bytes;
  function enoughSpace(profile, free = state.models.free_bytes, stage = false) {
    const required = requiredSpace(profile, stage);
    return profile.installed || !Number.isFinite(free) || !Number.isFinite(required) || free >= required;
  }
  function spaceInfo(profile, stage, showStageCost) {
    if (profile.installed) return profile.installed_bytes
      ? [[uiText('구성 용량'), size(profile.installed_bytes)]] : [[uiText('설치됨')]];
    const parts = [[profile.partial_bytes ? uiText('남은 다운로드') : uiText('추가 다운로드'), size(profile.download_bytes)]];
    if (!stage) parts.push([uiText('필요한 디스크 공간'), size(profile.required_bytes)]);
    if (stage || (showStageCost && profile.stage_required_bytes > profile.required_bytes)) {
      parts.push([uiPhrase('다운로드만 할 때 필요한 공간', 'Disk space needed for download only'), size(requiredSpace(profile, true))]);
    }
    return parts;
  }
  const space = (profile, stage = state.phase === 'live') => [...spaceInfo(profile, stage).map(pair => pair.join(' ')),
    !enoughSpace(profile, state.models.free_bytes, stage) && uiText('공간 부족')].filter(Boolean).join('  ·  ');
  function renderSpace(container, profile, stage, showStageCost) {
    const parts = profile ? spaceInfo(profile, stage, showStageCost) : [];
    const key = JSON.stringify(parts);
    if (container.dataset.key === key) return;
    container.dataset.key = key;
    container.replaceChildren(...parts.map(([label, amount]) => {
      const line = document.createElement('span');
      line.append(label);
      if (amount) {
        const value = document.createElement('strong');
        value.textContent = amount;
        line.append(' ', value);
      }
      return line;
    }));
  }
  const profileById = (id) => id === 'speaker' ? state.models.speaker_profile : state.models.profiles?.find(p => p.id === id);
  const jobBusy = () => state.models.installing || ['moving', 'downloading', 'verifying', 'testing', 'paused'].includes(state.models.job?.stage);
  const orphaned = job => job?.stage === 'paused' && job.action === 'orphan';
  const resumeBlocked = job => job?.stage === 'paused' && (job.resume_blocked || profileById(job.id)?.available === false);
  let pendingConsent = '';
  const speakerSettingError = job => job?.stage === 'error' && ['speaker_on', 'speaker_off'].includes(job.action);
  let pendingModel = false;
  // Only a user-requested switch may dismiss the dialog that initiated it.
  // Keep the original button and layout through verification and first use.
  let switching = null;
  function beginSwitch(id, command) {
    const dialog = dom.models.open;
    const button = !dialog ? null : modelMode === 'installed'
      ? installedHeading(id)?.parentElement.querySelector('[data-command="activate_profile"]')
      : modelSetup.primary;
    switching = { id, command, dialog, button };
  }
  function switchingLabel() {
    return state.models.job?.stage === 'testing' ? uiText('성능 확인 중') : uiText('모델 변경 중');
  }
  function finishSwitch(m) {
    if (!switching) return;
    const { id, command, dialog } = switching;
    const job = m.job || {};
    if (jobBusy() && job.id === id && job.stage !== 'paused') return;
    switching = null;
    const checked = job.measurement;
    const pendingWarning = checked?.needs_review || (!job.reused_measurement &&
      (checked?.content_warning || checked?.slow || checked?.limited));
    const applied = m.current === id && m.active === id && !jobBusy() &&
      (command === 'select_translation' || (job.stage === 'ready' && job.id === id &&
        !job.speaker_error && !job.test_deferred && !job.confirmation_required && !pendingWarning && job.action !== 'download' && job.action !== 'benchmark'));
    if (applied && dialog && dom.models.open && !$('remove-dialog').open) {
      dom.models.close();
      dom.modelsButton.focus({ preventScroll: true });
    }
  }
  let awaitingModels = false;
  let comparisonKey = '';

  // The installed default stays active for recovery after a quick translation change.
  const restoresDefault = (command, id) => command === 'activate_profile' && id === state.models.active &&
    state.models.current && id !== state.models.current && !!state.translations?.default_local;
  function modelLocked(command, id) {
    const m = state.models, job = m.job || {};
    if (!nativeReady || m.scanning || pendingModel || (m.selection_unreadable && command !== 'analyze_device')) return true;
    const profile = id && profileById(id);
    if (captionModels.requiresActivation(profile) && (command === 'install_models' ||
        (command === 'activate_profile' && testFirst(profile)))) return true;
    if (command === 'resume_test' && (!awaitingTest(job) || job.id !== id || resumeBlocked(job))) return true;
    if (command === 'resume_install' && (orphaned(job) || resumeBlocked(job) || awaitingVerification(job))) return true;
    if (command === 'activate_profile' && (needsRetest(profile) ||
      (profile?.test_blocked && profile.test_first && !restoresDefault(command, id)))) return true;
    if (command === 'download_models' && testBlocked(profile)) return true;
    // A verified pair can switch using a cached sample even while new tests are deferred.
    const testing = command === 'trial_models' || command === 'benchmark_models' ||
      command === 'resume_test' || (command === 'resume_install' && job.action === 'trial');
    if (testing && (profile?.test_blocked || profile?.test_deferred || deferTest(profile))) return true;
    if (profile?.test_deferred && (command === 'install_models' ||
      (command === 'activate_profile' && deferTest(profile) && !restoresDefault(command, id)))) return true;
    if (restoresDefault(command, id) && (state.library.selected || state.library.busy)) return true;
    if (!active()) return false;
    if (state.phase !== 'live' || !id || id === 'speaker') return true;
    if (command === 'download_models') return jobBusy();
    return job.action !== 'download' || job.id !== id ||
      !['pause_install', 'resume_install', 'cancel_install'].includes(command);
  }
  function modelAction(type, id, removal, confirmed = false) {
    const clear = type === 'remove_model_components' || type === 'clear_partials';
    const globalAction = clear || type === 'analyze_device' || type === 'clear_performance';
    if (modelLocked(type, id) || (!globalAction && !profileById(id))) return;
    if (type === 'clear_performance' && (!state.models.usage_history || jobBusy())) return;
    const accepted = confirmed || (id && warningId === warningKey(id));
    const token = type === 'activate_profile' && accepted && profileById(id)?.warning_token;
    if (restoresDefault(type, id)) {
      // This pair is already verified. Restore it through the same path as a quick pick.
      const choice = { id: state.translations.default_local, confirmed: !!accepted };
      if (token) choice.warning_token = token;
      if (post('select_translation', choice)) {
        beginSwitch(id, 'select_translation');
        warningId = pairNote = removalNotice = '';
        pendingModel = true;
        renderModels();
      }
      return;
    }
    const payload = globalAction ? {} : { id };
    if (token) payload.warning_token = token;
    if (type === 'install_models' && dom.models.open && !modelSetup.card.hidden &&
        id === modelSetup.primary.dataset.id && !$('speaker-offer').hidden) {
      payload.include_speaker = !$('include-speaker').disabled && $('include-speaker').checked;
    }
    if (clear) {
      if (!removal?.token || jobBusy()) return;
      payload.token = removal.token;
      if (type === 'remove_model_components') payload.keys = removal.keys;
    }
    if (post(type, payload)) {
      removalNotice = '';
      if (id !== 'speaker' && ['activate_profile', 'install_models'].includes(type)) beginSwitch(id, type);
      // The optional speaker model is independent of the pair being compared.
      if (id === 'speaker') {
        if (modelSetup.primary.dataset.id !== 'speaker') browsing = modelSetup.primary.dataset.id;
      } else if (type !== 'analyze_device') {
        const keepPreview = ['trial_models', 'benchmark_models', 'download_models', 'resume_test'].includes(type) ||
          (type === 'resume_install' && ['install', 'trial', 'download'].includes(state.models.job?.action));
        if (clear || (modelMode === 'presets' && !switching && !keepPreview)) browsing = '';
        else if (id) browsing = id;
        pairNote = '';
      }
      warningId = '';
      if (dom.models.open && !switching) dom.models.scrollTop = 0;
      pendingModel = true;
      renderModels();
    }
  }

  const fitLabels = {
    get measured_good() { return [uiText('샘플 속도 검사 통과'), uiText('실행 확인')]; },
    get estimated_good() { return [uiText('원활한 실행 예상'), uiText('원활 예상')]; },
    get content_warning() { return [uiText('샘플 내용 확인 필요'), uiText('내용 확인')]; },
    get possible_lag() { return [uiText('자막 지연 가능'), uiText('지연 주의')]; },
    get unsupported() { return [uiText('실행 불가'), uiText('실행 불가')]; },
    get unknown() { return [uiText('확인 필요'), uiText('확인 필요')]; }
  };
  const goodFit = profile => ['estimated_good', 'measured_good'].includes(profile?.suitability);
  const needsRetest = p => !!(p?.failed || p?.needs_review);
  const compatible = p => p.available && p.suitability !== 'unsupported' && !needsRetest(p);
  const eligible = p => p && compatible(p) && !p.test_blocked && !p.usage_warning &&
    !p.related_warning && !p.content_warning && !p.slow && !p.limited;
  const suggestible = p => eligible(p) && !captionModels.directOnly(p);

  function readModels(value, translations) {
    const models = modelCopy(value && typeof value === 'object' ? value : {});
    const catalog = new Map();
    for (const profile of Array.isArray(models.profiles) ? models.profiles : []) {
      const id = text(profile?.id);
      if (id === 'speaker' || !/^[a-z][a-z0-9_-]{0,63}$/.test(id) || catalog.has(id)) continue;
      catalog.set(id, modelCopy(profile));
    }
    const profiles = [...catalog.values()];
    const order = new Set(Array.isArray(models.tiers) ? models.tiers : catalog.keys());
    const base = catalog.get(models.active);
    const local = catalog.get(translations?.local_profile);
    const selected = base && local?.installed && local.qwen === base.qwen ? local : base;
    const current = models.hy === true && models.qwen === true && selected ? selected.id : '';
    // System recommendations survive a temporary load spike. The live checks
    // below still guard installation and display any resource warnings.
    const suggested = catalog.get(models.recommended);
    const recommended = suggestible(suggested) && order.has(suggested.id) && !suggested.test_first ? suggested.id : '';
    const test = catalog.get(models.trial);
    const trial = suggestible(test) && test.id !== recommended ? test.id : '';
    const other = catalog.get(models.alternative);
    const alternative = suggestible(other) && other.id !== recommended && !other.test_first ? other.id : '';
    const tested = models.job?.stage === 'ready' && catalog.get(models.job.id);
    const retest = tested?.installed && (tested.needs_review || tested.content_warning) && tested.id;
    const tiers = [...order].filter(id => {
      const p = catalog.get(id);
      return p && (id === current || (!captionModels.directOnly(p) && (id === retest || compatible(p))));
    });
    // The native host normally sends at most four IDs, including the current pair.
    if (current && !tiers.includes(current)) tiers.push(current);
    while (tiers.length > 4) {
      const index = tiers.findLastIndex(id => id !== current && id !== recommended && id !== retest);
      tiers.splice(index, 1);
    }
    return {
      ...models,
      profiles, tiers, current, trial, alternative, recommended,
      memory_saver: tiers.includes(models.memory_saver) && suggestible(catalog.get(models.memory_saver)) ? models.memory_saver : '',
      speaker_profile: models.speaker_profile?.id === 'speaker' ? modelCopy(models.speaker_profile) : null,
      hy: models.hy === true, qwen: models.qwen === true,
      installing: models.installing === true, message: uiText(text(models.message)), job: modelCopy(models.job)
    };
  }
  // Browsing never posts a command or changes the active model.
  let browsing = '', reviewOnOpen = '', warningId = '', dismissedError = null;
  function warningKey(id) {
    const profile = profileById(id);
    return JSON.stringify([id, profile?.warning_token, confirmationFor(profile), loadWarning(profile)]);
  }
  let modelMode = 'presets', pairNote = '', expandedProfile = '', removalNotice = '';
  // A temporary opportunity to run a test never changes the initial choice.
  const selectionOrder = m => [browsing, m.recommended, m.current, m.memory_saver];
  const selectionId = m => selectionOrder(m).find(id => m.tiers.includes(id));
  function selectModel(id, pairing = '') {
    if (!profileById(id) || jobBusy() || pendingModel) return;
    browsing = id;
    pairNote = pairing;
    warningId = '';
    renderModels();
  }
  const testFirst = p => captionModels.testFirst(state.models, p);
  const testBlocked = p => captionModels.testBlocked(state.models, p);
  const downloadClosed = p => p?.offline_only && !p.installed;
  const loadWarning = profile => captionModels.loadStatus(state.models, profile)?.message || '';
  const modelWarning = p => loadWarning(p) || usageWarning(p) || text(p.related_warning);
  const manualTestReady = p => p.manual_test && Number.isFinite(state.models.available_memory) &&
    state.models.available_memory >= p.memory_bytes;
  const deferTest = p => (testFirst(p) && !manualTestReady(p) && !!loadWarning(p)) ||
    captionModels.untestedDeferred(p) || (p?.test_deferred && needsRetest(p));
  function lagRisk(profile) {
    return profile?.suitability === 'possible_lag' || !!loadWarning(profile) || !!profile?.usage_warning;
  }
  function confirmationFor(profile) {
    if (profile?.content_warning) return uiText('샘플에서 확인하지 못한 표현이 있습니다. 이 구성을 사용할까요?');
    return lagRisk(profile) || profile?.warning_token ? uiText('자막이 늦게 표시될 수 있습니다. 계속할까요?') : '';
  }
  function requestModel(command, id) {
    if (command === 'dismiss_pending') {
      const job = state.models.job;
      if (!orphaned(job) || modelLocked() || state.models.installing || !/^[a-f0-9]{64}$/.test(job.dismiss_token)) return;
      if (pendingConsent !== job.dismiss_token) pendingConsent = job.dismiss_token;
      else if (post(command, { token: pendingConsent })) {
        pendingConsent = '';
        pendingModel = true;
      }
      renderModels();
      return;
    }
    if (['install_models', 'activate_profile'].includes(command) &&
        confirmationFor(profileById(id)) && warningId !== warningKey(id)) {
      warningId = warningKey(id);
      renderModels();
      return;
    }
    modelAction(command, id);
  }
  // A fixed, decorative waveform for each tier. No microphone data is used.
  function modelWave(tier) {
    const wave = document.createElement('span');
    wave.className = 'model-wave';
    wave.setAttribute('aria-hidden', 'true');
    const bars = 23;
    for (let i = 0; i < bars; i++) {
      const x = i / (bars - 1);
      const envelope = Math.sin(Math.PI * x) ** 1.5;
      const pulse = Math.sin(i * .43 + tier) ** 2 * .6 + Math.sin(i * 1.17) ** 2 * .4;
      const bar = document.createElement('i');
      bar.style.height = (3 + envelope * (7 + pulse * 19)) + 'px';
      bar.style.opacity = .32 + .68 * Math.sqrt(envelope);
      wave.append(bar);
    }
    return wave;
  }

  const syncWelcome = createWelcome({ $, modalOpen, reducedMotion });

  function trialReason(reason) {
    switch (reason) {
      case 'memory': return uiText('메모리를 적게 쓰는 구성으로 속도를 확인합니다.');
      case 'check_recognition': return uiPhrase('번역 모델은 그대로 두고 음성 인식 결과를 비교합니다.',
        'Compare speech recognition with the same translation model.');
      case 'check_translation': return uiPhrase('음성 인식 모델은 그대로 두고 번역 결과를 비교합니다.',
        'Compare translations with the same speech recognition model.');
      case 'recognition': return uiText('음성 인식 지연이 줄어드는지 확인합니다.');
      case 'translation': return uiText('번역 지연이 줄어드는지 확인합니다.');
      case 'upgrade': return uiText('더 큰 모델도 빠르게 실행되는지 확인합니다.');
      default: return uiText('내장 음성으로 속도를 확인합니다.');
    }
  }

  function usageWarning(profile) {
    if (profile.usage_warning === 'recognition') return uiText('최근 사용 시 음성 인식이 늦었습니다.');
    if (profile.usage_warning === 'translation') return uiText('최근 사용 시 번역이 늦었습니다.');
    return '';
  }

  const requiredMemory = profile => profile.memory_bytes && Math.round(profile.memory_bytes * 100 / 2 ** 30) / 100 + ' GiB';
  const currentLabel = () => uiPhrase('사용 중', 'Current');

  function choiceReason(profile) {
    const m = state.models;
    if (profile.content_warning && profile.content_issue === 'recognition')
      return uiPhrase('인식한 원문에서 샘플의 핵심 표현을 확인하지 못했어요.', 'The transcript missed a key detail in the sample.');
    if (profile.content_warning && profile.content_issue === 'translation')
      return uiPhrase('원문에 있던 핵심 표현을 번역에서 확인하지 못했어요.', 'The translation missed a key detail in the transcript.');
    if (profile.usage_warning && loadWarning(profile)) return usageWarning(profile);
    if (profile.slow && profile.evidence === 'sample' && !profile.usage_warning && !profile.expired && !needsRetest(profile) &&
        !profile.content_warning && Number.isFinite(profile.final_ms) && profile.final_ms >= 1000) {
      const delay = (profile.final_ms / 1000).toFixed(1);
      const timing = uiPhrase('샘플에서는 말이 끝나고 최대 {delay}초 뒤에 번역이 나왔어요.',
        'In the test, translations appeared up to {delay} seconds after speech ended.', { delay });
      return profile.asr_ratio >= 1
        ? uiPhrase('음성 인식이 밀렸어요.', 'Speech recognition fell behind.') + ' ' + timing : timing;
    }
    if (profile.id === m.memory_saver && testFirst(profile)) {
      const memory = requiredMemory(profile);
      return memory ? uiPhrase('검사하려면 여유 메모리가 약 {memory} 필요합니다.',
        'You need about {memory} of free RAM to test this setup.', { memory }) : trialReason('memory');
    }
    if (profile.manual_test && testFirst(profile))
      return uiPhrase('샘플로 번역 속도를 확인한 뒤 이 구성을 선택할 수 있어요.',
        'Test translation speed with the sample before choosing this setup.');
    if (profile.id === m.trial) return trialReason(m.trial_reason);
    if (profile.id === m.recommended) {
      const reason = text(m.reason);
      const prefix = uiText('예상 추천') + ' · ';
      if (reason) return reason.startsWith(prefix) ? reason.slice(prefix.length) : reason;
    }
    if (profile.usage_warning || profile.content_warning || needsRetest(profile) || profile.slow || profile.limited)
      return text(profile.suitability_reason);
    return text(profile.description) || text(profile.suitability_reason) || text(profile.reason);
  }

  function tierName(profile, profiles) {
    if (profile.preset !== false) return profile.name;
    const [base, variant] = text(profile.name).split(' · ');
    const name = base === 'Turbo' ? 'Whisper Turbo' : base;
    const others = profiles.filter(p => p !== profile && p.preset === false);
    if (!variant || !others.length) return name;
    const model = variant.replace(/_(K_M|0)$/, '');
    const [size, precision] = model.split(' ');
    return name + ' + ' + (precision && others.every(p => p.name.includes(size)) ? precision : model);
  }

  function compareOption(profile, index, profiles) {
    const m = state.models;
    const plan = captionModels.setupPlan(m, profile, state.phase !== 'live' && !testFirst(profile), speakerChoice);
    const option = document.createElement('button');
    option.type = 'button';
    option.className = 'model-option';
    option.dataset.id = profile.id;
    option.setAttribute('aria-current', String(profile.id === m.current));
    option.classList.toggle('recommended', profile.id === m.recommended);
    option.classList.toggle('trial', !!testFirst(profile));
    const name = document.createElement('strong');
    name.textContent = tierName(profile, profiles);
    const cost = document.createElement('span');
    cost.className = 'model-cost';
    cost.textContent = plan.installed_bytes
      ? uiPhrase('총 {size}', '{size} total', { size: size(plan.installed_bytes) }) : '—';
    const first = !m.recommended && !m.current && profile.id === m.memory_saver && testFirst(profile);
    const status = [profile.id === m.current ? currentLabel() :
      first ? uiPhrase('검사 후보', 'Test candidate') : profile.installed ? uiText('설치됨') : '',
      captionModels.accessLabel(profile)].filter(Boolean).join(' · ');
    option.classList.toggle('first-test', first);
    const recommended = profile.id === m.recommended;
    if (recommended || status) {
      const row = document.createElement('span');
      row.className = 'model-option-state';
      if (recommended) {
        const badge = document.createElement('span');
        badge.className = 'model-badge';
        badge.textContent = uiPhrase('추천', 'Best fit');
        row.append(badge);
      }
      if (status) {
        const label = document.createElement('span');
        label.className = 'model-installed-state';
        label.textContent = status;
        row.append(label);
      }
      option.append(row);
    } else option.append(modelWave(index));
    option.append(name, cost);
    const names = [profile.asr, profile.translation, plan.speaker_name];
    option.title = [...names, cost.textContent, status].filter(Boolean).join('\n');
    option.setAttribute('aria-label', [profile.name, recommended && uiText('추천'), status,
      cost.textContent, ...names].filter(Boolean).join(' · '));
    return option;
  }

  function moveOption(event, previous, next) {
    if (![previous, next, 'Home', 'End'].includes(event.key)) return;
    const buttons = [...event.currentTarget.querySelectorAll('button:enabled')];
    if (!buttons.length) return;
    event.preventDefault();
    const step = event.key === previous ? -1 : 1;
    const target = event.key === 'Home' ? buttons[0] : event.key === 'End' ? buttons.at(-1) :
      buttons[(buttons.indexOf(event.target) + step + buttons.length) % buttons.length];
    target.focus();
    return target;
  }

  function setupPicker(card) {
    const picker = card.querySelector('.model-picker');
    const heading = picker.querySelector('.model-heading');
    const options = $('model-options');
    options.addEventListener('click', event => {
      const option = event.target.closest('button');
      if (option) selectModel(option.dataset.id);
    });
    options.addEventListener('keydown', event => moveOption(event, 'ArrowLeft', 'ArrowRight')?.click());
    let lastRender, lastParts;
    return (visible, selected) => {
      const m = state.models;
      picker.hidden = !visible;
      options.hidden = !visible || !m.tiers.length;
      if (!visible) return;
      const profiles = m.tiers.map(profileById);
      const id = selected?.id;
      const key = JSON.stringify([document.documentElement.lang, state.phase, profiles, m.current, m.recommended, m.trial,
        m.memory_saver, m.speaker_profile, m.speaker_enabled, m.speaker_offer, m.speaker_default, speakerChoice, m.free_bytes]);
      if (lastRender !== key) {
        lastRender = key;
        const focus = options.contains(document.activeElement) && document.activeElement.dataset.id;
        options.replaceChildren(...profiles.map(compareOption));
        if (focus) [...options.children].find(o => o.dataset.id === focus)?.focus({ preventScroll: true });
      }
      for (const option of options.children) {
        option.setAttribute('aria-pressed', String(option.dataset.id === id));
        option.disabled = pendingModel;
      }
      picker.dataset.id = id || '';
      picker.classList.toggle('trial', !!testFirst(selected));
      const review = !selected && profiles.find(p => p.content_warning || p.usage_warning || p.slow || p.limited);
      const name = selected && tierName(selected, profiles);
      setText(heading.querySelector('strong'), name || uiText('지금은 추천을 보류합니다'));
      setText(heading.querySelector('.model-tag'), selected ? recommendationTag(selected) : '');
      const reason = selected ? choiceReason(selected) : review ? [tierName(review, profiles), choiceReason(review)].filter(Boolean).join(' · ')
        : text(m.reason) || uiText('다시 분석하거나 전체 모델에서 다른 구성을 찾아보세요.');
      const warning = selected ? modelWarning(selected) ||
        (selected.suitability === 'possible_lag' ? text(selected.suitability_reason) : '') : '';
      const repeated = warning && [warning, m.resource_warning, selected?.load_warning].includes(reason);
      setText(picker.querySelector('.model-reason'), repeated ? '' : reason);
      setText(picker.querySelector('.model-load-warning'), warning);
      showAlternative(selected, review, profiles);
      const parts = selected ? captionModels.parts(selected).filter(part => part.name) : [];
      const partKey = JSON.stringify([parts, selected?.installed]);
      if (lastParts !== partKey) {
        lastParts = partKey;
        $('preset-pair').replaceChildren(...parts.map(part => profilePart(part, !selected.installed)));
      }
    };
  }

  function setupCard(card) {
    const find = selector => card.querySelector(selector);
    const primary = find('.install-button');
    const cancel = find('.setup-cancel');
    primary.addEventListener('click', () => requestModel(primary.dataset.command, primary.dataset.id));
    cancel.addEventListener('click', () => {
      if (!orphaned(state.models.job)) return modelAction('cancel_install', state.models.job.id);
      pendingConsent = '';
      renderModels();
      primary.focus();
    });
    const download = find('.download-only');
    download.addEventListener('click', () => modelAction('download_models', download.dataset.id));
    const other = find('.model-other');
    other.addEventListener('click', () => {
      dismissedError = JSON.stringify(state.models.job);
      if (state.models.job?.id !== 'speaker') browsing = pairNote = '';
      warningId = '';
      renderModels();
      $('model-' + modelMode).focus();
    });
    return { card, primary, cancel, download, other, picker: setupPicker(card), title: find('.setup-title'), device: $('setup-device'),
      description: find('.setup-description'), space: find('.setup-space'), progress: find('.setup-progress'),
      meter: find('progress'), transfer: find('.setup-transfer'), message: find('.setup-message') };
  }
  const modelSetup = setupCard($('setup-models'));

  const activationLabel = profile => profile.id === state.models.current && profile.id !== state.models.active
    ? uiText('기본 구성으로 설정') : uiText('이 구성 사용');

  function setupAction(profile, job) {
    if (orphaned(job)) return ['dismiss_pending', pendingConsent ? uiText('기록 지우기') : uiText('기록 지우기…')];
    if (resumeBlocked(job) || awaitingVerification(job)) return ['', ''];
    if (job.action === 'remove_components' || job.action === 'clear_partials') return ['', ''];
    if (!profile) return ['analyze_device', uiText('다시 분석')];
    if (awaitingTest(job)) return ['resume_test', uiText('검사 계속')];
    if (job.stage === 'paused') return ['resume_install', uiText('이어서 받기')];
    if (job.stage === 'downloading') return ['pause_install', uiText('일시 정지')];
    if (job.action === 'benchmark' && !profile.installed) return ['download_models', uiText('다운로드만')];
    if (job.action === 'trial' ||
        (testFirst(profile) && (!job.action || ['install', 'activate'].includes(job.action) ||
          (job.action === 'verify' && !profile.installed)))) {
      if (profile.installed) return ['benchmark_models', uiText('성능 측정')];
      return state.models.stale_selection ? ['download_models', uiText('다운로드만')] :
        ['trial_models', uiText('다운로드 후 검사')];
    }
    // A failed execution needs a successful test before it can be selected.
    // A file check alone cannot restore a failed benchmark.
    if (profile.installed && needsRetest(profile) && (!job.action || ['install', 'activate', 'benchmark'].includes(job.action))) {
      return ['benchmark_models', uiText('다시 측정')];
    }
    if (job.stage !== 'error') return profile.installed
      ? ['activate_profile', activationLabel(profile)] : ['install_models', uiText('설치 후 속도 확인')];

    // Retrying a diagnostic or activation must never silently turn into a download.
    switch (job.action) {
      case 'download': return ['download_models', uiText('다운로드 다시 시도')];
      case 'cancel': return ['cancel_install', uiText('설치 취소 다시 시도')];
      case 'benchmark': return ['benchmark_models', uiText('다시 측정')];
      case 'activate': return ['activate_profile', uiText('전환 다시 시도')];
      case 'verify': return profile.installed
        ? ['verify_models', uiText('다시 확인')] : ['install_models', uiText('다시 설치')];
      case 'install':
        if (!profile.installed) return ['install_models', uiText('설치 다시 시도')];
        return job.id === 'speaker' ? ['verify_models', uiText('다시 확인')] : ['activate_profile', uiText('이 구성 사용')];
      default: return ['analyze_device', uiText('다시 분석')];
    }
  }

  function completionMessage(job) {
    if (job?.stage !== 'ready') return '';
    if (job.id === 'speaker') return ''; // The separate speaker row shows the result.
    const m = job.measurement;
    if (m?.limited === false && !m.slow && !m.needs_review && !m.content_warning) return '';
    return text(job.message);
  }

  function setupGuidance(profile, command) {
    const m = state.models;
    if (!profile) {
      const available = m.profiles.filter(compatible);
      return modelMode === 'presets' && available.length && !available.some(p => enoughSpace(p))
        ? uiText('디스크 공간이 부족합니다. 공간을 확보한 뒤 다시 분석하세요.') : '';
    }
    if (state.phase === 'live') return uiText('번역을 중지한 뒤 모델을 변경하세요.');
    if (!enoughSpace(profile, m.free_bytes, command === 'download_models')) return uiText('디스크 공간이 부족합니다. 공간을 확보한 뒤 다시 분석하세요.');
    if (command === 'download_models') return uiPhrase('이전 구성에 필요한 파일이 없습니다. 먼저 파일을 받고 성능을 검사하세요.',
      'Files for the previous setup are missing. Download the files, then run the performance test.');
    if (testFirst(profile) || command === 'install_models') {
      const { recognition, target } = desktop
        ? { recognition: 'en', target: 'ko' } : m.context || state.language || {};
      const bilingual = recognition === 'auto' || (recognition && recognition === target);
      const language = uiText(bilingual ? '한국어와 영어' : target === 'en' ? '한국어' : '영어');
      return testFirst(profile)
        ? uiPhrase('{language} 음성으로 검사한 뒤 사용할지 직접 선택하세요.', 'Test with {language} audio, then decide whether to use this setup.', { language })
        : uiPhrase('{language} 음성으로 검사해 통과하면 이 구성을 사용합니다.', 'If the {language} audio test passes, this setup becomes active.', { language });
    }
    return !m.recommended && !m.trial && profile.id === m.current && m.reason !== profile.suitability_reason ? text(m.reason) : '';
  }

  function showAlternative(selected, review, profiles) {
    const button = $('try-alternative');
    const m = state.models;
    const p = profileById(m.alternative || m.trial) || review;
    const limited = selected && (selected.content_warning || selected.limited || lagRisk(selected));
    const custom = modelMode === 'custom';
    const anchor = custom ? $('custom-reason') : document.querySelector('.model-picker .model-load-warning');
    if (button.previousElementSibling !== anchor) anchor.after(button);
    button.hidden = !p || p === selected || state.phase === 'live' ||
      (custom && !limited) || (selected && !limited && m.tiers.includes(p.id)) || (p !== review && !!loadWarning(p));
    button.dataset.id = button.hidden ? '' : p.id;
    if (button.hidden) return;
    button.disabled = pendingModel || m.scanning;
    const name = tierName(p, profiles);
    setText(button, p === review ? uiPhrase('검사한 구성 보기', 'Review tested setup')
      : p.id === m.alternative && p.suitability === 'measured_good'
      ? uiPhrase('검사를 통과한 {name} 보기', 'View tested setup · {name}', { name })
      : uiPhrase('{name} 비교하기', 'Compare {name}', { name }));
  }

  let speakerChoice = null;
  $('include-speaker').addEventListener('change', e => {
    speakerChoice = e.target.checked;
    renderModels();
  });

  function cpuFeatureAdvice(flags) {
    if (!flags || typeof flags !== 'object' || Array.isArray(flags)) return '';
    const labels = { avx: 'AVX', avx2: 'AVX2', f16c: 'F16C', fma: 'FMA', bmi2: 'BMI2', sse42: 'SSE4.2' };
    const features = Object.keys(labels).filter(key => flags[key] === false).map(key => labels[key]).join(', ');
    return features ? uiPhrase('이 환경에서는 {features} 명령어를 쓸 수 없어요. 일부 엔진에 필요할 수 있으니 내장 음성으로 검사하세요.',
      'Some engines may need CPU instructions unavailable here ({features}). Run the built-in test to check this setup.', { features }) : '';
  }

  function renderSetup(ui) {
    const m = state.models, job = m.job || {};
    const busy = jobBusy();
    const orphan = orphaned(job);
    if (!orphan || pendingConsent !== job.dismiss_token || active()) pendingConsent = '';
    const removalError = job.action === 'remove_components';
    const failed = job.stage === 'error' && !removalError && !speakerSettingError(job) && dismissedError !== JSON.stringify(job);
    // A completed download or test can change the comparison list. Keep its result in view.
    if (modelMode === 'presets' && job.stage === 'ready' && ['install', 'activate', 'trial', 'benchmark', 'download'].includes(job.action) &&
        browsing === job.id && profileById(browsing)?.installed && !m.tiers.includes(browsing)) {
      searchModels.value = '';
      modelMode = 'custom';
    }
    const choosing = !busy && !failed && !!m.profiles.length;
    const custom = renderCustom(choosing);
    if (choosing && modelMode === 'custom') showAlternative(custom, null, m.tiers.map(profileById));
    const profile = busy || failed ? profileById(job.id) :
      modelMode === 'custom' ? custom : profileById(selectionId(m));
    const name = job.action === 'remove_components' ? uiText('모델 삭제') : job.action === 'move' ? uiText('모델 저장 위치') :
      profile?.name || (job.id === 'speaker' ? uiText('화자 구분') : uiText('음성 인식과 번역'));
    const current = choosing && profile && profile.id === m.current && profile.id === m.active;
    const library = choosing && modelMode === 'installed';
    const blocked = choosing && (testBlocked(profile) || downloadClosed(profile));
    ui.card.hidden = library || !!catalogRole || (blocked && modelMode === 'custom');
    $('model-library').hidden = !library;
    $('model-details').hidden = !choosing || library || !profile || !!catalogRole;
    ui.picker(choosing && modelMode === 'presets', profile);
    ui.card.classList.toggle('choosing', choosing);
    const live = state.phase === 'live';
    const deferred = deferTest(profile);
    const [command, label] = setupAction(profile, failed || busy ? job : {});
    const downloadOnly = command === 'download_models';
    ui.download.hidden = !choosing || !!catalogRole || !profile || profile.installed || current || blocked ||
      (!live && (downloadOnly || (!deferred && modelMode !== 'custom')));
    ui.download.dataset.id = profile?.id || '';
    const stageFits = profile && enoughSpace(profile, m.free_bytes, true);
    ui.download.disabled = ui.download.hidden || modelLocked('download_models', profile?.id) ||
      !profile?.available || !stageFits || profile.suitability === 'unsupported';
    ui.other.hidden = !failed || !m.profiles?.length;
    const waitingForTest = awaitingTest(job);
    const transfer = ['downloading', 'paused'].includes(job.stage);
    const total = finiteMs(job.total);
    const received = finiteMs(job.received);
    // Download-only jobs stage files even when translation is idle. A completed
    // stage waits for automatic verification after translation stops.
    const stage = downloadOnly || (choosing ? live : job.action === 'download');
    const spaceKnown = job.stage !== 'downloading' && !job.auto_pause && !job.staged;
    const checking = !m.device && !m.reason && !m.profiles?.length && !failed;
    const device = text(m.device_overview) || text(m.device).split(' · ').slice(0, 2).join(' · ');
    const free = spaceKnown && Number.isFinite(m.free_bytes) &&
      uiPhrase('디스크 여유 {size}', '{size} disk free', { size: size(m.free_bytes) });
    setText(ui.device, [device, free].filter(Boolean).join('\u2002 '));
    $('device-details').hidden = !device && !free;
    setText($('device-info'), text(m.device) || uiPhrase('컴퓨터 성능 정보를 확인할 수 없습니다.', 'Performance data unavailable.'));
    const advice = $('cpu-feature-advice');
    setText(advice, cpuFeatureAdvice(m.x64));
    advice.hidden = !advice.textContent;
    setText(ui.title, orphan ? (pendingConsent ? uiText('다운로드 기록을 지울까요?') : uiText('중단된 다운로드')) :
      choosing ? '' : checking ? uiText('성능 확인 중') :
      busy || failed ? name + ' · ' + (stageLabel(job) || uiText('준비 중')) : uiText('음성 인식과 번역 준비'));
    setText(ui.description, choosing || busy || failed ? '' : text(m.reason));
    const offer = choosing && !library && !catalogRole && !live && command === 'install_models';
    const plan = captionModels.setupPlan(m, profile, offer, speakerChoice);
    renderSpeakerModel(plan);
    setText(ui.download.querySelector('small'), !ui.download.hidden && plan?.include
      ? uiPhrase('화자 구분 제외 · {size}', 'No speaker labels · {size}', { size: size(profile.download_bytes) }) : '');
    // A separate staging reserve only matters when it limits the second action.
    const showStageCost = !ui.download.hidden && (!stageFits || !Number.isFinite(m.free_bytes));
    renderSpace(ui.space, spaceKnown && (choosing || !profile?.installed) ? plan : null, stage, showStageCost);
    ui.progress.hidden = waitingForTest || !transfer || (job.stage === 'paused' && !total && !received);
    if (!ui.progress.hidden) {
      ui.meter.max = total || 1;
      if (total) ui.meter.value = received;
      else ui.meter.removeAttribute('value');
      const info = total || received ? [size(received) + (total ? ' / ' + size(total) : '')] : [];
      if (job.stage === 'downloading' && job.speed > 0) info.push(size(job.speed) + '/s');
      if (job.stage === 'downloading' && job.eta > 0) info.push(uiText('약 ') + formatTime(job.eta * 1000) + uiText(' 남음'));
      setText(ui.transfer, info.join('  ·  '));
    }
    ui.card.classList.toggle('has-error', failed);
    const message = resumeBlocked(job) ? uiText('이 모델은 현재 이어받을 수 없습니다. 다운로드를 취소하고 다른 모델을 선택하세요.') :
      job.stage === 'downloading' && total && job.action !== 'download' ? '' :
      text(job.message) || text(m.message);
    const warning = (choosing || failed) && !!warningId && !!profile && warningKey(profile.id) === warningId;
    const note = completionMessage(job);
    const completion = note && (job.id === profile?.id || (!browsing && !readyForTest(job))) &&
      [profileById(job.id)?.name, note].filter(Boolean).join(' · ');
    const guidance = m.selection_unreadable ? message : !choosing || blocked ? '' : deferred && !downloadOnly && !live && enoughSpace(profile)
      ? (loadWarning(profile) ? '' : uiPhrase('다시 분석한 뒤 검사하세요.', 'Check again before testing.'))
      : setupGuidance(profile, command);
    const explainLoad = waitingForTest || (deferred && (failed || job.stage === 'paused'));
    setText(ui.message, warning ? confirmationFor(profile) :
      choosing ? (completion || guidance) : [message, explainLoad && loadWarning(profile)].filter(Boolean).join(' '));
    ui.message.classList.toggle('warning', warning);
    ui.cancel.hidden = orphan ? !pendingConsent : !transfer && !(failed && ['install', 'download', 'trial'].includes(job.action) && !profile?.installed);
    ui.cancel.disabled = ui.cancel.hidden || modelLocked('cancel_install', job.id);
    setText(ui.cancel, orphan ? uiText('취소') : job.action === 'download' ? uiText('다운로드 취소') : uiText('설치 취소'));
    ui.primary.hidden = orphan ? !/^[a-f0-9]{64}$/.test(job.dismiss_token) :
      !profile || library || !!catalogRole || !command || checking || (current && !needsRetest(profile)) ||
      blocked || (choosing && live) ||
      (busy && !transfer) || command === 'analyze_device';
    ui.primary.dataset.command = command;
    ui.primary.dataset.id = (busy || failed) && job.id ? job.id : profile?.id || '';
    ui.primary.disabled = ui.primary.hidden || modelLocked(command, ui.primary.dataset.id) || (orphan && m.installing) ||
      (choosing && (!profile.available || profile.suitability === 'unsupported')) ||
      (['install_models', 'trial_models', 'download_models', 'resume_install'].includes(command) &&
        (!profile?.available || !enoughSpace(profile, m.free_bytes, stage)));
    setText(ui.primary, warning ? (profile.installed ? uiText('계속 사용하기') : uiText('계속 설치하기')) : label);
    return profile;
  }

  const { recognizer, translator, accessLabel } = captionModels;
  let catalogRole = '', preferredTranslation = '', catalogKey = '';
  const catalogPanel = $('model-catalog');

  function pickerButton(role, choices, profile) {
    const button = $('model-' + role);
    const asr = role === 'asr';
    const component = profile && captionModels.parts(profile)[asr ? 0 : 1];
    button.value = component ? (asr ? component.id : profile.id) : '';
    button.disabled = pendingModel || !component;
    button.setAttribute('aria-expanded', String(role === catalogRole));
    const current = profileById(state.models.current);
    button.title = component && current && component.id === (asr ? recognizer(current) : translator(current))
      ? currentLabel() : '';
    setText(button.querySelector('small'), String(choices.length));
    setText(button.querySelector('strong'), component?.name || '—');
    setText(button.querySelector('.component-size'), component?.bytes ? size(component.bytes) : '');
  }

  const comparePart = part => captionModels.comparison(part, state.models.component_info?.[part.id], desktop);
  function comparisonMetrics(asr) {
    const columns = asr ? [
      [desktop ? uiPhrase('단어 오류율', 'Word error rate') : uiPhrase('영어 단어', 'English'),
        uiPhrase('영어 단어 오류율', 'English word error rate')],
      [uiPhrase('한국어 글자', 'Korean'), uiPhrase('한국어 글자 오류율', 'Korean character error rate')]
    ] : [
      [uiPhrase('한국어로', 'To Korean'), uiPhrase('한국어 출력', 'Korean output')],
      [uiPhrase('영어로', 'To English'), uiPhrase('영어 출력', 'English output')]
    ];
    return desktop ? columns.slice(0, 1) : columns;
  }

  function catalogRows(choices, previewPair) {
    const asr = catalogRole === 'asr';
    const control = $('model-' + catalogRole);
    const current = profileById(state.models.current);
    const items = choices.map(p => {
      const part = captionModels.parts(p)[asr ? 0 : 1];
      const id = asr ? part.id : p.id;
      const active = current && part.id === (asr ? recognizer(current) : translator(current));
      const unavailable = !p.available || p.suitability === 'unsupported';
      const blocked = unavailable ? uiText('사용 불가') : needsRetest(p) ? uiText('확인 필요') : '';
      const status = active ? currentLabel() : blocked || (part.installed ? uiText('설치됨') : '');
      // A saved test can still allow activation while a new test is on hold.
      const deferred = !unavailable && !p.test_blocked && (p.test_deferred || deferTest(p));
      const test = unavailable ? '' : p.test_blocked ? uiPhrase('검사 불가', 'Cannot test') :
        deferred ? uiPhrase('검사 보류', 'Test on hold') : '';
      const companion = asr ? p.translation : p.asr;
      const changed = asr && translator(p) !== translator(previewPair);
      return { ...comparePart(part), id, active: !!active, status, blocked, test, deferred, companion, changed,
        access: asr ? accessLabel(p) : '',
        memory: requiredMemory(p), warning: test && loadWarning(p) };
    });
    const key = JSON.stringify([document.documentElement.lang, catalogRole, control.value, items]);
    if (catalogKey === key) return;
    catalogKey = key;
    const focus = catalogPanel.contains(document.activeElement) && document.activeElement.value;
    const metrics = comparisonMetrics(asr);
    const sample = captionModels.sharedSample(items);
    const metric = document.createElement('div');
    metric.className = 'catalog-metric';
    const title = document.createElement('strong');
    title.textContent = sample ? [uiText('고정 샘플 비교'), sample.environment].filter(Boolean).join(' · ')
      : uiText('비교 자료 없음');
    metric.append(title);
    if (sample) {
      metric.append(asr ? uiPhrase('오류율은 낮을수록 좋습니다.', desktop ? 'Lower is better.' :
        'English word error rate and Korean character error rate. Lower is better.') :
        uiPhrase('핵심 표현 검사 · 통과 / 전체', 'Key phrase checks · Passed / total'));
    }
    function cells(row, values) {
      for (const value of values) {
        const cell = document.createElement('span');
        cell.textContent = value;
        row.append(cell);
      }
    }
    const head = document.createElement('div');
    head.className = 'catalog-head';
    const heading = asr ? uiPhrase('음성 인식 모델', 'Speech model') : uiPhrase('번역 모델', 'Translation model');
    cells(head, [heading, uiPhrase('용량', 'Size'), ...metrics.map(([name]) => name)]);
    const showMemory = items.some(item => item.memory);
    const memoryLabel = uiPhrase('구성 검사에 필요한 여유 메모리', 'Free RAM needed to test this pair');
    function addMemory(row, label) {
      const line = componentText('memory', label);
      line.title = memoryLabel;
      row.children[1].append(line);
    }
    if (showMemory) addMemory(head, uiPhrase('필요 메모리', 'RAM needed'));
    metrics.forEach(([, label], i) => {
      head.children[i + 2].title = label;
      head.children[i + 2].setAttribute('aria-label', label);
    });
    const rows = [metric];
    // Share only identical temporary holds. Permanent limits and one-off
    // warnings stay on their own rows, and every row keeps the full reason.
    const holds = new Map();
    for (const item of items) {
      if (!item.deferred) continue;
      if (!holds.has(item.warning)) holds.set(item.warning, []);
      holds.get(item.warning).push(item);
    }
    const shared = [...holds.values()].filter(group => group.length > 1);
    shared.forEach((group, index) => {
      const marker = group.length === items.length ? '' : shared.length === 1 ? '*' : String(index + 1);
      for (const item of group) item.holdMarker = marker;
      const note = document.createElement('div');
      note.className = 'catalog-hold';
      const { test, warning } = group[0];
      note.textContent = [marker, test].filter(Boolean).join(' ') + (warning ? ' · ' + warning : '');
      rows.push(note);
    });
    rows.push(head);
    const groups = new Map();
    for (const item of items) {
      if (!groups.has(item.family)) groups.set(item.family, []);
      groups.get(item.family).push(item);
    }
    for (const [family, group] of groups) {
      if (family) {
        const title = document.createElement('h4');
        title.textContent = family;
        rows.push(title);
      }
      for (const item of group.sort((a, b) => a.bytes - b.bytes)) {
        const row = document.createElement('button');
        row.type = 'button';
        row.className = 'catalog-item';
        row.value = item.id;
        const preview = item.id === control.value;
        row.setAttribute('aria-pressed', String(preview));
        if (item.active) row.setAttribute('aria-current', 'true');
        const bytes = !item.bytes ? '—' : item.bytes < 1e9 ? Math.round(item.bytes / 1e6) + ' MB' : size(item.bytes);
        cells(row, [item.name, bytes]);
        const badges = item.access && document.createElement('span');
        if (badges) {
          badges.className = 'component-badges';
          badges.append(componentText('access', item.access));
          row.firstChild.append(' ', badges);
        }
        if (item.holdMarker !== undefined) {
          row.title = [item.test, item.warning].filter(Boolean).join(' · ');
          if (item.holdMarker) (badges || row.firstChild).append(componentText('hold', item.holdMarker));
        }
        if (item.status) {
          const state = document.createElement('small');
          if (!item.active && item.blocked) state.className = 'warning';
          state.textContent = item.status;
          row.firstChild.append(' ', state);
        }
        if (item.test && item.holdMarker === undefined) {
          const test = componentText('test', item.test);
          if (item.warning) test.title = item.warning;
          row.firstChild.append(test);
        }
        if (item.changed) row.firstChild.append(componentText('companion', '+ ' + item.companion));
        if (showMemory) addMemory(row, item.memory || '—');
        const scores = metrics.map(([, label], i) => {
          const value = sample && item.values?.[i];
          const description = label + ' ' + (value?.description || uiText('비교 자료 없음'));
          const cell = document.createElement('span');
          cell.textContent = value?.text || '—';
          cell.title = description;
          row.append(cell);
          return description;
        });
        row.setAttribute('aria-label', [family, item.name, item.access, item.status, preview && uiPhrase('미리 보기', 'Preview'),
          bytes, item.companion, item.memory && memoryLabel + ' ' + item.memory, item.test, item.warning, ...scores]
          .filter(Boolean).join(' · '));
        rows.push(row);
      }
    }
    if (sample) {
      const note = document.createElement('p');
      note.textContent = asr ? speechCheckHelp(sample.values) : phraseCheckHelp();
      if (items.some(item => !item.values)) note.textContent += uiPhrase(' ‘—’는 검증된 결과가 없다는 뜻입니다.', ' A dash means no verified result is available.');
      rows.push(note);
    }
    catalogPanel.replaceChildren(...rows);
    if (focus) [...catalogPanel.querySelectorAll('button')].find(row => row.value === focus)?.focus({ preventScroll: true });
  }

  function toggleCatalog(role) {
    const close = catalogRole === role;
    catalogRole = close ? '' : role;
    renderModels();
    if (close) $('model-' + role).focus({ preventScroll: true });
    else catalogPanel.querySelector('[aria-pressed=true]')?.focus();
  }
  for (const role of ['asr', 'mt']) {
    $('model-' + role).addEventListener('click', () => toggleCatalog(role));
  }
  catalogPanel.addEventListener('click', event => {
    const row = event.target.closest('button');
    if (!row || !catalogRole || pendingModel || jobBusy()) return;
    const control = $('model-' + catalogRole);
    const asr = catalogRole === 'asr';
    catalogRole = '';
    if (asr) {
      // Accepting the highlighted search result pins its exact preview when the filter clears.
      const { profile, reason } = row.value === control.value
        ? { profile: profileById($('model-mt').value), reason: pairNote }
        : captionModels.recognitionPair(state.models, row.value, preferredTranslation, customProfiles());
      if (profile && translator(profile) !== preferredTranslation) preferredTranslation = '';
      selectModel(profile?.id, reason);
    } else {
      preferredTranslation = translator(profileById(row.value));
      selectModel(row.value);
    }
    control.focus({ preventScroll: true });
  });
  catalogPanel.addEventListener('keydown', event => moveOption(event, 'ArrowUp', 'ArrowDown'));
  dom.models.addEventListener('cancel', event => {
    if (!cleanup.hidden) {
      event.preventDefault();
      leaveCleanup();
      return;
    }
    if (!catalogRole) return;
    event.preventDefault();
    toggleCatalog(catalogRole);
  });

  const modelModes = ['presets', 'custom', 'installed'];
  $('model-details').addEventListener('toggle', event => {
    if (event.currentTarget.open && !event.currentTarget.hidden) $('model-summary').scrollIntoView({ block: 'start' });
  });
  $('model-modes').addEventListener('keydown', event => moveOption(event, 'ArrowLeft', 'ArrowRight')?.click());
  const searchModels = $('model-search'), installedFilter = $('model-installed-filter');
  function resetModelFilters() {
    catalogRole = preferredTranslation = '';
    searchModels.value = '';
    installedFilter.setAttribute('aria-pressed', 'false');
  }
  const selectable = p => compatible(p) && !testBlocked(p);
  function customProfiles() {
    const installed = installedFilter.getAttribute('aria-pressed') === 'true';
    return captionModels.searchProfiles(state.models, searchModels.value)
      .filter(p => !installed || p.installed)
      .sort((a, b) => Number(selectable(b)) - Number(selectable(a)));
  }

  function renderCustom(choosing) {
    const models = state.models;
    $('model-modes').hidden = !choosing;
    $('model-customize').hidden = modelMode !== 'custom' || !choosing;
    for (const mode of modelModes) {
      $('model-' + mode).setAttribute('aria-pressed', String(mode === modelMode));
    }
    if ($('model-customize').hidden) {
      catalogRole = '';
      catalogPanel.hidden = true;
      return;
    }
    searchModels.disabled = installedFilter.disabled = pendingModel;
    const matches = customProfiles();
    const partner = key => captionModels.recognitionPair(models, key, preferredTranslation, matches).profile;
    const initial = selectionOrder(models)
      .map(id => matches.find(p => p.id === id)).find(p => p && (p.id === browsing || selectable(p)));
    // The hardware pick can suggest a recognizer, but a search should keep a compatible translator.
    const profile = initial && (initial.id === browsing || !searchModels.value.trim())
      ? initial : matches.length ? partner(recognizer(initial || matches[0])) : undefined;
    // The checked recognizer keeps the exact preview, including its translator.
    const recognizers = [...new Set(matches.map(recognizer))].map(key =>
      key === recognizer(profile) ? profile : partner(key));
    const pairs = profile ? matches.filter(p => recognizer(p) === recognizer(profile)) : [];
    if (!profile) catalogRole = '';
    pickerButton('asr', recognizers, profile);
    pickerButton('mt', pairs, profile);
    catalogPanel.hidden = !catalogRole;
    if (catalogRole) catalogRows(catalogRole === 'asr' ? recognizers : pairs, profile);
    $('custom-name').closest('.custom-result').hidden = !profile || !!catalogRole;
    const current = profileById(models.current);
    const changed = profile && current && recognizer(profile) !== recognizer(current) && translator(profile) !== translator(current);
    const pairing = changed ? captionModels.translationChange(profile) : pairNote;
    setText($('model-pair'), profile ? (catalogRole ? '' : pairing) : uiText('일치하는 구성이 없습니다. 검색어나 설치 필터를 변경하세요.'));
    if (!profile) return;
    setText($('custom-name'), [profile.name, profileUsage(profile) || (profile.installed && uiText('설치됨'))].filter(Boolean).join(' · '));
    setText($('custom-access'), accessLabel(profile));
    const unavailable = !profile.available || profile.suitability === 'unsupported';
    const fit = unavailable ? 'unsupported' : lagRisk(profile) ? 'possible_lag' : profile.suitability;
    $('custom-fit').parentElement.dataset.fit = fit || 'unknown';
    $('custom-reason').classList.toggle('warning', unavailable || lagRisk(profile) || needsRetest(profile));
    if (downloadClosed(profile)) {
      setText($('custom-fit'), uiPhrase('다운로드 불가', 'Download unavailable'));
      setText($('custom-stats'), '');
      setText($('custom-reason'), uiPhrase('다운로드 승인 기간이 아닙니다. 다른 음성 인식 모델을 선택하세요.',
        'This model is outside its approved download period. Choose another speech model.'));
      return profile;
    }
    setText($('custom-fit'), recommendationTag(profile) || (fitLabels[fit] || fitLabels.unknown)[0]);
    const memory = requiredMemory(profile);
    const time = measuredTime(profile);
    const stats = [
      memory && (testFirst(profile) ? uiPhrase('검사에 필요한 여유 메모리 {memory}', 'Test requires {memory} of free RAM', { memory })
        : uiPhrase('권장 여유 메모리 {memory}', '{memory} of free RAM recommended', { memory })),
      time ? uiPhrase('이 컴퓨터에서 번역 지연 {time}', 'Translation delay on this computer {time}', { time })
        : !profile.test_blocked && uiText('이 컴퓨터에서 미측정')
    ];
    setText($('custom-stats'), stats.filter(Boolean).join(' · '));
    const reason = unavailable || (needsRetest(profile) && !loadWarning(profile))
      ? text(profile.suitability_reason) || text(profile.reason) || uiText('지금은 설치할 수 없습니다.')
      : modelWarning(profile) || (profile.content_warning ? choiceReason(profile)
        : goodFit(profile) || profile.suitability === 'unknown' ? '' : text(profile.suitability_reason));
    setText($('custom-reason'), reason);
    return profile;
  }
  function setModelMode(mode) {
    if (jobBusy() || pendingModel) return;
    if (mode === 'presets' && (modelMode !== 'installed' || !state.models.tiers.includes(browsing))) browsing = '';
    modelMode = mode;
    catalogRole = '';
    if (mode !== 'custom') resetModelFilters();
    warningId = pairNote = removalNotice = '';
    $('model-details').open = false;
    dom.models.scrollTop = 0;
    renderModels();
  }
  $('try-alternative').addEventListener('click', event => {
    const id = event.currentTarget.dataset.id;
    if (!id || !profileById(id) || jobBusy() || pendingModel) return;
    if (modelMode === 'presets' && state.models.tiers.includes(id)) {
      selectModel(id);
      $('model-options').querySelector('[aria-pressed=true]')?.focus({ preventScroll: true });
    } else {
      resetModelFilters();
      browsing = id;
      setModelMode('custom');
      $('model-asr').focus({ preventScroll: true });
    }
  });
  $('reveal-models').addEventListener('click', () => post('reveal_models'));
  $('choose-model-folder').addEventListener('click', () => post('choose_model_folder'));
  $('restore-model-folder').addEventListener('click', () => post('restore_model_folder'));
  for (const mode of modelModes) {
    $('model-' + mode).addEventListener('click', () => setModelMode(mode));
  }
  $('browse-models').addEventListener('click', () => {
    setModelMode('presets');
    $('model-presets').focus();
  });
  $('choose-installed').addEventListener('click', () => {
    const id = $('choose-installed').dataset.id;
    if (!id || modelLocked() || jobBusy()) return;
    expandedProfile = id;
    if (!$('other-setups').hidden) $('other-setups').open = true;
    renderModelLibrary(false);
    focusInstalled(id, 'activate_profile');
    document.activeElement.scrollIntoView({ block: 'nearest' });
  });
  function filterModels() {
    warningId = pairNote = '';
    renderModels();
  }
  searchModels.addEventListener('input', filterModels);
  installedFilter.addEventListener('click', () => {
    installedFilter.setAttribute('aria-pressed', String(installedFilter.getAttribute('aria-pressed') !== 'true'));
    filterModels();
  });
  const cleanup = $('model-cleanup');
  const reviewRemoval = $('review-removal');
  const removalDialog = $('remove-dialog');
  const cleanupKeys = () => [...cleanup.querySelectorAll('input:checked')].map(input => input.value).sort();
  const changedInventory = () => uiText('설치 상태가 바뀌었습니다. 삭제할 모델을 다시 확인하세요.');
  let consent = null, requestedRemoval = null;

  function cleanupGroup(title, items) {
    const group = document.createElement('fieldset');
    const heading = document.createElement('legend');
    setText(heading, title);
    group.append(heading);
    for (const item of items) {
      const label = document.createElement('label');
      const check = document.createElement('input');
      check.type = 'checkbox';
      check.value = item.id;
      check.disabled = !!item.reason;
      const body = document.createElement('span');
      const shared = item.presets > 1 && uiPhrase('{n}개 구성에서 사용', 'Used by {n} presets', { n: item.presets });
      const usage = item.base && !item.selected && uiText('기본 구성');
      const role = item.role === 'mt' ? uiText('번역') : item.label;
      body.append(componentText('name', item.name),
        componentText('note', [role, usage, shared].filter(Boolean).join(' · ')));
      if (item.reason) body.append(componentText('reason', item.reason));
      label.append(check, body, componentText('size', size(item.bytes)));
      group.append(label);
    }
    return group;
  }

  function updateCleanup() {
    const keys = cleanupKeys();
    const plan = captionModels.removalPlan(state.models, keys);
    reviewRemoval.disabled = !plan;
    setText($('cleanup-count'), keys.length
      ? uiCount(keys.length, '{n}개 선택', 'selected', 'selected') : uiText('선택한 모델 없음'));
    setText($('cleanup-space'), plan
      ? uiPhrase('{size} 확보 예상', 'Estimated savings · {size}', { size: size(plan.bytes) }) : '');
    const impact = $('cleanup-impact');
    impact.classList.toggle('warning', !!plan?.warning);
    const unavailable = plan?.affected.length && !plan.warning
      ? uiCount(plan.affected.length, '{n}개 구성 사용 불가', 'preset will be unavailable', 'presets will be unavailable') : '';
    setText(impact, [plan?.info, unavailable].filter(Boolean).join(' '));
  }

  function cleanupSignature() {
    const m = state.models;
    return JSON.stringify([document.documentElement.lang, m.component_removal?.revision, m.active, m.current, m.speaker_enabled]);
  }

  function toggleCleanup(on) {
    cleanup.hidden = $('cancel-cleanup').hidden = !on;
    dom.models.querySelector('.models-section').hidden = $('close-models').hidden = on;
    dom.models.scrollTop = 0;
    if (!on) $('cleanup-items').replaceChildren();
  }

  function leaveCleanup(notice = '') {
    toggleCleanup(false);
    removalNotice = notice;
    renderModels();
    const button = $('manage-storage');
    (button.hidden || button.disabled ? $('models-heading') : button).focus({ preventScroll: true });
  }

  $('manage-storage').addEventListener('click', () => {
    if ($('model-library').hidden || modelLocked() || jobBusy()) return;
    const items = captionModels.cleanupItems(state.models);
    if (!items.length) return leaveCleanup(changedInventory());
    const current = items.filter(item => item.selected);
    const other = items.filter(item => !item.selected);
    const list = $('cleanup-items');
    list.replaceChildren();
    if (other.length) list.append(cleanupGroup(uiText(current.length ? '추가 모델' : '설치된 모델'), other));
    if (current.length) list.append(cleanupGroup(uiText('현재 구성') + ' · ' + profileById(state.models.current).name, current));
    cleanup.dataset.signature = cleanupSignature();
    toggleCleanup(true);
    setText($('models-heading'), uiText('삭제할 모델 선택'));
    updateCleanup();
    $('models-heading').focus({ preventScroll: true });
  });
  $('cancel-cleanup').addEventListener('click', () => leaveCleanup());
  cleanup.addEventListener('change', () => {
    if (cleanup.hidden || modelLocked() || jobBusy()) return;
    const keys = cleanupKeys();
    updateCleanup();
    if (keys.length) post('preview_model_removal', { keys });
  });

  function confirmRemoval(plan) {
    if (!plan || removalDialog.open || modelLocked() || jobBusy()) return;
    consent = plan;
    setText($('remove-title'), plan.title);
    $('remove-components').replaceChildren(...plan.components.map(part => {
      const row = document.createElement('div');
      row.className = 'remove-component';
      row.append(componentText('name', part.name));
      if (plan.command !== 'clear_partials') row.append(componentText('size', size(part.bytes)));
      return row;
    }));
    setText($('confirm-remove'), plan.confirm);
    $('remove-impact').classList.toggle('warning', !!plan.warning);
    setText($('remove-impact'), plan.info);
    const affected = $('remove-affected');
    affected.hidden = !plan.affected?.length;
    affected.open = !affected.hidden && plan.affected.length <= 3;
    if (!affected.hidden) {
      setText(affected.firstElementChild, uiCount(plan.affected.length, '삭제 후 사용할 수 없는 구성 {n}개',
        'preset will be unavailable', 'presets will be unavailable'));
      affected.lastElementChild.replaceChildren(...plan.affected.map(name => {
        const li = document.createElement('li');
        setText(li, name);
        return li;
      }));
    }
    setText($('remove-space'), uiPhrase('예상 확보 공간 {size}', 'Estimated space freed · {size}', { size: size(plan.bytes) }));
    removalDialog.returnValue = '';
    removalDialog.showModal();
    removalDialog.scrollTop = 0;
  }

  reviewRemoval.addEventListener('click', () => {
    if (!cleanup.hidden) confirmRemoval(captionModels.removalPlan(state.models, cleanupKeys()));
  });
  $('clear-partials').addEventListener('click', () => {
    if (!$('model-library').hidden && cleanup.hidden) confirmRemoval(captionModels.partialPlan(state.models));
  });
  removalDialog.addEventListener('close', () => {
    if (removalDialog.open || !consent) return;
    const plan = consent;
    consent = null;
    const partial = plan.command === 'clear_partials';
    if (!dom.models.open || modelLocked() || jobBusy()) return;
    if (removalDialog.returnValue !== 'remove') {
      (partial ? $('clear-partials') : reviewRemoval).focus({ preventScroll: true });
      return;
    }
    const current = partial ? captionModels.partialPlan(state.models) : captionModels.removalPlan(state.models, cleanupKeys());
    if (JSON.stringify(current) !== JSON.stringify(plan)) return leaveCleanup(changedInventory());
    if (!partial) {
      requestedRemoval = plan;
      toggleCleanup(false);
      expandedProfile = '';
    }
    modelAction(plan.command, '', plan);
  });

  function profileUsage(p) {
    const m = state.models;
    if (p.id === m.current) return currentLabel();
    if (p.id === m.active) return m.current ? uiText('기본 구성') : uiText('실행 확인 필요');
    return '';
  }
  function recommendationTag(p) {
    if (testBlocked(p)) return uiPhrase('검사 불가', 'Cannot test');
    if (testFirst(p)) return uiPhrase('검사 후 선택', 'Test before use');
    if (p.id !== state.models.recommended) return '';
    if (p.evidence === 'usage') return uiPhrase('실제 사용 기록 기반 추천', 'Based on recent use');
    if (p.evidence === 'sample' || p.suitability === 'measured_good') return uiPhrase('샘플 검사 기반 추천', 'Based on a sample test');
    return uiPhrase('사양 기반 추천', 'Based on your specs');
  }
  function profileStatus(p) {
    const m = state.models;
    const usage = profileUsage(p);
    if (usage) return usage;
    if (p.id === m.previous || p.previous) return uiText('이전 구성');
    return p.id === m.recommended ? uiText('추천') : '';
  }
  const delayHelp = () => uiText('샘플 음성이 끝난 뒤 번역이 표시되기까지 걸린 시간입니다. 화자 구분 없이 입력 하나로 두 문장을 검사해 더 긴 지연을 표시합니다.');
  function measuredTime(profile, key = 'final_ms') {
    const ms = captionModels.measurement(profile, key);
    return ms === null ? '' : ms + ' ms';
  }
  function measuredSpeed(profile) {
    const ratio = captionModels.measurement(profile, 'asr_ratio');
    return ratio > 0 ? (1 / ratio).toFixed(2) + uiText('배') : '';
  }

  function profilePart(part, installing = false) {
    const line = document.createElement('div');
    line.className = 'profile-part';
    line.dataset.role = part.role;
    line.append(componentText('role', part.label), componentText('name', part.name));
    if (installing && part.installed) line.append(componentText('state', uiText('설치됨')));
    else if (part.bytes) line.append(componentText('size', size(part.bytes)));
    return line;
  }

  function speechCheckHelp(values) {
    if (desktop) return uiPhrase('인식 언어를 영어로 고정하고 음성 {en}개를 비교했습니다.',
      'We tested {en} English clips with recognition set to English.', { en: values[0].total });
    return uiPhrase('언어 자동 감지로 영어 음성 {en}개는 단어, 한국어 음성 {ko}개는 글자 단위로 비교했습니다.',
      'With automatic language detection, we compared words in {en} English clips and characters in {ko} Korean clips.',
      { en: values[0].total, ko: values[1].total });
  }

  function phraseCheckHelp() {
    return [
      uiPhrase('미리 정한 필수 표현과 금지 표현을 확인합니다.', 'We check a fixed set of required and forbidden phrases.'),
      !desktop && uiPhrase('영어 예문 하나는 원문 그대로여야 합니다.', 'One English sample must stay unchanged.'),
      uiPhrase('번역의 전반적인 정확도나 자연스러움은 평가하지 않습니다.',
        'These checks don’t measure overall translation accuracy or fluency.')
    ].filter(Boolean).join(' ');
  }

  function modelFacts(pairs) {
    const facts = document.createElement('dl');
    for (const [label, value, full] of pairs) {
      if (!text(value)) continue;
      const term = document.createElement('dt');
      term.textContent = label;
      const description = document.createElement('dd');
      description.textContent = value;
      if (full && full !== value) {
        description.title = full;
        description.setAttribute('aria-label', full);
      }
      facts.append(term, description);
    }
    return facts;
  }

  function componentDetails(part) {
    const info = state.models.component_info?.[part.id] || {};
    const entry = document.createElement('article');
    entry.className = 'component-details';
    entry.dataset.role = part.role;
    const heading = document.createElement('h4');
    heading.append(componentText('role', part.label), componentText('name', part.name));
    const status = part.installed ? uiText('설치됨') : uiPhrase('미설치', 'Not installed');
    heading.append(componentText('size', [status, part.bytes && size(part.bytes)].filter(Boolean).join(' · ')));
    entry.append(heading);
    const codes = Array.isArray(info.languages) ? info.languages.filter(text) : [];
    const languages = desktop && codes.includes('en') && codes.includes('ko')
      ? uiText(part.role === 'asr' ? '영어' : '영어 → 한국어')
      : codes.map(code => code === 'en' ? uiText('영어') : code === 'ko' ? uiText('한국어') : code).join(' · ');
    const revision = text(info.revision);
    const facts = modelFacts([
      [uiText('제공사'), info.publisher], [uiText('실행 엔진'), info.runtime],
      [uiText('정밀도'), info.precision],
      [uiText('지원 언어'), languages],
      [uiPhrase('라이선스', 'License'), info.license], [uiText('버전'), revision.slice(0, 12), revision]
    ]);
    if (facts.childElementCount) entry.append(facts);
    return entry;
  }

  function profileDetails(profile, view) {
    const library = view !== 'setup';
    const row = document.createElement('section');
    row.className = 'profile-option';
    const add = (tag, label) => {
      const element = document.createElement(tag);
      setText(element, label);
      row.append(element);
      return element;
    };
    if (!library) {
      add('strong', profile.name);
      if (accessLabel(profile)) add('span', accessLabel(profile)).className = 'component-access';
      const tag = profileStatus(profile) || (profile.installed && uiText('설치됨'));
      if (tag) add('span', tag).className = 'model-state ready';
    }
    // Only collapsed alternatives need model names added on expansion.
    if (view === 'alternative') {
      for (const part of captionModels.parts(profile)) {
        if (part.name) row.append(profilePart(part));
      }
    }
    const first = measuredTime(profile, 'first_ms');
    const final = measuredTime(profile);
    const speed = measuredSpeed(profile);
    if (!library) {
      if (profile.detail) add('p', profile.detail);
      row.append(...captionModels.parts(profile).map(componentDetails));
      const speaker = state.models.speaker_profile;
      if (speaker?.model_name) row.append(componentDetails(captionModels.parts(speaker)[0]));
      const local = add('div', '');
      local.className = 'local-performance';
      const metrics = modelFacts([[uiText('첫 번역'), first], [uiText('인식 속도'), speed], [uiText('번역 지연'), final]]);
      const heading = document.createElement('h4');
      heading.textContent = metrics.childElementCount ? uiText('이 컴퓨터에서 측정한 성능') : uiText('이 컴퓨터에서 미측정');
      local.append(heading);
      if (metrics.childElementCount) local.append(metrics);
      for (const value of [final && delayHelp(), !downloadClosed(profile) && profile.suitability_reason]) {
        if (!value) continue;
        const line = document.createElement('p');
        line.textContent = value;
        local.append(line);
      }
      return row;
    }
    if (view === 'alternative') {
      add('p', [space(captionModels.setupPlan(state.models, profile)), first && uiText('첫 번역 ') + first].filter(Boolean).join(' · '));
    }
    if (!profile.installed) return row;
    const caution = modelWarning(profile) ||
      ((profile.content_warning || profile.suitability === 'possible_lag' || !compatible(profile)) && profile.suitability_reason);
    if (caution) add('p', caution).className = 'model-load-warning';
    const confirmation = confirmationFor(profile);
    if (confirmation) {
      const warning = add('p', confirmation);
      warning.className = 'setup-message warning';
      warning.setAttribute('role', 'status');
    }
    const controls = add('div', '');
    controls.className = 'profile-actions';
    const action = (type, label) => {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'text-button';
      button.dataset.command = type;
      button.setAttribute('aria-label', profile.name + ' ' + label);
      setText(button, label);
      button.addEventListener('click', () => {
        requestModel(type, profile.id);
      });
      controls.append(button);
    };
    if (captionModels.canActivate(state.models, profile) &&
        (profile.id !== state.models.active || profile.id !== state.models.current)) {
      action('activate_profile', activationLabel(profile));
    }
    action('benchmark_models', uiText('성능 측정'));
    action('verify_models', uiText('설치 확인'));
    return row;
  }

  function componentText(field, value) {
    const span = document.createElement('span');
    span.className = 'component-' + field;
    setText(span, value);
    return span;
  }

  function installedComponent(part) {
    const line = profilePart(part);
    line.className = 'installed-component';
    line.dataset.model = part.id;
    return line;
  }

  function installedRow(profile, primary) {
    const row = document.createElement('div');
    row.className = 'installed-row';
    row.setAttribute('role', 'group');
    row.setAttribute('aria-label', profile.name + uiText(' 자막 구성'));
    const choose = document.createElement(primary ? 'h4' : 'button');
    choose.className = 'installed-grid';
    choose.dataset.id = profile.id;
    choose.innerHTML = '<span><strong></strong><span class="model-state ready"></span></span>';
    setText(choose.querySelector('strong'), profile.name);
    if (accessLabel(profile)) choose.firstChild.append(componentText('access', accessLabel(profile)));
    const tag = profileStatus(profile);
    const badge = choose.querySelector('.model-state');
    badge.hidden = !tag;
    setText(badge, tag);
    if (profile.id === state.models.current) choose.setAttribute('aria-current', 'true');
    const speed = measuredSpeed(profile);
    const final = measuredTime(profile);
    const metrics = [speed && uiText('인식 속도 ') + speed, final && uiText('번역 지연 ') + final].filter(Boolean);
    row.append(choose);
    if (primary) {
      const plan = captionModels.setupPlan(state.models, profile);
      if (plan.installed_bytes) choose.append(componentText('size', space(plan)));
      row.append(...captionModels.parts(profile).map(installedComponent));
      const first = measuredTime(profile, 'first_ms');
      if (first) metrics.unshift(uiText('첫 번역 ') + first);
      if (!metrics.length) metrics.push(uiText('성능 미측정'));
      const performance = document.createElement('div');
      performance.className = 'profile-performance';
      for (const label of metrics) {
        const metric = document.createElement('span');
        setText(metric, label);
        if (final && label === metrics.at(-1)) metric.title = delayHelp();
        performance.append(metric);
      }
      row.append(performance, profileDetails(profile, 'primary'));
    } else {
      choose.type = 'button';
      if (!metrics.length) metrics.push(uiText('성능 미측정'));
      choose.setAttribute('aria-label', [profile.name, tag, accessLabel(profile), ...metrics, uiText('구성 정보 및 작업')].filter(Boolean).join(', '));
      choose.addEventListener('click', () => {
        expandedProfile = expandedProfile === profile.id ? '' : profile.id;
        warningId = '';
        renderModelLibrary(modelLocked() || jobBusy());
        if (expandedProfile) row.scrollIntoView({ block: 'nearest' });
      });
      const delay = componentText('latency', final || uiText('미측정'));
      if (final) delay.title = delayHelp();
      choose.append(componentText('speed', speed || '—'), delay);
    }
    return row;
  }

  function renderSpeakerModel(plan) {
    const m = state.models, speaker = m.speaker_profile;
    const locked = modelLocked() || jobBusy();
    const row = dom.speakerModel;
    const installed = !!speaker?.installed;
    const library = !$('model-library').hidden;
    const choosing = !$('model-modes').hidden;
    const inLibrary = library && installed;
    const custom = modelMode === 'custom';
    if (!inLibrary) {
      const parent = $(custom ? 'model-customize' : 'preset-models');
      if (row.parentElement !== parent) parent.insertBefore(row, custom ? $('model-catalog') : null);
    }
    row.hidden = !speaker || !choosing || !!catalogRole || (library ? !installed : !plan);
    const offer = !row.hidden && plan?.include !== undefined;
    const input = $('include-speaker');
    $('speaker-offer').hidden = !offer;
    input.disabled = !offer || locked || plan.tight;
    input.checked = offer && plan.include;
    const install = $('install-speaker');
    const retry = !!speaker?.needs_retry;
    install.hidden = row.hidden || offer || (installed && !retry);
    setText(install, retry ? uiText('다시 확인') : uiText('추가 설치'));
    install.setAttribute('aria-label', retry ? uiPhrase('화자 구분 다시 확인', 'Verify speaker labels again') : uiText('화자 구분 모델 추가 설치'));
    install.disabled = install.hidden || locked || !speaker.available || !enoughSpace(speaker);
    const status = $('speaker-installed');
    const off = m.speaker_enabled === false;
    status.hidden = row.hidden || !installed || retry || (!library && !off && (custom || plan?.installed));
    if (row.hidden) return;
    setText($('speaker-info'), text(speaker.model_name));
    setText(status, off ? uiText('사용 안 함') : library ? uiText('공용') : uiText('설치됨'));
    status.title = library && !off ? uiPhrase('모든 구성에서 같은 화자 구분 모델을 사용합니다.',
      'All presets share this speaker model.') : '';
    $('speaker-size').hidden = !library && !status.hidden;
    setText($('speaker-size'), size(speaker.installed_bytes));
    const reason = installed ? ''
      : !speaker.available ? text(speaker.reason) || uiText('지금은 설치할 수 없습니다.')
      : offer && plan.tight ? uiText('공간 부족')
      : !offer && !enoughSpace(speaker) ? uiText('공간 부족 · 필요한 여유 공간 ') + size(speaker.required_bytes)
      : speaker.partial_bytes ? uiText('남은 다운로드 ') + size(speaker.download_bytes) : '';
    const failure = retry ? uiText('화자 구분 실행을 확인할 수 없습니다.') : text(state.models.job?.speaker_error);
    setText(dom.speakerNotice, [failure || state.speaker_notice, reason].filter(Boolean).join(' '));
  }

  function installedHeading(id) {
    return $('installed-models').querySelector('.installed-grid[data-id="' + id + '"]');
  }

  function focusInstalled(id, command) {
    if (!dom.models.open || $('model-library').hidden || $('remove-dialog').open) return;
    const toggle = installedHeading(id);
    const action = command && toggle?.parentElement.querySelector('[data-command="' + command + '"]');
    const target = [action, toggle?.matches('button') ? toggle : toggle?.parentElement.querySelector('.profile-actions button:enabled'),
      $('other-setups').firstElementChild, $('model-installed')]
      .find(control => control?.offsetHeight && !control.disabled);
    target?.focus({ preventScroll: true });
  }

  function renderModelLibrary(locked) {
    if ($('model-library').hidden) return;
    const models = state.models;
    const { installed, components, primary, extra, others } = captionModels.library(models);
    const library = $('installed-models');
    $('reveal-models').hidden = !models.model_folder_available;
    const speaker = models.speaker_profile;
    const speakerInstalled = speaker?.installed ?? !!models.speaker;
    // The native inventory deduplicates recognition and translation files only.
    const bytes = (models.unique_bytes || 0) + (speakerInstalled ? speaker?.installed_bytes || 0 : 0);
    const count = components.length + Number(speakerInstalled);
    const total = $('installed-total');
    setText(total.firstElementChild, uiCount(count, '설치된 모델 {n}개', 'model installed', 'models installed'));
    setText(total.lastElementChild, bytes ? ' · ' + size(bytes) : '');
    const usable = models.active ? [] : installed.filter(p => captionModels.canActivate(models, p));
    const next = usable.find(p => p.id === models.recommended) || usable[0];
    $('choose-installed').hidden = !next;
    $('choose-installed').disabled = locked;
    $('choose-installed').dataset.id = next?.id || '';
    $('browse-models').hidden = !!models.active || !!next;
    setText($('installed-note'), next ? uiText('다음 번역에 사용할 구성을 선택하세요.') :
      !installed.length && count ? uiText('음성 인식과 번역 모델을 모두 설치해야 자막을 만들 수 있습니다.') : '');
    const manage = $('manage-storage');
    manage.hidden = !count;
    manage.disabled = locked || !models.component_removal?.components?.length;
    const downloads = $('clear-partials');
    downloads.hidden = jobBusy() || !captionModels.partialPlan(models);
    downloads.disabled = locked || downloads.hidden;
    if (!downloads.hidden) setText(downloads, uiText('미완료 다운로드 삭제') + ' · ' + size(models.partials.bytes));
    $('performance-history').hidden = models.usage_history !== true;
    $('clear-performance').disabled = locked || !models.usage_history;
    const storage = $('storage-management');
    storage.hidden = downloads.hidden && !models.usage_history;
    if (storage.hidden) storage.open = false;
    const other = $('other-setups');
    const focus = document.activeElement;
    const focusedProfile = focus?.closest('.installed-row')?.querySelector('.installed-grid')?.dataset.id;
    const key = JSON.stringify([document.documentElement.lang, state.language?.target, installed, extra, models.active,
      models.current, models.previous, models.recommended, models.trial, models.available_memory, models.resource_warning,
      speakerInstalled, speaker?.needs_retry, models.speaker_enabled]);
    if (library.dataset.key !== key) {
      library.dataset.key = key;
      $('primary-profile').replaceChildren(...(primary ? [installedRow(primary, true)] : []));
      $('additional-models').hidden = !extra.length && (primary || !speakerInstalled);
      setText($('additional-title'), uiText('추가 모델'));
      $('additional-title').hidden = !primary;
      $('installed-components').replaceChildren(...extra.map(installedComponent));
      other.hidden = !others.length;
      if (!primary || other.hidden) other.open = !other.hidden;
      setText(other.firstElementChild, primary
        ? uiCount(others.length, '다른 구성 {n}개', 'other preset', 'other presets')
        : uiCount(others.length, '설치된 구성 {n}개', 'installed preset', 'installed presets'));
      const heading = $('installed-heading');
      heading.lastElementChild.title = delayHelp();
      setText(heading.lastElementChild, others.some(p => measuredTime(p)) ? uiText('번역 지연 ↑') : uiText('번역 지연'));
      $('installed-profiles').replaceChildren(...others.map(p => installedRow(p, false)));
    }
    if (speaker?.installed) {
      const group = $('primary-profile').firstElementChild || $('additional-models');
      if (dom.speakerModel.parentElement !== group)
        group.insertBefore(dom.speakerModel, group.querySelector('.profile-performance, .profile-option'));
    }
    for (const row of library.querySelectorAll('.installed-row')) {
      const choose = row.querySelector('.installed-grid');
      const id = choose.dataset.id;
      const pinned = primary?.id === id;
      const expanded = pinned || expandedProfile === id;
      if (!pinned) choose.setAttribute('aria-expanded', String(expanded));
      const details = row.querySelector('.profile-option');
      if (!expanded) {
        details?.remove();
        continue;
      }
      const profile = profileById(id);
      if (!details) row.append(profileDetails(profile, 'alternative'));
      const warning = row.querySelector('.warning');
      if (warning) warning.hidden = warningId !== warningKey(id);
      for (const button of row.querySelectorAll('.profile-actions button')) {
        const activate = button.dataset.command === 'activate_profile';
        button.disabled = locked || modelLocked(button.dataset.command, id) ||
          (activate && (!profile.available || profile.suitability === 'unsupported'));
        if (activate) {
          const label = warningId === warningKey(id) ? uiText('계속 사용하기') : activationLabel(profile);
          setText(button, label);
          button.setAttribute('aria-label', profile.name + ' ' + label);
        }
      }
    }
    if (focusedProfile && !focus.isConnected) focusInstalled(focusedProfile, focus.dataset.command);
    const job = models.job;
    const error = job?.action === 'remove_components' && job.stage === 'error';
    const message = $('installed-message');
    if (requestedRemoval && !pendingModel && job?.action === 'remove_components' && (error || job.stage === 'done')) {
      const { keys, bytes } = requestedRemoval;
      requestedRemoval = null;
      const remaining = models.component_removal?.components;
      const removed = !error && JSON.stringify(job.removed) === JSON.stringify(keys) &&
        Array.isArray(remaining) && remaining.every(item => item?.key && !keys.includes(item.key));
      removalNotice = removed ? uiCount(keys.length, '모델 {n}개 삭제', 'model removed', 'models removed') +
        uiPhrase(' · {size} 확보', ' · {size} freed', { size: size(bytes) }) : changedInventory();
      dom.models.scrollTop = 0;
      const target = next ? $('choose-installed') : !models.active ? $('browse-models') : manage;
      (target.hidden || target.disabled ? $('models-heading') : target).focus({ preventScroll: true });
    }
    message.classList.toggle('error', error);
    message.classList.toggle('success', !error && !!removalNotice && removalNotice !== changedInventory());
    setText(message, active() ? uiText('번역을 중지한 뒤 모델을 관리할 수 있습니다.') :
      error ? text(job.message) : removalNotice || completionMessage(job));
  }

  function renderProfiles(profile) {
    if ($('model-details').hidden) return;
    const m = state.models;
    const key = JSON.stringify([document.documentElement.lang, state.language?.target, profile, modelMode, m.recommended,
      m.active, m.current, m.previous, m.hy, m.qwen, m.component_info, m.speaker_profile]);
    const list = $('profile-list');
    if (key !== comparisonKey) {
      comparisonKey = key;
      list.replaceChildren(profileDetails(profile, 'setup'));
    }
  }

  function modelStatus() {
    const m = state.models, job = m.job || {};
    const percent = job.total > 0 ? Math.min(100, Math.floor(100 * finiteMs(job.received) / job.total)) : 0;
    if (switching && switching.command !== 'install_models') {
      const label = switchingLabel();
      return { kind: 'busy', percent, label, title: label, switching: true };
    }
    if (m.scanning) return { kind: 'busy', percent, label: uiText('확인 중'), title: uiPhrase('컴퓨터 사양과 모델 확인 중', 'Checking computer specs and models') };
    if (job.stage === 'downloading' && job.total > 0)
      return { kind: 'progress', percent, label: percent + '%', title: uiText('모델 다운로드 ') + percent + '%' };
    if (awaitingTest(job)) return { kind: 'paused', percent: 0, label: uiText('검사 계속'), title: stageLabel(job) };
    if (orphaned(job) || resumeBlocked(job)) return { kind: 'error', percent, label: uiText('확인 필요'), title: uiText('중단된 다운로드') };
    if (awaitingVerification(job)) return { kind: 'paused', percent: 100, label: stageLabel(job), title: stageLabel(job) };
    if (job.stage === 'paused') return { kind: 'paused', percent, label: uiText('이어받기'), title: uiText('다운로드 일시 정지') };
    if (jobBusy()) return { kind: 'busy', percent, label: job.stage === 'downloading' ? uiText('받는 중') : uiText('확인 중'), title: stageLabel(job) || uiText('모델 준비 중') };
    if (job.stage === 'error' && !dismissedError && job.action === 'activate')
      return { kind: 'error', percent, label: uiText('모델 변경 실패'), title: job.message || uiText('모델 변경 실패') };
    if (job.stage === 'error' && !dismissedError && !speakerSettingError(job)) return { kind: 'error', percent, label: uiText('확인 필요'), title: uiText('모델 작업 실패') };
    if (m.retest_required) return { kind: 'select', percent, label: uiText('확인 필요'), title: uiText('샘플 번역 확인 필요') };
    if (m.unsupported || (modelsMissing() && !m.active && m.profiles?.some(p => p.installed)))
      return { kind: 'select', percent, label: uiText('모델 선택'), title: uiText('설치한 모델 선택') };
    if (modelsMissing()) return { kind: 'missing', percent, label: uiText('모델 설치'), title: uiText('번역 모델 설치 필요') };
    const current = profileById(m.current);
    const label = [accessLabel(current), current?.name].filter(Boolean).join(' · ') || uiText('모델');
    return { kind: 'ready', percent, label, title: label };
  }

  function renderModels(opening = false) {
    const m = state.models;
    if (m.job?.stage !== 'error' || pendingModel) dismissedError = null;
    const locked = modelLocked();
    const labels = $('speaker-labels');
    $('speaker-setting').hidden = !m.speaker_profile?.installed;
    labels.checked = m.speaker_enabled ?? !!m.speaker_profile?.installed;
    labels.disabled = locked || jobBusy() || !m.speaker_profile?.installed || !!m.speaker_profile.needs_retry;
    setText($('speaker-setting-note'), speakerSettingError(m.job) ? text(m.job.message) :
      m.speaker_profile?.needs_retry ? uiPhrase('모델 관리에서 화자 구분을 다시 확인하세요.', 'Verify speaker labels in Manage models.') : '');
    const status = modelStatus();
    const button = dom.modelsButton;
    button.style.setProperty('--progress', status.percent + '%');
    translationPicker.render(status);
    button.disabled = !!state.chrome || !!status.switching || !!speechLocked();
    button.setAttribute('aria-busy', String(!!status.switching));
    if (status.switching && switching.dialog && dom.models.open && switching.button) {
      for (const control of dom.models.querySelectorAll('.models-section :is(button,input,select):enabled')) {
        control.dataset.switchLock = '';
        control.disabled = true;
      }
      const label = switchingLabel();
      setText(switching.button, label);
      switching.button.setAttribute('aria-busy', 'true');
      switching.button.setAttribute('aria-label', label);
      return;
    }
    for (const control of dom.models.querySelectorAll('[data-switch-lock]')) {
      delete control.dataset.switchLock;
      control.disabled = false;
      if (control.hasAttribute('aria-busy')) {
        control.removeAttribute('aria-busy');
        control.removeAttribute('aria-label');
      }
    }
    const managing = locked || jobBusy();
    const moving = m.job?.action === 'move' || m.job?.stage === 'moving';
    $('choose-model-folder').disabled = $('restore-model-folder').disabled = managing;
    $('restore-model-folder').hidden = !m.custom_folder;
    const moveFailed = moving && m.job.stage === 'error';
    setText($('model-folder'), [m.custom_folder ? text(m.model_folder) : uiText('기본 위치'),
      moveFailed ? uiPhrase('저장 위치는 그대로입니다. 복사한 모델은 다시 시도할 때 재사용합니다.',
        'The location hasn’t changed. CueThread will reuse any models already copied when you try again.') :
        uiText('모델을 복사하고 샘플 번역을 검사합니다. 원본은 유지합니다.')].filter(Boolean).join(' · '));
    setText($('folder-status'), moving ? text(m.job.message) :
      active() ? uiText('번역을 중지한 뒤 변경하세요.') : jobBusy() ? uiText('모델 작업이 끝난 뒤 변경하세요.') : '');
    $('folder-status').classList.toggle('error', moveFailed);
    if (!dom.models.open && !opening) return;
    if (!cleanup.hidden) {
      if (!managing && cleanup.dataset.signature === cleanupSignature()) {
        updateCleanup();
        return;
      }
      if (removalDialog.open) removalDialog.close('cancel');
      toggleCleanup(false);
      removalNotice = changedInventory();
    }
    setText($('models-heading'), modelsMissing() && !jobBusy() && modelMode !== 'installed'
      ? uiText('모델 선택') : uiText('모델 설치 및 관리'));
    const profile = renderSetup(modelSetup);
    renderModelLibrary(managing);
    renderProfiles(profile);
    setText($('analyze-device'), m.scanning ? uiPhrase('사양 확인 중', 'Checking specs') : uiText('다시 분석'));
    // Paused jobs have no worker. A scan refreshes free space and retains the pending action.
    const canRescan = !m.installing && m.job?.stage === 'paused';
    $('analyze-device').disabled = modelLocked('analyze_device') || (jobBusy() && !canRescan) ||
      (!m.device && !m.reason && !m.profiles?.length && !m.job?.message);
  }
  // Both hosts report absolute 16-bit PCM peaks, roughly every 80 ms.
  // Keep a short, independent history per input. The host skips silent frames.
  const meters = new Map();
  for (const [source, button] of [['system', dom.systemInput], ['microphone', dom.microphoneInput]]) {
    const wave = document.createElement('span');
    wave.className = 'input-meter';
    wave.setAttribute('aria-hidden', 'true');
    const bars = Array.from({ length: 7 }, () => wave.appendChild(document.createElement('i')));
    button.querySelector('.input-readout').append(wave);
    meters.set(source, { wave, bars, levels: bars.map(() => 0), timer: null, listening: false });
  }
  function clearMeter(meter, fade = false) {
    meter.wave.classList.toggle('settling', fade);
    if (!meter.timer) return;
    clearTimeout(meter.timer);
    meter.timer = null;
    meter.wave.classList.remove('moving');
    meter.levels.fill(0);
    for (const bar of meter.bars) bar.style.removeProperty('height');
  }
  function resetMicMeter() {
    // A quick release and re-press can precede the next host snapshot.
    const meter = meters.get('microphone');
    meter.listening = false;
    clearMeter(meter);
  }
  function updateMeter(source, peak) {
    const meter = meters.get(source);
    const floor = 32;
    if (!meter?.listening || !Number.isFinite(peak) || peak <= floor) return;
    const amplitude = Math.min(1, (peak - floor) / (32768 - floor));
    meter.levels.shift();
    meter.levels.push(Math.sqrt(amplitude));
    meter.bars.forEach((bar, i) => { bar.style.height = (2 + 10 * meter.levels[i]) + 'px'; });
    meter.wave.classList.remove('settling');
    meter.wave.classList.add('moving');
    clearTimeout(meter.timer);
    meter.timer = setTimeout(() => clearMeter(meter, true), 180);
  }
  function renderInputs() {
    const showLidNotice = micCovered && state.inputs.microphone.enabled && dom.notice.hidden &&
      currentView() === 'translation' && ['idle', 'starting', 'live'].includes(state.phase);
    const lidNotice = $('mic-lid-notice');
    if (lidNotice.hidden === showLidNotice) {
      lidNotice.hidden = !showLidNotice;
      // Keep the newest caption visible even without another transcript update.
      if (followLatest && state.phase === 'live') {
        stopBottom();
        dom.scroll.scrollTop = dom.scroll.scrollHeight;
        writtenScrollTop = dom.scroll.scrollTop;
      }
    }
    for (const [source, button, label, shortcut] of [['system', dom.systemInput, dom.systemState, '1'], ['microphone', dom.microphoneInput, dom.microphoneState, '2']]) {
      const input = state.inputs[source];
      const meter = meters.get(source);
      const hold = source === 'microphone' && state.ptt?.mode === 'hold';
      const changedMode = source === 'microphone' && (button.dataset.mode === 'hold') !== hold;
      const receiving = state.phase === 'live' && input.enabled && input.state === 'active'
        && (source !== 'microphone' || !showLidNotice) && (!hold || state.ptt.held);
      meter.listening = receiving && input.signal !== 'stalled';
      if (!meter.listening || changedMode) clearMeter(meter);
      button.disabled = state.phase === 'finishing' || !!speechLocked() ||
        !!state.chrome && (source === 'system' || state.chrome === 'mirror' || !active());
      if (state.chrome && source === 'system') {
        setText(button.querySelector('.input-name'), 'Chrome');
        button.setAttribute('aria-label', 'Chrome');
      }
      button.setAttribute('aria-pressed', String(input.enabled));
      const recovered = source === 'microphone' && state.action === 'microphone_permissions' &&
        micAccess === 'authorized' && input.state === 'error';
      // An old input snapshot can arrive with an idle or just-finished session.
      // Only an open input can advertise speech or display its level track.
      button.dataset.state = recovered ? 'off' : input.state === 'active' && !receiving ? 'ready' : input.state;
      button.dataset.signal = receiving && input.signal ? input.signal : 'unknown';
      setText(label, signalLabels[button.dataset.signal] || inputStateLabels[button.dataset.state]);
      if (source === 'microphone' && showLidNotice) setText(label, uiText('덮개 닫힘'));
      button.title = inputLabels[source] + ' · ' + label.textContent + ' (' + shortcuts.commandText(shortcut) + ')';
    }
    shortcuts.render();
  }
  const player = $('audio-player'), seek = $('seek-audio'), audioSource = $('audio-source');
  const followButton = $('follow-audio'), playButton = $('play-audio');
  const inputMask = { system: 1, microphone: 2 };
  const sourceName = () => ['', uiText('시스템 소리'), uiText('마이크'), uiText('시스템 소리 · 마이크')];
  let localPosition = null, seeking = false, followedId = '', singleId = '';
  function readAudio(audio) {
    return {
      supported: audio?.supported === true, recordingDefault: audio?.recording_default === true, enabled: audio?.enabled === true,
      mask: audio?.mask & 3, bytes: finiteMs(audio?.bytes), included: audio?.included === true,
      recovery: audio?.recovery === true, error: uiText(text(audio?.error)),
      duration_ms: finiteMs(audio?.duration_ms), playing: audio?.playing === true,
      position_ms: finiteMs(audio?.position_ms)
    };
  }
  function hasRecording(audio) {
    return audio.supported && audio.duration_ms > 0 && audio.bytes > 0 && audio.mask !== 0;
  }
  function renderAudio(view) {
    const { audio, busy, selected, can_save: draft } = state.library;
    const recording = active();
    $('recording-heading').hidden = $('recording-setting').hidden = !audio.supported;
    $('recording-default').checked = audio.recordingDefault;
    setText($('recording-help'), recording || draft
      ? uiText('다음 번역부터 적용됩니다. 시작할 때 켜 둔 소리만 녹음합니다.')
      : uiText('번역을 시작할 때 켜 둔 소리만 녹음합니다.'));
    const capture = view === 'translation' && audio.supported && (!recording || audio.enabled || audio.mask);
    $('audio-capture').hidden = !capture;
    if (capture) {
      dom.toolbar.hidden = false;
      $('audio-option').hidden = recording;
      $('enable-audio').checked = audio.enabled;
      $('enable-audio').disabled = busy || noInputs() && !audio.enabled;
      $('audio-progress').hidden = $('stop-audio').hidden = !recording || !audio.enabled;
      $('stop-audio').disabled = busy || state.phase === 'finishing';
      const enabled = (state.inputs.system.enabled ? 1 : 0) | (state.inputs.microphone.enabled ? 2 : 0);
      const source = sourceName()[recording ? audio.mask & enabled : enabled];
      setText($('audio-detail'), recording ? audio.enabled ? source || uiText('입력 대기') : uiText('녹음 중지됨')
        : audio.enabled && source ? source + uiText(' · 참여자 동의를 확인하세요') : uiText('음성을 저장하지 않습니다'));
    }
    $('recover-audio').hidden = view !== 'library' || !audio.recovery || draft;
    $('restore-audio').disabled = $('discard-audio').disabled = busy;
    $('trash-audio').hidden = !selected?.audio_bytes || !selected.caption_count || !audio.supported;
    $('trash-audio').disabled = busy;
    const hasText = Boolean(state.captions.length || state.history.older_count || state.history.newer_count);
    $('audio-review').hidden = dom.review.hidden || !audio.bytes;
    $('include-audio').checked = audio.included;
    $('include-audio').disabled = busy || savingDraft || !hasText;
    setText($('audio-summary'), audio.included ? [sourceName()[audio.mask], formatTime(audio.duration_ms), size(audio.bytes)].filter(Boolean).join(' · ')
      : uiText('저장하면 녹음은 삭제되고 자막만 남습니다.'));
    player.hidden = !hasRecording(audio) || !['archive', 'review'].includes(view);
    if (player.hidden) return;
    // A draft needs to be saved or discarded before another recording can be opened.
    if (view === 'review') dom.toolbar.hidden = true;
    stopBottom();
    followLatest = false;
    dom.jump.hidden = true;
    if (!hasText) {
      setText($('empty-title'), uiText('녹음만 저장된 기록입니다'));
      setText($('empty-instruction'), uiText('재생 버튼을 눌러 녹음을 들으세요.'));
      $('suggest-model').hidden = true;
    }
    $('audio-mode').hidden = followButton.hidden = !hasText;
    if (!hasText) $('audio-mode').value = 'all';
    for (const option of audioSource.options) option.disabled = (Number(option.value) & audio.mask) !== Number(option.value);
    if (audioSource.selectedOptions[0]?.disabled || !audioSource.value) audioSource.value = String(audio.mask);
    audioSource.hidden = audioSource.disabled = audio.mask !== 3;
    playButton.dataset.playing = String(audio.playing);
    playButton.setAttribute('aria-label', audio.playing ? uiText('일시 정지') : uiText('재생'));
    seek.max = audio.duration_ms;
    setText($('audio-duration'), formatTime(audio.duration_ms));
    if (!seeking) {
      if (audio.playing) localPosition = null;
      seek.value = localPosition ?? audio.position_ms;
      displayPosition();
    }
  }
  function displayPosition() {
    const time = formatTime(seek.valueAsNumber);
    seek.style.setProperty('--played', (100 * seek.valueAsNumber / Number(seek.max)) + '%');
    setText($('audio-position'), time);
    seek.setAttribute('aria-valuetext', time);
  }
  function setCaptionPlayback(node, available) {
    // Both lines are selectable and clickable, but they share one keyboard action.
    const target = available ? (node.translation.hidden ? node.english : node.translation) : null;
    if (target === node.listenTarget) return;
    const focused = document.activeElement;
    const moveFocus = focused === node.listenTarget || (!target && focused === node.jump);
    if (node.listenTarget) {
      node.listenTarget.removeAttribute('role');
      node.listenTarget.removeAttribute('tabindex');
      node.listenTarget.removeAttribute('aria-description');
    }
    node.listenTarget = target;
    node.article.classList.toggle('playable', available);
    if (!target) {
      node.jump.replaceWith(node.time);
      node.jump = null;
      node.article.classList.remove('playing');
      if (moveFocus) dom.scroll.focus({ preventScroll: true });
      return;
    }
    target.setAttribute('role', 'button');
    target.tabIndex = 0;
    target.setAttribute('aria-description', uiText('이 자막만 듣기'));
    if (moveFocus) target.focus({ preventScroll: true });
    if (node.jump) return;
    const jump = document.createElement('button');
    jump.type = 'button';
    jump.className = 'caption-seek';
    jump.title = uiText('여기부터 이어 듣기');
    jump.setAttribute('aria-label', node.time.textContent + uiText('부터 이어 듣기'));
    jump.addEventListener('click', () => playAudio(node.caption.at_ms));
    jump.append(node.time);
    node.meta.append(jump);
    node.jump = jump;
  }
  // Let selection gestures finish before playing a sentence on a single click.
  let pendingListen, pointerPlayback = false;
  dom.list.addEventListener('mousedown', () => {
    clearTimeout(pendingListen);
    pointerPlayback = true;
  });
  function listenToCaption(event) {
    if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const key = event.type === 'keydown';
    if (key && (event.isComposing || !['Enter', ' '].includes(event.key))) return;
    const line = event.target.closest('.caption-text, .original-text');
    const article = line?.closest('.caption.playable');
    if (!article || !window.getSelection()?.isCollapsed) return;
    const node = nodes.get(article.dataset.captionId);
    if (key) {
      if (event.target !== node.listenTarget) return;
      event.preventDefault();
      if (event.repeat) return;
    }
    clearTimeout(pendingListen);
    if (event.detail > 1) return;
    const listen = () => {
      if (node.listenTarget && article.isConnected && window.getSelection()?.isCollapsed) {
        playAudio(node.caption.at_ms, node.caption.id);
      }
    };
    if (key || event.detail === 0) listen();
    else pendingListen = setTimeout(listen, 300);
  }
  dom.list.addEventListener('click', listenToCaption);
  dom.list.addEventListener('keydown', listenToCaption);
  function highlightAudio() {
    if (player.hidden) return;
    const { playing, duration_ms, mask } = state.library.audio;
    const position = seek.valueAsNumber;
    let current;
    for (const [i, caption] of state.captions.entries()) {
      const node = nodes.get(caption.id);
      const available = !!(inputMask[caption.source] & mask) && caption.at_ms < duration_ms;
      setCaptionPlayback(node, available);
      const end = caption.end_ms || state.captions[i + 1]?.at_ms || duration_ms;
      const highlighted = available && playing && position >= caption.at_ms && position < end &&
        (singleId ? caption.id === singleId : !!(inputMask[caption.source] & Number(audioSource.value)));
      node.article.classList.toggle('playing', highlighted);
      if (highlighted) current = node.article;
    }
    if (!current || followButton.getAttribute('aria-pressed') !== 'true' || current.dataset.captionId === followedId) return;
    followedId = current.dataset.captionId;
    const rect = current.getBoundingClientRect(), viewport = dom.scroll.getBoundingClientRect();
    if (rect.top < viewport.top || rect.bottom > viewport.bottom) {
      const offset = rect.top - viewport.top - Math.max(0, (viewport.height - rect.height) / 3);
      // Keep a keyboard user's reading position visible when playback moves on.
      const focus = document.activeElement;
      if (!pointerPlayback && dom.list.contains(focus) && !current.contains(focus)) {
        const box = focus.getBoundingClientRect();
        if (box.top - offset < viewport.top || box.bottom - offset > viewport.bottom) {
          followAudio(false);
          return;
        }
      }
      dom.scroll.scrollTop += offset;
      writtenScrollTop = dom.scroll.scrollTop;
    }
  }
  function followAudio(enabled) {
    if (player.hidden || followButton.hidden || followButton.getAttribute('aria-pressed') === String(enabled)) return;
    followedId = '';
    followButton.setAttribute('aria-pressed', String(enabled));
    post('follow_audio', { enabled });
    if (enabled) highlightAudio();
  }
  function playAudio(position, captionId = '') {
    clearTimeout(pendingListen);
    if (player.hidden || state.library.busy) return;
    const caption = nodes.get(captionId)?.caption;
    singleId = captionId;
    localPosition = null;
    followedId = '';
    post('play_audio', {
      position_ms: position >= Number(seek.max) ? 0 : Math.max(0, Math.round(position)),
      caption_id: captionId, mask: caption ? inputMask[caption.source] : Number(audioSource.value),
      speed: Number($('audio-speed').value), captions_only: !captionId && $('audio-mode').value === 'captions'
    });
  }
  function seekAudio(position) {
    seek.value = position;
    displayPosition();
    localPosition = seek.valueAsNumber;
    if (!state.library.audio.playing) return;
    if (localPosition >= Number(seek.max)) post('pause_audio');
    else playAudio(localPosition);
  }
  playButton.addEventListener('click', () => state.library.audio.playing ? post('pause_audio') : playAudio(seek.valueAsNumber));
  $('rewind-audio').addEventListener('click', () => seekAudio(seek.valueAsNumber - 10000));
  $('forward-audio').addEventListener('click', () => seekAudio(seek.valueAsNumber + 10000));
  seek.addEventListener('input', () => { seeking = true; displayPosition(); });
  seek.addEventListener('change', () => { seeking = false; seekAudio(seek.valueAsNumber); });
  for (const option of [audioSource, $('audio-mode'), $('audio-speed')]) {
    option.addEventListener('change', () => {
      if (state.library.audio.playing) playAudio(seek.valueAsNumber, option.id === 'audio-speed' ? singleId : '');
    });
  }
  followButton.addEventListener('click', () => followAudio(followButton.getAttribute('aria-pressed') !== 'true'));
  $('recording-default').addEventListener('change', event => post('set_recording_default', { enabled: event.target.checked }));
  $('enable-audio').addEventListener('change', event => post('set_recording', { enabled: event.target.checked }));
  $('stop-audio').addEventListener('click', () => post('set_recording', { enabled: false }));
  $('include-audio').addEventListener('change', event => post('set_audio_included', { enabled: event.target.checked }));
  $('restore-audio').addEventListener('click', () => post('recover_audio', { discard: false }));
  $('discard-audio').addEventListener('click', () => requestDiscard('recovery'));
  function dateFormatter(options) {
    const formats = new Map();
    return () => {
      const lang = document.documentElement.lang;
      if (!formats.has(lang)) formats.set(lang, new Intl.DateTimeFormat(lang, options));
      return formats.get(lang);
    };
  }
  const sessionDay = dateFormatter({ year: 'numeric', month: 'long', day: 'numeric' });
  const sessionTime = dateFormatter({ hour: 'numeric', minute: '2-digit' });
  function readSession(session) {
    if (!session || !text(session.id)) return null;
    return {
      id: session.id, title: text(session.title) || uiText('제목 없는 번역'),
      created_at_ms: finiteMs(session.created_at_ms), elapsed_ms: finiteMs(session.elapsed_ms),
      audio_bytes: finiteMs(session.audio_bytes), caption_count: Math.floor(finiteMs(session.caption_count)),
      // Which inputs produced captions, and the speakers heard most, both derived from the captions.
      sources: Array.isArray(session.sources) ? ['system', 'microphone'].filter(source => session.sources.includes(source)) : [],
      speakers: Array.isArray(session.speakers) ? session.speakers.map(speakerValue).filter(Boolean).slice(0, 3) : [],
      speaker_count: Math.floor(finiteMs(session.speaker_count))
    };
  }
  function readLibrary(library) {
    if (!library || typeof library !== 'object') return emptyLibrary;
    return {
      audio: readAudio(library.audio), show: library.show === true, busy: library.busy === true, can_save: library.can_save === true,
      message: uiText(text(library.message)), selected: readSession(library.selected),
      sessions: Array.isArray(library.sessions) ? library.sessions.map(readSession).filter(Boolean) : []
    };
  }
  function dateLabels(session) {
    const date = new Date(session.created_at_ms);
    if (!session.created_at_ms || !Number.isFinite(date.getTime())) return { day: uiText('날짜 미상'), time: '' };
    return { day: sessionDay().format(date), time: sessionTime().format(date) };
  }
  function countCaptions(n) { return uiCount(n, '자막 {n}개', 'caption', 'captions'); }
  const monthDay = dateFormatter({ month: 'long', day: 'numeric' });
  const weekday = dateFormatter({ weekday: 'long' });
  const startOfDay = date => new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  // 오늘 / 어제 / 12월 17일 with the weekday() beside it. Another year keeps the year.
  function dayHeading(session, now) {
    const date = new Date(session.created_at_ms);
    if (!session.created_at_ms || !Number.isFinite(date.getTime())) return { key: 'unknown', name: uiText('날짜 미상'), date: '' };
    const days = Math.round((startOfDay(now) - startOfDay(date)) / 864e5);
    const full = document.documentElement.lang === 'en' ? weekday().format(date) + ', ' + monthDay().format(date)
      : monthDay().format(date) + ' ' + weekday().format(date);
    if (days === 0) return { key: 'today', name: uiText('오늘'), date: full };
    if (days === 1) return { key: 'yesterday', name: uiText('어제'), date: full };
    const name = date.getFullYear() === now.getFullYear() ? monthDay().format(date) : sessionDay().format(date);
    return { key: sessionDay().format(date), name, date: weekday().format(date) };
  }
  // The title session_store.rs writes when none was typed. A title typed by hand in
  // the same shape is compared, not matched by pattern, so it stays as written.
  const pad2 = n => String(n).padStart(2, '0');
  function isDefaultTitle(session) {
    const date = new Date(session.created_at_ms);
    if (!session.created_at_ms || !Number.isFinite(date.getTime())) return false;
    return session.title === `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())} 번역`;
  }
  // 48초 · 42분 · 1시간 28분: whole minutes are enough in a list.
  function lengthLabel(ms) {
    const total = Math.floor(ms / 1000), hours = Math.floor(total / 3600), minutes = Math.floor(total / 60) % 60;
    if (total < 60) return total + uiText('초');
    return hours ? hours + uiText('시간') + (minutes ? ' ' + minutes + uiText('분') : '') : minutes + uiText('분');
  }
  // At most four figures: 132 KB · 7.0 MB · 12.4 MB · 240 MB · 1.25 GB.
  function sizeLabel(bytes) {
    if (bytes >= 999.5e6) return (bytes / 1e9).toFixed(2) + ' GB';
    if (bytes >= 99.95e6) return Math.round(bytes / 1e6) + ' MB';
    if (bytes >= 999.5e3) return (bytes / 1e6).toFixed(1) + ' MB';
    return Math.max(1, Math.round(bytes / 1e3)) + ' KB';
  }
  function showLibraryMessage(message) {
    setText(dom.libraryMessage, message);
    dom.libraryMessage.hidden = !message;
  }
  function renderLibraryRows() {
    const { sessions, busy } = state.library;
    const query = dom.librarySearch.value.trim().normalize().toLocaleLowerCase('ko-KR');
    const now = new Date();
    // The day in the key relabels 오늘 and 어제 after midnight.
    const key = JSON.stringify([document.documentElement.lang, sessions, query, startOfDay(now)]);
    const populated = sessions.length > 0;
    dom.libraryBrowser.hidden = !populated;
    dom.libraryEmpty.hidden = populated;
    dom.newSession.hidden = !populated;
    setText(dom.libraryCount, populated ? sessions.length.toLocaleString('ko-KR') + uiText('개') : '');
    if (libraryListKey !== key) {
      libraryListKey = key;
      const trashFocus = document.activeElement?.dataset.trashSessionId;
      const focused = trashFocus || document.activeElement?.dataset.sessionId;
      const fragment = document.createDocumentFragment();
      const days = new Map();
      const icons = $('library-icons').content;
      const libraryIcon = name => icons.querySelector(`[data-icon="${name}"]`);
      const trashIcon = icons.lastElementChild;
      libraryRows.clear();
      for (const session of sessions) {
        const { time } = dateLabels(session);
        // A default title repeats the day heading, so the row shows its start time instead.
        const untitled = isDefaultTitle(session);
        const label = untitled ? uiPhrase('{time} 번역', 'Session at {time}', { time }) : session.title;
        const matches = text => text.normalize().toLocaleLowerCase('ko-KR').includes(query);
        if (query && !matches(session.title) && !matches(label)) continue;
        const day = dayHeading(session, now);
        let list = days.get(day.key);
        if (!list) {
          const section = document.createElement('section'); section.className = 'library-day';
          const heading = document.createElement('h3');
          const name = document.createElement('span'); name.className = 'day-name'; name.textContent = day.name;
          const date = document.createElement('span'); date.className = 'day-date'; date.textContent = day.date;
          heading.append(name, date);
          list = document.createElement('ul'); list.setAttribute('aria-label', [day.name, day.date].filter(Boolean).join(' '));
          section.append(heading, list); fragment.append(section); days.set(day.key, list);
        }
        const audio = session.audio_bytes > 0;
        const item = document.createElement('li');
        const button = document.createElement('button'); button.className = 'library-row'; button.type = 'button';
        button.dataset.sessionId = session.id; button.title = untitled && document.documentElement.lang === 'en' ? label : session.title;
        button.toggleAttribute('data-audio', audio);
        const copy = document.createElement('span');
        const title = document.createElement('strong'); title.textContent = label;
        const meta = document.createElement('small');
        if (session.speakers.length) {
          // The speakers heard most, as in the captions, overlapping like a group.
          const faces = document.createElement('span'); faces.className = 'library-speakers'; faces.setAttribute('aria-hidden', 'true');
          for (const speaker of session.speakers) {
            const face = document.createElementNS('http://www.w3.org/2000/svg', 'svg'); face.setAttribute('viewBox', '0 0 24 24');
            const use = document.createElementNS('http://www.w3.org/2000/svg', 'use'); use.setAttribute('width', '24'); use.setAttribute('height', '24');
            if (speakerAvatars[speaker.avatar]) use.setAttribute('href', speakerAvatars[speaker.avatar]);
            face.append(use); faces.append(face);
          }
          meta.append(faces);
        }
        // A narrow window drops the caption count first, so the recording stays in view.
        const facts = [
          [!untitled && time, 'time'],
          [session.speaker_count > 0 && uiCount(session.speaker_count, '화자 {n}명', 'speaker', 'speakers'), 'span'],
          [session.caption_count > 0 ? countCaptions(session.caption_count) : uiText('자막 없음'), 'span', 'meta-captions'],
          [audio && uiText('녹음 ') + sizeLabel(session.audio_bytes), 'span', 'meta-audio']
        ].filter(([value]) => value);
        facts.forEach(([value, tag, name], index) => {
          const fact = document.createElement(tag);
          if (name) fact.className = name;
          fact.textContent = (index ? ' · ' : '') + value;
          if (name === 'meta-audio' && document.documentElement.lang === 'en') {
            const prefix = document.createElement('span');
            prefix.textContent = uiText('녹음 ');
            fact.replaceChildren(index ? ' · ' : '', prefix, sizeLabel(session.audio_bytes));
            fact.setAttribute('aria-label', value);
          }
          meta.append(fact);
        });
        const duration = document.createElement('span'); duration.className = 'library-row-length'; duration.textContent = lengthLabel(session.elapsed_ms);
        duration.setAttribute('aria-label', uiText('번역 시간 ') + duration.textContent);
        const icon = document.createElement('span'); icon.className = 'library-row-icon';
        // Shape says which inputs were heard; the accent says the recording was kept.
        const sources = session.sources.join('+');
        const inputs = { system: uiText('시스템 소리'), microphone: uiText('마이크'), 'system+microphone': uiText('시스템 소리와 마이크') }[sources];
        icon.append(libraryIcon(inputs ? sources : audio ? 'audio' : 'captions').cloneNode(true));
        if (inputs) { icon.setAttribute('role', 'img'); icon.setAttribute('aria-label', inputs); icon.title = inputs; }
        const trash = document.createElement('button'); trash.className = 'session-trash-button library-trash'; trash.type = 'button';
        trash.dataset.trashSessionId = session.id; trash.title = uiText('휴지통으로 이동');
        trash.append(trashIcon.cloneNode(true));
        trash.setAttribute('aria-label', uiPhrase('{title} 삭제', 'Move {title} to Trash', { title: label }));
        copy.append(title, meta); button.append(icon, copy, duration); item.append(button, trash); list.append(item);
        libraryRows.set(session.id, button);
      }
      dom.libraryList.replaceChildren(fragment);
      dom.noResults.hidden = !populated || libraryRows.size > 0;
      setText($('library-query'), query ? '‘' + dom.librarySearch.value.trim() + '’' : '');
      if (focused) {
        const row = libraryRows.get(focused);
        const target = (trashFocus ? row?.nextElementSibling : row) || (populated ? dom.librarySearch : dom.firstSession);
        target.focus({ preventScroll: true });
      }
    }
    for (const row of libraryRows.values()) {
      row.disabled = busy || state.library.can_save;
      row.nextElementSibling.disabled = busy;
    }
  }
  $('chrome-share').addEventListener('click', () => post('share_chrome'));
  function renderChromeSharing() {
    const panel = $('chrome-sharing');
    const mode = state.chromeShare;
    const paired = state.chrome && active();
    dom.settingsButton.disabled = !!state.chrome;
    $('chrome-share').hidden = !!paired;
    panel.hidden = !mode && !paired;
    if (paired) {
      dom.toolbar.hidden = false;
      setText($('chrome-share-detail'), state.chrome === 'mirror'
        ? uiPhrase('Chrome에서 번역한 자막을 표시합니다.', 'Showing captions translated in Chrome.')
        : uiPhrase('마이크를 켜면 내 음성의 자막도 Chrome에 표시됩니다.', 'If you turn on the microphone, Chrome will also receive captions of your speech.'));
    }
    if (!mode) return;
    dom.toolbar.hidden = false;
    const sharing = mode === 'waiting' || mode === 'connected';
    setText($('chrome-share'), sharing ? uiPhrase('공유 중지', 'Stop sharing') : uiPhrase('Chrome에 공유', 'Share with Chrome'));
    setText($('chrome-share-detail'), mode === 'connected'
      ? uiPhrase('Chrome에 새 자막을 공유 중입니다.', 'Sharing new captions with Chrome.')
      : mode === 'waiting' ? uiPhrase('90초 안에 Chrome에서 앱에 연결하세요.', 'Connect from Chrome within 90 seconds.')
      : mode === 'failed' ? uiPhrase('연결하지 못했습니다. 다시 시도하세요.', 'Could not connect. Try again.')
      : uiPhrase('마이크를 포함해 새 자막만 공유합니다.', 'Only new captions, including microphone captions, will be shared.'));
  }
  function renderLibrary() {
    const view = currentView();
    const { selected, can_save: canSave, busy, message } = state.library;
    const home = view === 'library', archive = view === 'archive', review = view === 'review';
    dom.library.hidden = !home;
    dom.conversation.hidden = home;
    dom.conversation.setAttribute('aria-label', archive ? uiText('저장된 번역') : review ? uiText('번역 결과') : uiText('실시간 번역'));
    dom.toolbar.hidden = home || (active() && !archive);
    dom.back.hidden = active() && !archive;
    dom.back.disabled = busy;
    dom.archivedHeading.hidden = !archive;
    dom.archiveActions.hidden = !archive;
    dom.reveal.disabled = dom.trash.disabled = busy;
    dom.review.hidden = !review && !(home && canSave);
    dom.controls.hidden = view !== 'translation';
    dom.newSession.disabled = dom.firstSession.disabled = busy;
    dom.save.disabled = busy || savingDraft || !!state.translations?.reviewing;
    if (state.chrome) setText(dom.save, uiPhrase('저장하고 닫기', 'Save and close'));
    dom.save.title = state.translations?.reviewing ? uiText('재번역을 마치거나 취소한 뒤 저장할 수 있습니다.') : uiText(saveTitle);
    dom.discardReview.disabled = busy || savingDraft;
    renderAudio(view);
    renderChromeSharing();
    showLibraryMessage([message, state.library.audio.error].filter(Boolean).join(' · '));
    if (home) renderLibraryRows();
    if (selected) {
      const { day, time } = dateLabels(selected);
      const title = document.documentElement.lang === 'en' && isDefaultTitle(selected)
        ? uiPhrase('{time} 번역', 'Session at {time}', { time }) : selected.title;
      setText(dom.archiveTitle, title);
      setText(dom.archiveMeta, [day, time, formatTime(selected.elapsed_ms), countCaptions(selected.caption_count), selected.audio_bytes ? uiText('녹음 ') + size(selected.audio_bytes) : uiText('자막만 저장됨')].filter(Boolean).join(' · '));
    }
    if (!dom.review.hidden) {
      setText(dom.reviewTitle, home ? uiText('저장하지 않은 번역') : uiText('번역 결과 저장'));
      setText(dom.reviewDuration, state.elapsed_ms ? formatTime(state.elapsed_ms) : '');
    }
    renderModels();
    if (displayedView !== view && nativeReady && !modalOpen()) {
      if (home) (libraryRows.get(focusedSessionId) || dom.libraryTitle).focus({ preventScroll: true });
      else if (archive) dom.archiveTitle.focus({ preventScroll: true });
      else if (review) dom.titleInput.focus({ preventScroll: true });
      else (modelsMissing() ? dom.record : dom.systemInput).focus({ preventScroll: true });
    }
    displayedView = view;
  }
  const soundSettings = () => desktop ? uiText('소리 설정') : uiText('시스템 설정');
  const micSettings = () => windows ? uiText('마이크 개인정보 설정') : soundSettings();
  const soundButton = $('open-permissions');
  const micButton = $('open-microphone-permissions');
  setText($('sound-settings-label'), soundSettings());
  setText($('mic-settings-label'), micSettings());
  soundButton.title = desktop ? uiText('소리 설정 열기') : uiText('시스템 소리 녹음 권한을 시스템 설정에서 확인');
  micButton.title = desktop ? micSettings() + uiText(' 열기') : uiText('마이크 권한을 시스템 설정에서 확인');
  soundButton.setAttribute('aria-label', soundButton.title);
  micButton.setAttribute('aria-label', micButton.title);
  if (desktop) {
    // Windows and Linux report device state when connecting. Refreshing the
    // snapshot cannot query the OS's microphone authorization on these hosts.
    setText($('permissions-title'), uiText('오디오 입력'));
    $('refresh-status').hidden = true;
    if (linux) {
      $('permissions-title').parentElement.append(soundButton);
      micButton.hidden = true;
    }
  }
  let settingsFailure = '';
  const settingsHelp = $('settings-unavailable');
  function openAudioSettings(microphone) {
    settingsFailure = '';
    settingsHelp.hidden = true;
    post(microphone ? 'open_microphone_permissions' : 'open_permissions');
  }
  window.cueSettingsUnavailable = microphone => {
    if (!desktop || typeof microphone !== 'boolean') return;
    const instructions = linux ? uiText('소리 설정을 열지 못했습니다. 시스템의 소리 설정에서 기본 입력 장치와 출력 장치를 확인하세요.')
      : microphone ? uiText('마이크 설정을 열지 못했습니다. Windows 설정에서 ‘마이크 개인정보 설정’을 검색하고 데스크톱 앱의 마이크 액세스를 확인하세요.')
      : uiText('소리 설정을 열지 못했습니다. Windows 설정의 ‘시스템 → 소리’에서 기본 출력 장치를 확인하세요.');
    if (dom.settings.open) {
      setText(settingsHelp, instructions);
      settingsHelp.hidden = false;
      settingsHelp.scrollIntoView({ block: 'nearest' });
    } else if (state.action === (microphone ? 'microphone_permissions' : 'permissions')) {
      settingsFailure = instructions;
      renderAccess(state.action);
    }
  };
  let micAccess = 'unknown';
  let micCovered = false;
  window.cueMicrophoneAccess = (value, covered = false) => {
    if (desktop || (micAccess === value && micCovered === covered) || !['authorized','denied','restricted','undetermined','unknown'].includes(value)) return;
    micCovered = covered === true;
    micAccess = value;
    renderAccess(recoveryAction());
    renderInputs();
  };
  function renderAccess(action) {
    const system = state.inputs.system.state;
    const mic = state.inputs.microphone.state;
    const badge = (id, label, tone = '') => {
      setText($(id), label);
      $(id).dataset.tone = tone;
    };
    const inputBadge = (id, input) => {
      if (input === 'active') badge(id, uiText('연결됨'), 'ok');
      else if (input === 'starting') badge(id, uiText('연결 중'));
      else if (input === 'error') badge(id, uiText('확인 필요'), 'warning');
      else badge(id, uiText('사용할 때 확인'));
    };
    inputBadge('system-access', system);
    if (desktop) {
      inputBadge('mic-access', mic);
      setText($('system-access-help'), system === 'error' ? uiText('소리 설정에서 기본 출력 장치를 확인하세요.') :
        uiText('기본 출력 장치에서 재생되는 소리를 번역합니다.'));
      setText($('mic-access-help'), windows ? uiText('Windows에서 데스크톱 앱의 마이크 액세스를 허용하세요.') :
        mic === 'error' ? uiText('기본 입력 장치와 마이크 음소거 상태를 확인하세요.') :
        uiText('기본 입력 장치로 내 목소리를 번역합니다.'));
    } else {
      const labels = { authorized:uiText('허용됨'), denied:uiText('허용 안 됨'), restricted:uiText('사용 제한'), undetermined:uiText('처음 사용할 때 요청'), unknown:uiText('사용할 때 확인') };
      badge('mic-access', labels[micAccess], micAccess === 'authorized' ? 'ok' :
        ['denied','restricted'].includes(micAccess) ? 'warning' : '');
      setText($('mic-access-help'), micAccess === 'restricted' ? uiText('이 Mac의 사용 제한을 확인하거나 관리자에게 문의하세요.') :
        micAccess === 'denied' ? uiText('시스템 설정에서 CueThread의 마이크 접근을 허용하세요.') :
        micCovered ? uiText('덮개가 닫혀 있어 내장 마이크를 사용할 수 없습니다.') :
        uiText('마이크를 켜면 내 목소리도 번역합니다.'));
      setText($('system-access-help'), system === 'error' ? uiText('출력 장치와 시스템 오디오 녹음 설정을 확인하세요.') :
        uiText('화면 녹화 없이 소리만 사용합니다.'));
    }
    const retry = $('retry-input');
    retry.hidden = true;
    dom.notice.classList.remove('access-restored');
    const isMic = action === 'microphone_permissions';
    if (!isMic && action !== 'permissions') return;
    const allowed = isMic && micAccess === 'authorized';
    const restricted = isMic && micAccess === 'restricted';
    const canRetry = ['starting','live'].includes(state.phase) && (isMic ? mic : system) === 'error';
    retry.hidden = !canRetry || (isMic && !desktop && !allowed);
    retry.dataset.command = isMic ? 'retry_microphone' : 'retry_system';
    setText(retry, isMic ? uiText('마이크 다시 켜기') : uiText('다시 연결'));
    dom.recovery.hidden = allowed || restricted;
    if (allowed) {
      dom.notice.classList.add('access-restored');
      setText(dom.noticeTitle, uiText('마이크 접근이 허용되었습니다'));
      setText(dom.noticeText, uiText('내 목소리를 번역하려면 마이크를 다시 켜세요.'));
    } else if (restricted) {
      setText(dom.noticeTitle, uiText('마이크 사용이 제한되어 있습니다'));
      setText(dom.noticeText, $('mic-access-help').textContent);
    } else {
      setText(dom.noticeTitle, !isMic ? uiText('시스템 소리에 연결할 수 없습니다') :
        desktop ? uiText('마이크에 연결할 수 없습니다') : uiText('마이크 권한이 필요합니다'));
      setText(dom.noticeText, settingsFailure || state.notice_message || state.status);
    }
  }
  const speechLanguage = $('speech-language');
  const route = $('language-route');
  const languageMenu = $('language-menu');
  const languageOptions = [...languageMenu.querySelectorAll('[data-mode]')];
  const targets = [...languageMenu.querySelectorAll('[data-target]')];
  const display = $('caption-display');
  const locale = $('app-locale');
  const targetPreferences = new Map();
  const languageButtons = () => state.language?.target ? targets : languageOptions;
  function saveLanguage(target = state.language.target) {
    // Switching the output should work immediately for both spoken languages.
    // Prefer saved choices, falling back to this run for older hosts.
    const preferences = target === state.language.target
      ? { recognition: speechLanguage.value, show_original: display.value === 'both' }
      : state.language.other || targetPreferences.get(target) || { recognition: 'auto', show_original: false };
    const settings = { target, recognition: preferences.recognition, show_original: preferences.show_original, locale: locale.value };
    if (!post('set_language', settings)) return renderLanguage();
    if (target !== state.language.target || settings.recognition !== state.language.recognition) dom.record.disabled = true;
    for (const control of [...targets, display, speechLanguage, locale]) control.disabled = true;
  }
  for (const option of targets) option.addEventListener('click', () => {
    toggleLanguageMenu(false);
    route.focus();
    if (option.dataset.target === state.language.target) return;
    saveLanguage(option.dataset.target);
  });
  for (const control of [display, locale]) control.addEventListener('change', () => {
    if (!control.disabled) saveLanguage();
  });
  function toggleLanguageMenu(open) {
    languageMenu.hidden = !open;
    route.setAttribute('aria-expanded', String(open));
    if (open) {
      const current = languageButtons().find(option => !option.disabled && option.getAttribute('aria-pressed') === 'true');
      if (current) current.focus();
    }
  }
  route.addEventListener('click', () => toggleLanguageMenu(languageMenu.hidden));
  document.addEventListener('pointerdown', event => {
    if (!languageMenu.hidden && !route.contains(event.target) && !languageMenu.contains(event.target)) toggleLanguageMenu(false);
  });
  document.addEventListener('focusin', event => {
    if (!languageMenu.hidden && event.target !== route && !languageMenu.contains(event.target)) toggleLanguageMenu(false);
  });
  document.addEventListener('keydown', event => {
    if (languageMenu.hidden) return;
    if (event.key === 'Escape') {
      event.preventDefault(); toggleLanguageMenu(false); route.focus();
    } else if (languageButtons().includes(event.target) && ['ArrowUp','ArrowDown'].includes(event.key)) {
      event.preventDefault();
      languageButtons().find(option => option !== document.activeElement)?.focus();
    }
  });
  for (const option of languageOptions) {
    option.addEventListener('click', () => {
      toggleLanguageMenu(false); route.focus();
      if (speechLanguage.disabled || speechLanguage.value === option.dataset.mode) return;
      speechLanguage.value = option.dataset.mode;
      speechLanguage.dispatchEvent(new Event('change'));
    });
  }
  function renderLanguage() {
    const language = state.language;
    const modern = Boolean(language?.target);
    const supported = modern && language.supported !== false;
    $('recognition-language').hidden = !language || (modern && !supported);
    $('recognize-korean').hidden = !modern;
    $('original-setting').hidden = !supported;
    $('locale-setting').hidden = !modern;
    $('legacy-target').hidden = modern;
    for (const option of languageOptions) option.disabled = option.hidden = modern;
    for (const option of targets) option.disabled = option.hidden = !supported;
    const heading = modern ? uiText('다음 언어로 번역') : uiText('음성 인식 언어');
    languageMenu.setAttribute('aria-label', heading);
    setText($('language-heading'), heading);
    vocab.hidden = language?.target === 'en';
    $('translation-settings-heading').hidden = !supported && vocab.hidden;
    dom.list.setAttribute('aria-label', state.captionTarget === 'en' ? uiText('영어 자막') : uiText('한국어 자막'));
    if (modern) {
      const locked = active() || !!state.translations?.reviewing || state.models.changing_pair;
      targetPreferences.set(language.target, { recognition: language.recognition, show_original: language.show_original });
      locale.disabled = false;
      setText($('locale-error'), uiText(language.error || ''));
      locale.value = language.locale;
      speechLanguage.value = language.recognition;
      speechLanguage.disabled = locked || !supported || language.forced;
      const notice = uiText(language.error || '') || (state.models.changing_pair ? uiText('모델 작업이 끝난 뒤 변경하세요.')
        : locked ? uiText('번역이 끝난 뒤 변경하세요.')
        : language.forced ? uiText('현재 환경에서는 자동 인식만 사용할 수 있습니다.') : '');
      setText($('language-help'), notice || uiText('언어를 잘못 감지할 때만 선택하세요. 앱을 다시 열면 자동 감지로 돌아갑니다.'));
      setText($('route-notice'), notice);
      display.value = language.show_original ? 'both' : 'translation';
      display.disabled = !supported;
      route.disabled = !!state.chrome || !supported;
      const title = language.target === 'en' ? uiText('영어로 번역') : uiText('한국어로 번역');
      setText($('source-language'), title);
      route.setAttribute('aria-label', title);
      for (const option of targets) {
        option.disabled = speechLanguage.disabled;
        option.setAttribute('aria-pressed', String(option.dataset.target === language.target));
      }
      return;
    }
    speechLanguage.disabled = !language || active() || state.models.changing_pair || language.forced;
    speechLanguage.value = state.bilingual ? 'auto' : 'en';
    setText($('language-help'), language?.error || (language?.forced
      ? uiText('현재 환경에서는 자동 인식만 사용할 수 있습니다.')
      : state.models.changing_pair ? uiText('모델 작업이 끝난 뒤 변경하세요.')
      : active() ? uiText('번역이 끝난 뒤 변경하세요.')
      : uiText('한 문장에 두 언어가 섞이면 정확도가 낮아질 수 있습니다.')));
    setText($('source-language'), state.bilingual ? uiText('한·영 자동') : uiText('영어'));
    route.disabled = !language;
    if (!language && !languageMenu.hidden) toggleLanguageMenu(false);
    route.setAttribute('aria-label', state.bilingual ? uiText('영어·한국어 자동 인식, 한국어 자막') : uiText('영어만 인식, 한국어 자막'));
    for (const option of languageOptions) {
      option.disabled = speechLanguage.disabled;
      option.setAttribute('aria-pressed', String(option.dataset.mode === speechLanguage.value));
    }
    setText($('route-notice'), language?.error || (speechLanguage.disabled ? $('language-help').textContent : uiText('자막 언어는 한국어로 고정됩니다.')));
  }
  speechLanguage.addEventListener('change', () => {
    if (state.language?.target) {
      if (speechLanguage.disabled) return;
      return saveLanguage();
    }
    if (!speechLanguage.disabled && post('set_bilingual', { enabled: speechLanguage.value === 'auto' })) {
      speechLanguage.disabled = true;
      for (const option of languageOptions) option.disabled = true;
    } else renderLanguage();
  });
  function render() {
    renderLanguage();
    const readingAnchor = captureReadingAnchor();
    const recording = active();
    const action = recoveryAction();
    const prepareModels = modelsMissing() && !recording;
    const inputError = Object.values(state.inputs).some((input) => input.state === 'error');
    const wasRecording = ['live', 'starting', 'finishing'].includes(dom.record.dataset.phase);
    dom.record.dataset.phase = state.phase;
    const finishing = state.phase === 'finishing';
    const scanning = state.models.scanning || (state.models.route_pending && !state.models.installing);
    const changing = switching && switching.command !== 'install_models';
    const manage = !recording && !changing && (prepareModels || state.models.installing);
    dom.record.classList.toggle('needs-model', manage);
    const inputNotice = speechInputNotice();
    dom.record.disabled = (!!state.chrome && !recording) || !!inputNotice || !!changing || finishing || (!recording && scanning) || (!recording && !manage && noInputs());
    const status = modelStatus();
    const modelLabel = status.kind === 'progress' ? uiText('받는 중 ') + status.label :
      status.kind === 'error' ? uiText('설치 확인') : status.label;
    const recordLabel = finishing ? uiText('자막 마무리 중') : recording ? uiText('번역 중지') : manage ? modelLabel :
      state.phase === 'error' ? uiText('다시 시작') : state.phase === 'stopped' ? uiText('번역 다시 시작') : uiText('번역 시작');
    setText(dom.recordLabel, recordLabel);
    dom.record.setAttribute('aria-label', recordLabel + ' (' + shortcuts.enterName + ')');
    dom.record.title = recordLabel + ' (' + shortcuts.commandText('Enter') + ')';
    if (wasRecording !== recording || !dom.recordIcon.firstChild) {
      dom.recordIcon.replaceChildren();
      if (recording) { const stop = document.createElement('span'); stop.className = 'stop-glyph'; dom.recordIcon.append(stop); }
      else {
        const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg'); svg.setAttribute('viewBox', '0 0 20 20'); svg.setAttribute('width', '19'); svg.setAttribute('height', '19');
        const path = document.createElementNS('http://www.w3.org/2000/svg', 'path'); path.setAttribute('d', 'm7 4 9 6-9 6V4Z'); path.setAttribute('fill', 'currentColor'); svg.append(path); dom.recordIcon.append(svg);
      }
    }
    dom.indicator.dataset.phase = recording && !finishing && noInputs() ? 'waiting' : state.phase;
    setText(dom.phase, recording && !finishing && noInputs() ? uiText('입력 대기') : phaseLabels[state.phase]);
    dom.elapsed.hidden = state.elapsed_ms === 0 && !recording;
    const needsAttention = state.phase === 'error' || inputError || action !== '';
    const view = currentView();
    dom.notice.hidden = (prepareModels && !state.captions.length) || !needsAttention || view === 'archive' || view === 'library' || (view === 'review' && !state.action);
    if (dom.notice.dataset.action !== action) settingsFailure = '';
    dom.notice.dataset.action = action;
    dom.notice.classList.toggle('error', state.phase === 'error' && !action);
    const notices = {
      models: state.models.installing ? uiText('기기에서 모델 준비 중') : uiText('이 기기에 모델을 설치하세요'),
      lag: uiText('자막이 늦게 표시되었습니다'),
      retry_translation: uiText('번역하지 못했습니다'),
    };
    setText(dom.noticeTitle, notices[action] || (inputError ? uiText('오디오 입력을 확인해 주세요') : uiText('번역을 계속할 수 없습니다')));
    setText(dom.noticeText, state.notice_message || (action === 'models' ? state.models.message || uiText('음성 인식과 번역 모델이 필요합니다.') : state.status));
    const languageRoute = state.language?.target ? $('source-language').textContent : state.bilingual ? uiText('영어·한국어 → 한국어') : uiText('영어 → 한국어');
    const activity = recording ? renderActivity() : '';
    const listening = state.language?.target || state.bilingual ? uiText('음성을 듣고 있습니다.') : uiText('영어 음성을 듣고 있습니다.');
    setText(dom.status, changing ? '' : inputNotice ? inputNotice : !recording && state.models.installing ? uiText('상단의 모델 버튼에서 진행 상황을 확인하세요.')
      : noInputs() ? (recording ? uiText('입력을 켜면 이어집니다. 지금까지의 자막은 유지돼요.') : uiText('시스템 소리나 마이크를 켜서 입력을 선택하세요.'))
      : needsAttention && state.speechService ? languageRoute + ' · ' + state.speechService.name
      : needsAttention ? languageRoute + uiText(' · 이 기기에서 음성 인식')
      : state.phase === 'live' && state.captions.length ? activity
      : state.status || (recording ? listening : ''));
    dom.recovery.hidden = prepareModels || (inputError && !action);
    const recovery = {
      permissions: soundSettings() + uiText(' 열기'),
      microphone_permissions: micSettings() + uiText(' 열기'),
      models: status.kind === 'select' ? uiText('모델 선택') : uiText('모델 설치'),
      lag: uiText('모델 비교'),
      retry_translation: uiText('번역 다시 시도'),
    };
    setText(dom.recovery, recovery[action] || uiText('다시 확인'));
    const measured = !state.models.job?.reused_measurement && !recording && !state.translations?.automatic && state.models.job?.stage === 'ready'
      && state.models.job.id === state.models.current && state.models.job.measurement;
    const warning = measured?.needs_review ? uiText('샘플 번역 확인 필요')
      : measured?.content_warning ? uiText('샘플 내용 확인 필요')
      : measured?.slow || measured?.limited ? uiText('자막이 늦게 표시될 수 있습니다') : '';
    const suggested = profileById(state.models.recommended || state.models.trial);
    const preset = measured && uiText(state.translations?.items.find(item => item.id === state.translations.local)?.preset);
    const readyTitle = preset ? '‘' + preset + uiText('’ 구성 준비 완료') : uiText('번역 준비 완료');
    setText($('empty-title'), warning || (noInputs() ? uiText('번역할 소리를 선택하세요') : measured ? readyTitle : uiText('실시간 번역')));
    $('suggest-model').hidden = !warning;
    if (warning) setText($('suggest-model'), suggested && suggested.id !== state.models.active ? suggested.name + uiText(' 구성 보기') : uiText('성능 다시 확인하기'));
    const holdKey = shortcuts.holdKey();
    setText($('empty-instruction'), inputNotice ? inputNotice : measured?.needs_review ? uiText('샘플 번역을 확인하지 못했습니다. 다시 검사해 주세요.')
      : measured?.content_warning ? uiText('샘플의 숫자나 핵심 표현을 확인하지 못했습니다. 다른 구성과 비교해 보세요.')
      : warning ? text(state.models.reason)
      : noInputs() ? uiText('시스템 소리나 마이크를 켜세요.')
      : holdKey && !state.speechService ? uiPhrase('번역을 시작한 뒤 {key} 키를 누른 채 말하세요.', 'Start translation, then hold {key} while you speak.', { key: holdKey })
      : state.language?.target ? uiText('영상이나 회의의 음성을 실시간으로 번역합니다.')
      : state.bilingual ? uiText('영어는 한국어로 번역하고, 한국어는 그대로 표시합니다.')
      : state.inputs.microphone.enabled ? uiText('영어로 말하면 한국어 자막이 표시됩니다.')
      : uiText('번역할 영어 영상이나 회의 소리를 재생하세요.'));
    if (prepareModels) {
      const waiting = scanning || jobBusy();
      const canUseInstalled = status.kind === 'select' && state.models.profiles.some(p =>
        p.installed && captionModels.canActivate(state.models, p) && !modelLocked('activate_profile', p.id));
      setText($('empty-title'), waiting || state.models.retest_required ? status.title : status.kind === 'error' ? uiText('설치를 완료하지 못했습니다') : status.kind === 'select' ? uiText('모델을 선택하세요') : uiText('모델 설치가 필요합니다'));
      setText($('empty-instruction'), scanning ? uiText('설치된 모델을 확인하는 중입니다.') :
        state.models.job?.stage === 'paused' && (status.kind === 'error' || awaitingTest(state.models.job)) ? text(state.models.job.message) :
        status.kind === 'paused' ? uiText('이미 받은 파일은 유지됩니다. 다운로드를 이어서 진행할 수 있습니다.') :
        waiting ? uiText('앱을 종료하지 않으면 창을 닫아도 설치가 계속됩니다.') :
        state.models.retest_required ? uiText('현재 구성을 다시 검사하거나 다른 구성을 선택하세요.') :
        state.models.unsupported ? text(profileById(state.models.active)?.suitability_reason) || uiText('다음 번역을 시작하려면 다른 구성을 선택하세요.') :
        status.kind === 'error' ? uiText('아래 버튼을 눌러 원인을 확인하고 다시 시도하세요.') :
        canUseInstalled ? uiText('설치된 구성으로 바로 시작할 수 있습니다.') :
        status.kind === 'select' ? uiText('설치한 모델을 확인하세요.') : uiText('음성 인식과 번역에 사용할 모델을 설치하세요.'));
    }
    renderAccess(action);
    renderLibrary(); renderInputs(); syncTimer();
    if (view !== 'library') {
      renderHistory(); reconcileCaptions();
      restoreReadingAnchor(readingAnchor);
      highlightAudio();
      if (followLatest) scheduleBottom();
    }
    syncWelcome(view !== 'library' && !dom.empty.hidden, view === 'translation' && state.phase === 'idle' && !modelsMissing());
  }
  // Settings acknowledgements arrive only after launch and explicit saves.
  // Routine caption updates must never replace an in-progress edit.
  const vocab = $('vocabulary');
  const entries = $('term-rows');
  const termNote = $('term-note');
  let savedTerms = { terms: [], enabled: false };
  let savingTerms = false;
  let asrTermsSupported = !desktop;
  const termsHelp = $('asr-terms-help').textContent;
  function updateTermSupport() {
    const profile = profileById(state.models.active);
    const whisper = profile?.recognizer_kind ? profile.recognizer_kind === 'whisper' :
      state.models.component_info?.[profile?.qwen]?.runtime === 'whisper.cpp' || ['turbo', 'wsmall'].includes(profile?.qwen);
    $('term-asr').hidden = !asrTermsSupported;
    $('use-asr-terms').disabled = whisper || !asrTermsSupported;
    setText($('asr-terms-help'), whisper ? uiText('Whisper에서는 한국어 표기가 있는 용어만 번역에 사용합니다.') : uiText(termsHelp));
    const count = savedTerms.terms.length;
    const enabled = !$('use-asr-terms').disabled && savedTerms.enabled;
    setText($('term-count'), count ? uiCount(count, '{n}개', 'term', 'terms') + (enabled ? uiText(' · 인식에 사용 중') : '') : '');
  }
  function addTerm(pair = ['', '']) {
    const row = document.createElement('div');
    for (const [i, label] of [uiText('영어 용어'), uiText('한국어 표기 (선택)')].entries()) {
      const input = document.createElement('input');
      input.value = pair[i];
      input.spellcheck = false;
      input.autocomplete = 'off';
      input.autocapitalize = 'off';
      input.setAttribute('aria-label', label);
      input.placeholder = i ? uiText('한국어 표기 (선택)') : uiText('영어 용어');
      input.maxLength = i ? 40 : 60;
      row.append(input);
    }
    const remove = document.createElement('button');
    remove.type = 'button';
    remove.className = 'text-button';
    remove.textContent = uiText('삭제');
    remove.onclick = () => {
      row.remove();
      if (!entries.childElementCount) addTerm();
      updateTerms();
      entries.lastElementChild.firstChild.focus();
    };
    row.append(remove);
    entries.append(row);
    return row;
  }
  function draftTerms() {
    const terms = Array.from(entries.children, row =>
      Array.from(row.querySelectorAll('input'), input => input.value.trim())
    ).filter(pair => pair[0] || pair[1]);
    return { terms, enabled: !!terms.length && $('use-asr-terms').checked };
  }
  function updateTerms() {
    const draft = draftTerms();
    const dirty = JSON.stringify(draft.terms) !== JSON.stringify(savedTerms.terms)
      || draft.enabled !== savedTerms.enabled;
    $('add-term').disabled = entries.childElementCount >= 8;
    $('save-terms').disabled = !dirty || savingTerms || active();
    $('undo-terms').hidden = !dirty;
    setText(termNote, active() ? uiText('번역이 끝난 뒤 수정하세요.') : dirty ? uiText('아직 저장하지 않은 변경 사항이 있습니다.') : '');
    [...entries.children].forEach((row,i) => row.lastElementChild.setAttribute('aria-label',
      uiPhrase('{n}번째 용어 삭제', 'Remove term {n}', { n: i + 1 })));
  }
  function resetTerms() {
    entries.replaceChildren();
    savedTerms.terms.forEach(addTerm);
    if (!entries.childElementCount) addTerm();
    $('use-asr-terms').checked = savedTerms.enabled;
    updateTermSupport();
    updateTerms();
  }
  $('add-term').onclick = () => {
    if (entries.childElementCount < 8) addTerm().firstChild.focus();
    updateTerms();
  };
  $('undo-terms').onclick = resetTerms;
  $('term-fields').addEventListener('input', updateTerms);
  $('save-terms').onclick = () => {
    const vocabulary = draftTerms();
    if (vocabulary.terms.some(pair => !pair[0])) {
      setText(termNote, uiText('한국어 표기와 함께 영어 용어를 입력하세요.')); return;
    }
    savingTerms = post('save_vocabulary', { vocabulary });
    $('term-fields').disabled = savingTerms;
    setText(termNote, savingTerms ? uiText('저장 중…') : uiText('앱 연결을 확인하세요.'));
  };
  function receiveTerms(change) {
    if (change) {
      savingTerms = false;
      if (change.value) {
        savedTerms = change.value;
        asrTermsSupported = change.asr_supported;
        resetTerms();
        if (change.saved) setText(termNote, ($('use-asr-terms').disabled || !savedTerms.enabled) && savedTerms.terms.some(pair => !pair[1])
          ? (!$('use-asr-terms').disabled ? uiText('저장했습니다. 한국어 표기가 없는 용어는 ‘영어 음성 인식에도 사용’을 켜야 적용됩니다.')
            : uiText('저장했습니다. 현재 모델은 한국어 표기를 입력한 용어만 번역에 사용합니다.'))
          : uiText('저장했습니다. 다음 번역부터 적용됩니다.'));
      } else {
        updateTerms();
        setText(termNote, uiText(text(change.error)));
      }
    }
    if ($('term-fields').disabled !== (savingTerms || active())) {
      $('term-fields').disabled = savingTerms || active();
      if (!change) updateTerms();
    }
  }
  resetTerms();
  vocab.addEventListener('toggle', () => {
    if (vocab.open) vocab.scrollIntoView({ block: 'nearest' });
  });

  window.cueReceive = (snapshot) => {
    if (snapshot?.meter) { updateMeter(snapshot.meter, snapshot.peak); return; }
    if (!snapshot || typeof snapshot !== 'object' || !phases.has(snapshot.phase)) return;
    document.documentElement.dataset.target = snapshot.language?.target || 'ko';
    const language = snapshot.language;
    if (setUILocale(language?.locale === 'system' ? language.system_language || 'system' : language?.locale)) {
      renderFolderLabels();
      for (const row of entries.children) {
        setText(row.lastElementChild, uiText('삭제'));
        row.querySelectorAll('input').forEach((input, index) => {
          input.placeholder = index ? uiText('한국어 표기 (선택)') : uiText('영어 용어');
          input.setAttribute('aria-label', input.placeholder);
        });
      }
      updateTerms();
    }
    const history = {};
    for (const key of ['older_count', 'newer_count', 'evicted', 'translation_omitted', 'preview_skipped']) history[key] = Math.floor(finiteMs(snapshot.history && snapshot.history[key]));
    const inputs = {};
    for (const source of ['system', 'microphone']) {
      const input = snapshot.inputs && snapshot.inputs[source];
      const enabled = input && typeof input.enabled === 'boolean' ? input.enabled : source === 'system';
      inputs[source] = { enabled, state: input && inputStates.has(input.state) ? input.state : !enabled ? 'off' : snapshot.phase === 'live' ? 'active' : snapshot.phase === 'starting' ? 'starting' : 'ready', signal: input && inputSignals.has(input.signal) ? input.signal : null };
    }
    const captions = Array.isArray(snapshot.captions) ? snapshot.captions.filter((c) => c && typeof c === 'object' && text(c.id)).map((c) => ({
      id: text(c.id), source: c.source === 'microphone' ? 'microphone' : 'system', speaker: speakerValue(c.speaker), at_ms: finiteMs(c.at_ms), end_ms: finiteMs(c.end_ms), english: text(c.english), korean: text(c.korean), status: captionStatuses.has(c.status) ? c.status : text(c.korean) ? 'final' : 'untranslated', revised: c.revised === true, reason: uiText(text(c.reason)),
      clear_translation: c.clear_translation === true,
      can_review: c.can_review === true, reviewed_by: text(c.reviewed_by), review_version: text(c.review_version)
    })) : [];
    const previousArchive = state.library.selected?.id;
    const previousView = currentView();
    const library = readLibrary(snapshot.library);
    if (savingDraft && !library.busy && (!library.can_save || library.message)) {
      if (!library.can_save && library.show) {
        dom.librarySearch.value = '';
        focusedSessionId = library.sessions[0]?.id || '';
      }
      savingDraft = false;
    }
    if (!library.can_save && !active() && !captions.length) dom.titleInput.value = '';
    const wasMissing = modelsMissing();
    state = {
      chrome: snapshot.chrome, chromeShare: snapshot.chrome_share,
      captionTarget: snapshot.caption_target || snapshot.language?.target || 'ko',
      language: snapshot.language, bilingual: snapshot.language?.bilingual === true,
      phase: snapshot.phase, status: uiText(text(snapshot.status)), notice_message: uiText(text(snapshot.notice_message)), speaker_notice: uiText(text(snapshot.speaker_notice)),
      action: ['permissions', 'microphone_permissions', 'models', 'lag', 'retry_translation'].includes(snapshot.action) ? snapshot.action : '',
      elapsed_ms: finiteMs(snapshot.elapsed_ms), models: readModels(snapshot.models, snapshot.translations),
      ptt: snapshot.ptt && typeof snapshot.ptt.key === 'string' ? snapshot.ptt : null,
      speechService: Array.isArray(snapshot.translations?.items) &&
        snapshot.translations.items.find(item => isSpeechService(item) && item.id === snapshot.translations.selected),
      translations: Array.isArray(snapshot.translations?.items) ? snapshot.translations : null,
      inputs, captions, history, library
    };
    receiveTerms(snapshot.vocabulary);
    updateTermSupport();
    const changedScope = previousArchive !== library.selected?.id || (currentView() === 'library') !== (previousView === 'library');
    if (changedScope || state.models.job?.stage === 'error' && !dismissedError) {
      if (changedScope || state.models.job?.id !== 'speaker') browsing = '';
      warningId = '';
    }
    const lostAudio = !player.hidden && !hasRecording(library.audio);
    if (changedScope || previousView !== currentView() || lostAudio) {
      clearTimeout(pendingListen);
      localPosition = null; seeking = false; followedId = singleId = '';
      followButton.setAttribute('aria-pressed', 'true');
      audioSource.value = '3'; $('audio-mode').value = 'all';
      for (const node of nodes.values()) setCaptionPlayback(node, false);
    }
    if (changedScope) {
      // Caption IDs belong to one session. Clear retained text and revision highlights before displaying another.
      stopBottom();
      for (const node of nodes.values()) clearCaptionHighlight(node);
      nodes.clear(); dom.list.replaceChildren();
      clearTimeout(historyRequestTimer); historyRequestTimer = null; historyRequest = '';
      followLatest = !library.selected;
      dom.scroll.scrollTop = 0; writtenScrollTop = dom.scroll.scrollTop;
    }
    const resumedLatest = historyRequest === 'show_latest_captions' && history.newer_count === 0;
    if (!library.selected && state.phase === 'idle' && captions.length === 0) { stopBottom(); followLatest = true; dom.jump.hidden = true; }
    else if (resumedLatest) followLatest = true;
    else if (history.newer_count > 0) pauseFollow(false);
    pendingModel = false;
    finishSwitch(state.models);
    nativeReady = true; elapsedAnchor = performance.now(); render();
    if (currentView() === 'translation' && !active()) {
      if (previousView === 'library') awaitingModels = true;
      if (awaitingModels && !state.models.scanning) {
        awaitingModels = false;
        if (modelsMissing() && !modalOpen()) openModelSettings('', '', false);
      }
      if (wasMissing && !state.models.job?.speaker_error && state.models.job?.action !== 'download' && !modelsMissing() && !jobBusy() && state.models.job?.stage !== 'error') {
        if (dom.models.open && cleanup.hidden && !removalDialog.open &&
            state.models.job?.action !== 'remove_components') dom.models.close();
        if (!modalOpen()) (noInputs() ? dom.systemInput : dom.record).focus({ preventScroll: true });
      }
    }
    // Replacing a historical page can queue a scroll event before the next frame.
    // Land an explicit resume now so that event cannot be mistaken for a fresh user pause.
    if (resumedLatest) { stopBottom(); bottomImmediate = true; settleBottom(performance.now()); }
    if (historyRequest) { clearTimeout(historyRequestTimer); historyRequestTimer = null; historyRequest = ''; renderHistory(); }
    if (prepareAfterDiscard && library.show && !library.can_save && !library.busy) {
      prepareAfterDiscard = false; post('prepare_session');
    }
  };
  function toggleRecording() {
    if (dom.record.disabled || currentView() !== 'translation') return;
    if (!active() && (state.models.installing || modelsMissing())) {
      openModelSettings();
      return;
    }
    const type = active() ? 'stop' : 'start';
    if (!post(type)) return;
    if (type === 'start') {
      for (const input of Object.values(state.inputs)) { if (input.enabled) { input.state = 'starting'; input.signal = 'waiting'; } }
      state.phase = 'starting';
      state.status = state.speechService ? uiText('Codex Live에 연결하는 중입니다.') : uiText('오디오 입력과 음성 인식 모델을 준비하는 중…');
      state.action = '';
      elapsedAnchor = performance.now();
      render();
    } else {
      // The native process owns completion. Keep the stop control available until its snapshot arrives.
      dom.status.textContent = uiText('오디오 입력을 중지하고 마지막 문장을 번역하는 중…');
    }
  }
  dom.record.addEventListener('click', toggleRecording);
  function requestDiscard(intent) {
    if (dom.discardDialog.open || state.library.busy) return;
    const hasText = intent === 'recovery' || state.library.audio.enabled || state.library.audio.bytes || state.library.can_save || state.captions.some((caption) => caption.english || caption.korean) || state.history.older_count || state.history.newer_count;
    if (!hasText) { post(intent === 'new' ? 'prepare_session' : 'cancel_to_home'); return; }
    discardIntent = intent;
    setText(dom.discardTitle, intent === 'new' ? uiText('현재 번역을 닫고 새 번역을 시작할까요?') : uiText('저장하지 않고 닫을까요?'));
    setText(dom.discardHelp, state.library.audio.enabled || state.library.audio.bytes ? uiText('현재 자막과 녹음이 삭제됩니다.') : uiText('현재 자막은 번역 기록에 저장되지 않습니다.'));
    setText(dom.confirmDiscard, intent === 'new' ? uiText('닫고 새 번역 시작') : uiText('저장하지 않고 닫기'));
    if (intent === 'recovery') {
      setText(dom.discardTitle, uiText('저장하지 못한 녹음을 버릴까요?'));
      setText(dom.discardHelp, uiText('버린 녹음은 복구할 수 없습니다.'));
      setText(dom.confirmDiscard, uiText('녹음 버리기'));
    }
    dom.discardDialog.showModal();
    $('keep-draft').focus();
  }
  function prepareSession() {
    if (currentView() !== 'library' || state.library.busy) return;
    if (state.library.can_save) requestDiscard('new');
    else post('prepare_session');
  }
  function saveSession() {
    if (dom.review.hidden || !state.library.can_save || dom.save.disabled) return;
    savingDraft = true;
    dom.save.disabled = dom.discardReview.disabled = true;
    if (!post('save_session', { title: dom.titleInput.value.trim() })) {
      savingDraft = false; dom.save.disabled = dom.discardReview.disabled = false;
    }
  }
  dom.discardReview.addEventListener('click', () => requestDiscard('home'));
  dom.newSession.addEventListener('click', prepareSession);
  dom.firstSession.addEventListener('click', prepareSession);
  dom.back.addEventListener('click', () => { if (!active()) post('open_library'); });
  dom.reveal.addEventListener('click', () => { if (currentView() === 'archive' && !state.library.busy) post('reveal_session'); });
  function confirmSessionTrash(session, onlyAudio = false) {
    if (!session || state.library.busy || modalOpen()) return;
    trashSessionId = session.id;
    audioOnly = onlyAudio;
    setText($('trash-title'), onlyAudio ? uiText('녹음만 삭제할까요?') : uiText('번역 기록을 삭제할까요?'));
    setText($('trash-help'), onlyAudio ? uiText('녹음만 휴지통으로 옮깁니다. 자막은 유지됩니다.')
      : session.audio_bytes ? uiText('자막과 녹음을 포함한 기록 폴더 전체가 휴지통으로 이동합니다.') : uiText('자막과 이 기록 폴더에 저장된 파일이 휴지통으로 이동합니다.'));
    setText(dom.trashTarget, session.title);
    dom.trashDialog.showModal();
    $('keep-session').focus();
  }
  $('trash-audio').addEventListener('click', () => confirmSessionTrash(state.library.selected, true));
  dom.trash.addEventListener('click', () => confirmSessionTrash(state.library.selected));
  $('keep-session').addEventListener('click', () => dom.trashDialog.close());
  dom.confirmTrash.addEventListener('click', () => {
    const id = trashSessionId;
    dom.trashDialog.close();
    if (audioOnly) {
      if (id && id === state.library.selected?.id) post('trash_audio');
    } else if (id) post('trash_session', { id });
  });
  dom.trashDialog.addEventListener('close', () => { if (!dom.trashDialog.open) trashSessionId = ''; });
  dom.librarySearch.addEventListener('input', renderLibraryRows);
  $('clear-library-search').addEventListener('click', () => {
    dom.librarySearch.value = ''; renderLibraryRows(); dom.librarySearch.focus();
  });
  dom.libraryList.addEventListener('click', (event) => {
    const trash = event.target.closest('button[data-trash-session-id]');
    if (trash) {
      confirmSessionTrash(state.library.sessions.find((session) => session.id === trash.dataset.trashSessionId));
      return;
    }
    const row = event.target.closest('button[data-session-id]');
    if (!row || state.library.busy || state.library.can_save) return;
    focusedSessionId = row.dataset.sessionId;
    post('open_session', { id: focusedSessionId });
  });
  dom.review.addEventListener('submit', (event) => { event.preventDefault(); saveSession(); });
  $('keep-draft').addEventListener('click', () => dom.discardDialog.close());
  dom.confirmDiscard.addEventListener('click', () => {
    if (discardIntent === 'recovery') {
      dom.discardDialog.close();
      post('recover_audio', { discard: true });
      return;
    }
    const startNew = discardIntent === 'new';
    dom.discardDialog.close();
    prepareAfterDiscard = startNew;
    if (!post('cancel_to_home')) prepareAfterDiscard = false;
  });
  dom.discardDialog.addEventListener('close', () => { discardIntent = ''; });
  // Input toggles stay available while native work is pending; snapshots own their pressed state.
  dom.systemInput.addEventListener('click', () => post('toggle_system'));
  function openModelSettings(preferred, mode, explicit = true) {
    if (modalOpen()) return;
    awaitingModels = false;
    const models = state.models;
    // A test may finish while the picker is closed. Return once to the
    // requested pair, even when the hardware recommendation is unchanged.
    const resume = !preferred && reviewOnOpen && profileById(reviewOnOpen) &&
      (pendingModel || !models.job?.id || models.job.id === reviewOnOpen);
    browsing = preferred || (resume && reviewOnOpen) || (models.retest_required && models.active) || '';
    reviewOnOpen = '';
    if (!browsing && !mode && modelsMissing() && !models.active && !models.recommended) {
      // Resume an explicit first download without replacing the hardware pick with an unrelated pair.
      const { job } = models;
      const downloaded = readyForTest(job) ? job.id : '';
      const choices = models.memory_saver ? [downloaded] : [job?.id, models.previous, ...models.profiles.map(p => p.id)];
      browsing = choices
        .find(id => {
          const p = profileById(id);
          return id !== 'speaker' && p?.installed && (id === downloaded ? eligible(p) : suggestible(p));
        }) || '';
    }
    const direct = browsing && !models.tiers.includes(browsing);
    modelMode = resume ? 'custom' : mode || (direct ? 'custom' : 'presets');
    warningId = pairNote = expandedProfile = removalNotice = pendingConsent = '';
    resetModelFilters();
    $('device-details').open = $('model-details').open = false;
    $('other-setups').open = $('storage-management').open = false;
    speakerChoice = null;
    renderModels(true);
    dom.models.showModal();
    dom.models.scrollTop = 0;
    if (explicit && models.can_refresh_catalog === true && !modelLocked() && !jobBusy()) post('refresh_model_catalog');
  }
  dom.settingsButton.addEventListener('click', () => {
    if (!modalOpen()) dom.settings.showModal();
  });
  dom.closeSettings.addEventListener('click', () => dom.settings.close());
  $('close-models').addEventListener('click', () => dom.models.close());
  for (const dialog of [dom.settings, dom.models, $('microphone-menu'), $('translation-menu')]) {
    dialog.addEventListener('click', event => {
      if (event.target !== dialog) return;
      const box = dialog.getBoundingClientRect();
      if (event.clientX < box.left || event.clientX > box.right || event.clientY < box.top || event.clientY > box.bottom) dialog.close();
    });
  }
  $('suggest-model').addEventListener('click', () => openModelSettings(state.models.recommended || state.models.trial));
  dom.models.addEventListener('close', () => {
    if (dom.models.open) return;
    if (switching) switching.dialog = false;
    if (!cleanup.hidden) toggleCleanup(false);
    requestedRemoval = null;
    const job = state.models.job;
    const testing = jobBusy() && ['trial', 'benchmark', 'download'].includes(job?.action);
    const pending = testing ? job.id : pendingModel && !switching && browsing;
    reviewOnOpen = pending && captionModels.requiresActivation(profileById(pending)) ? pending : '';
    warningId = browsing = '';
    if (currentView() === 'translation' && modelsMissing() && !modalOpen()) dom.record.focus({ preventScroll: true });
  });
  $('analyze-device').addEventListener('click', () => modelAction('analyze_device'));
  $('clear-performance').addEventListener('click', () => modelAction('clear_performance'));
  $('speaker-labels').addEventListener('change', e => {
    const input = e.target;
    if (!input.disabled && post('set_speaker_labels', { enabled: input.checked })) input.disabled = true;
    else input.checked = !input.checked;
  });
  $('install-speaker').addEventListener('click', () => {
    if (!$('install-speaker').disabled && !$('install-speaker').hidden) {
      modelAction(state.models.speaker_profile?.needs_retry ? 'verify_models' : 'install_models', 'speaker');
    }
  });
  $('theme').value = document.documentElement.dataset.theme;
  $('theme').addEventListener('change', event => {
    document.documentElement.dataset.theme = event.target.value;
    post('set_theme', { theme: event.target.value });
  });
  $('retry-input').addEventListener('click', event => {
    const button = event.currentTarget;
    if (!button.hidden) {
      settingsFailure = '';
      post(button.dataset.command);
    }
  });
  dom.settings.addEventListener('close', () => {
    $('recognition-language').open = false;
    settingsHelp.hidden = true;
  });
  soundButton.addEventListener('click', () => openAudioSettings(false));
  if (!linux) micButton.addEventListener('click', () => openAudioSettings(true));
  if (!desktop) $('refresh-status').addEventListener('click', () => post('refresh'));
  dom.recovery.addEventListener('click', () => {
    const action = recoveryAction();
    if (action === 'models' || action === 'lag') {
      openModelSettings(action === 'lag' ? state.models.recommended || state.models.trial : undefined);
      return;
    }
    if (action === 'permissions' || action === 'microphone_permissions') {
      openAudioSettings(action === 'microphone_permissions');
    } else post('refresh');
  });
  dom.older.addEventListener('click', () => { if (state.history.older_count) requestHistory('load_older_captions'); });
  dom.newer.addEventListener('click', () => { if (state.history.newer_count) requestHistory('load_newer_captions'); });
  dom.jump.addEventListener('click', () => {
    requestHistory('show_latest_captions');
    dom.scroll.focus({ preventScroll: true });
  });
  dom.scroll.addEventListener('scroll', () => {
    if (writtenScrollTop !== null && Math.abs(dom.scroll.scrollTop - writtenScrollTop) < 1) { writtenScrollTop = null; return; }
    writtenScrollTop = null;
    if (!player.hidden || currentView() === 'archive' || currentView() === 'library') return;
    if (followLatest && !nearBottom()) pauseFollow();
    else if (!followLatest && nearBottom() && !state.history.newer_count && (!window.getSelection() || window.getSelection().isCollapsed)) requestHistory('show_latest_captions');
    renderFollowState();
  }, { passive: true });
  dom.scroll.addEventListener('wheel', (event) => { if (event.deltaY) followAudio(false); if (event.deltaY < 0) pauseFollow(); }, { passive: true });
  // A character key can make a pointer-focused scroller match :focus-visible.
  // Remember how focus arrived, and opt back in on actual keyboard scrolling.
  dom.scroll.addEventListener('focus', () => {
    dom.scroll.classList.toggle('keyboard-focus', dom.scroll.matches(':focus-visible'));
  });
  dom.scroll.addEventListener('pointerdown', event => {
    dom.scroll.classList.remove('keyboard-focus');
    if (event.target === dom.scroll) followAudio(false);
  });
  dom.scroll.addEventListener('keydown', event => {
    if (event.target !== dom.scroll || !['ArrowDown', 'ArrowUp', 'PageDown', 'PageUp', 'Home', 'End', ' '].includes(event.key)) return;
    dom.scroll.classList.add('keyboard-focus');
    followAudio(false);
  });
  document.addEventListener('selectionchange', () => {
    const selection = window.getSelection();
    if (selection && !selection.isCollapsed && dom.list.contains(selection.anchorNode)) {
      pauseFollow();
      if (state.library.audio.playing) followAudio(false);
    }
  });
  dom.list.addEventListener('toggle', () => { if (followLatest) scheduleBottom(); }, true);
  document.addEventListener('keydown', (event) => {
    pointerPlayback = false;
    if (event.isComposing || modalOpen() || !languageMenu.hidden) return;
    const command = shortcuts.command(event);
    const view = currentView();
    if (command === 'Enter') {
      if (!dom.review.hidden) { event.preventDefault(); saveSession(); }
      else if (view === 'translation') {
        event.preventDefault();
        toggleRecording();
      }
    }
    if (command === 'N' && view === 'library') { event.preventDefault(); prepareSession(); }
    if (command === 'F' && view === 'library' && !dom.libraryBrowser.hidden) { event.preventDefault(); dom.librarySearch.focus(); dom.librarySearch.select(); }
    if ((command === '1' || command === '2') && view === 'translation') {
      event.preventDefault();
      if (speechLocked()) return;
      post(command === '1' ? 'toggle_system' : 'toggle_microphone');
    }
    if (command === ',') { event.preventDefault(); dom.settingsButton.click(); }
    if ((['PageUp', 'Home', 'ArrowUp'].includes(event.key) || (event.key === ' ' && event.shiftKey)) && dom.scroll.contains(document.activeElement)) pauseFollow();
  });
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) return;
    updateTimer();
    if (currentView() === 'library') renderLibraryRows();
  });
  window.addEventListener('resize', () => { if (followLatest) scheduleBottom(true); });
  registerCopy(document.body);
  render();
  observeTitleBar();
  post('ready');
})();
