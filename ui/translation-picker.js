'use strict';

// Keep the allowlist independent of the text-only CLI registry.
const speechServices = new Map([
  ['codex-live', { provider: 'codex', requirement: '유료 ChatGPT 계정 필요', client: 'Codex CLI' }]
]);
function isSpeechService(item) {
  return item?.kind === 'speech' && typeof item.name === 'string'
    && speechServices.has(item.id) && speechServices.get(item.id).provider === item.provider;
}

// Quick picks use the same inventory and actions as the full installer.
function createTranslationPicker({ $, dom, getState, post, setText, modalOpen, positionMenu,
  openModelSettings, componentOptions, modelAction, modelWave }) {
  const menu = $('translation-menu');
  const browse = $('translation-browse');
  const confirm = $('translation-confirm');
  const search = $('translation-query');
  const searchBox = $('translation-search');
  const groupPanel = $('component-list');
  const list = $('translation-items');
  const toolbar = $('translation-toolbar');
  const footer = $('translation-footer');
  const tabs = $('translation-tabs');
  const liveTab = $('captions-tab');
  const labsTab = $('labs-tab');
  const manage = $('manage-connections');
  const filters = $('translation-filters');
  const asr = $('view-asr');
  const mt = $('view-mt');
  const parts = { asr, mt };
  const pair = $('caption-pair');
  const pairHeading = pair.querySelector('.pair-heading');
  const providers = $('translation-providers');
  const providerActions = $('provider-actions');
  const providerRows = new Map();
  const refreshProviders = $('refresh-providers');
  const connectionHelp = $('labs-help').textContent;
  const localPrivacy = $('settings-intro').textContent;
  const effort = $('translation-effort');
  const modes = $('review-modes');
  const manual = $('manual-review');
  const auto = $('auto-review');
  const host = dom.modelsButton;
  const labels = { get local() { return uiText('이 기기'); }, codex: 'Codex', claude: 'Claude Code', antigravity: 'Antigravity' };
  const services = Object.keys(labels).filter(id => id !== 'local');
  // Installation hints are display-only. They must never become selectable
  // providers or authorize a connection via the desktop bridge.
  const effortNames = { get none() { return uiText('사용 안 함'); }, get minimal() { return uiText('최소'); }, get low() { return uiText('낮음'); }, get medium() { return uiText('보통'); }, get high() { return uiText('높음'); },
    get xhigh() { return uiText('매우 높음'); }, get max() { return uiText('최대'); }, get ultra() { return uiText('울트라'); } };
  const effortLabel = level => Object.hasOwn(effortNames, level) ? effortNames[level] : level || uiText('모델 기본값');
  const rememberedEffort = new Map();
  // Audio consent is separate from text models, approvals, pins and CLI discovery.
  const speechList = $('speech-services');
  const audioTab = $('labs-audio');
  const textTab = $('labs-text');
  const textPrivacy = $('labs-description').textContent;
  let speech = new Map();
  let audioPane = true;
  let choices = new Map();
  let components = new Map();
  let part = '';
  let pendingOption = '';
  let data = {};
  let current = null;
  let local = null;
  let reviewing = '';
  let available = false;
  let lastStatus;
  let listKey = '';
  let sourcesKey = '';
  let inLabs = false;
  let managing = false;
  let provider = '';
  const panes = new Map();
  let requestedSource = '';
  let connectionAttempt = null;
  let browseTop = 0;
  let returnToOptions = false;
  let restoringFocus = false;
  let configuring = '';
  let confirmationVersion;
  let automaticAvailable = false;
  const make = (tag, className, text) => {
    const el = document.createElement(tag);
    el.className = className;
    if (tag === 'button') el.type = 'button';
    if (text) el.textContent = text;
    return el;
  };
  const includes = (arr, id) => Array.isArray(arr) && arr.includes(id);
  const canScan = () => ['checking', 'ready'].includes(data.provider_scan);
  const speechMode = () => speech.has(current?.id);
  const hasLabs = () => speech.size > 0 || hasText();
  const hasText = () => getState().language?.target !== 'en'
    && (canScan() || services.some(id => includes(data.providers, id)));
  const external = item => !!item && item.provider !== 'local';
  const unavailable = item => external(item) && !speech.has(item.id) && !!data.provider_issues?.[item.provider];
  const direct = () => external(current) && data.automatic === true;
  const fallback = item => direct() && item.selected && item.command === 'select_translation';
  const modeLabel = () => speechMode() ? uiPhrase('음성 번역', 'Speech') : direct() ? uiText('자동 번역') : uiText('수동 재번역');
  const quickSwitch = item => external(item) && item.id !== current.id
    && includes(data.approved, item.provider) && !data.automatic;
  const title = item => [labels[item.provider], item.preset, item.name].filter(Boolean).join(' · ');
  const label = item => item.name.replace(' (별칭)', '');
  // Keep model size and quantization distinct even in the narrow title bar.
  const shortName = name => name.replace(/ Q4_K_M$/, ' Q4').replace(/ Q8_0$/, ' Q8');
  function headerName(item) {
    const short = shortName(item.name);
    const ambiguous = [...choices.values()].some(other => !external(other) && other.id !== item.id
      && shortName(other.name) === short);
    if (ambiguous) return item.name;
    return item.preset ? short.replace(/^Hy-MT3 /, '') : short;
  }
  const find = (selector, id) => [...menu.querySelectorAll(selector)].find(el => el.dataset.id === id);
  const locked = () => getState().library.selected || getState().phase === 'finishing' || getState().library.busy;
  const canAutomate = () => ['idle', 'starting', 'live'].includes(getState().phase);

  function canSelectSpeech() {
    return !locked() && !getState().library.can_save && !reviewing && !data.connecting
      && ['idle', 'error', 'stopped'].includes(getState().phase);
  }

  function speechRoute() {
    const language = getState().language;
    const target = language?.target === 'en' ? uiText('영어로 번역') : uiText('한국어로 번역');
    return language?.show_original ? target + uiPhrase(' · 원문 표시', ' · Show original') : target;
  }

  function renderSpeechConsent(item) {
    const { inputs, language, ptt } = getState();
    const system = !!inputs.system.enabled;
    const mic = !!inputs.microphone.enabled;
    const invalid = system === mic || (mic && ptt?.mode === 'hold');
    const target = language?.target === 'en' ? uiText('영어') : uiText('한국어');
    const service = speechServices.get(item.id);
    setText($('choice-title'), uiPhrase('실시간 음성 번역', 'Live audio translation'));
    setText($('speech-input-label'), invalid ? uiPhrase('음성 입력', 'Audio input')
      : system ? uiPhrase('시스템 소리만', 'System audio only') : uiPhrase('마이크만', 'Microphone only'));
    const alternative = $('speech-alternative');
    alternative.hidden = invalid;
    setText(alternative, invalid ? '' : system
      ? uiPhrase('(또는 마이크 소리만)', '(or microphone only)')
      : uiPhrase('(또는 시스템 소리만)', '(or system audio only)'));
    $('speech-input-icon').setAttribute('d', invalid ? 'M3 10v4m4-8v12m5-15v18m5-14v10m4-7v4'
      : system ? 'M11 4 5.5 9H2v6h3.5L11 20V4Zm4 4a6 6 0 0 1 0 8m3-11a10 10 0 0 1 0 14'
      : 'M9 6a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0zM5 11v1a7 7 0 0 0 14 0v-1m-7 8v3m-3 0h6');
    setText($('speech-provider'), item.name);
    setText($('speech-output'), target + (language?.show_original ? uiPhrase(' + 원문', ' + original') : ''));
    const note = $('speech-input-note');
    note.hidden = !invalid;
    setText(note, !invalid ? '' : system && mic
        ? uiPhrase('시스템 소리와 마이크 중 하나를 꺼 주세요.', 'Turn off either system audio or the microphone.')
        : !mic
          ? uiPhrase('시스템 소리와 마이크 중 하나만 켜세요.', 'Turn on either system audio or the microphone.')
          : uiPhrase('마이크 입력 방식을 ‘계속 켬’으로 변경하세요.', 'Set the microphone to “Always on” to start.'));
    setText($('speech-account'), uiText(service.requirement));
    setText($('speech-login'), uiPhrase(
      '번역을 시작할 때 {client} 로그인을 확인합니다. 요금제별 사용 한도가 적용됩니다.',
      'Sign in to {client} before starting. Your plan’s usage limits apply.',
      { client: service.client }));
  }

  function renderSpeech() {
    const rows = [...speech.values()].map(item => {
      const button = make('button', 'provider-row speech-service');
      button.dataset.id = item.id;
      button.disabled = !canSelectSpeech() || item.id === current.id;
      button.setAttribute('aria-current', String(item.id === current.id));
      const icon = make('span', 'provider-icon');
      icon.append(liveTab.querySelector('svg').cloneNode(true));
      const copy = make('span', 'provider-copy');
      copy.append(make('span', 'provider-name', item.name), make('small', '', speechRoute()));
      button.append(icon, copy, make('span', 'speech-action', item.id === current.id
        ? uiPhrase('선택됨', 'Selected') : uiPhrase('설정…', 'Set up…')));
      button.addEventListener('click', () => {
        if (menu.open && !speechList.hidden && !configuring && canSelectSpeech()) configure(speech.get(item.id));
      });
      return button;
    });
    speechList.replaceChildren(...rows);
  }

  function componentMap() {
    return new Map(componentOptions(part, choices).map(item => [item.id, item]));
  }

  function togglePart(next) {
    if (inLabs || configuring || !menu.open) return;
    const target = parts[next];
    part = next === part ? '' : next;
    search.value = '';
    renderBrowser();
    menu.scrollTop = 0;
    restoreFocus(target);
  }

  function firstControl() {
    if (!speechList.hidden) return speechList.querySelector('button:enabled') || (external(current) ? $('stop-review') : labsTab);
    if (!providers.hidden) return providerActions.querySelector('button:not([hidden]):enabled')
      || (!refreshProviders.hidden && !refreshProviders.disabled ? refreshProviders : labsTab);
    if (!searchBox.hidden) return search;
    if (inLabs && !manage.hidden) return manage;
    return inLabs ? labsTab : parts[part] || asr;
  }

  const riskLabel = (warning, profile, load) => profile?.content_warning ? uiText('내용 확인') :
    load?.label || (warning ? uiText('지연 주의') : '');

  function renderPair() {
    const { models } = getState();
    const profile = models.profiles.find(p => p.id === models.current);
    const tier = Math.max(0, models.tiers.indexOf(models.current));
    const wave = $('pair-wave');
    if (wave.dataset.tier !== String(tier)) {
      wave.replaceChildren(modelWave(tier));
      wave.dataset.tier = String(tier);
    }
    setText(pairHeading.querySelector('.pair-current'), direct() ? uiText('이 기기의 구성') : uiText('현재 구성'));
    setText(mt.querySelector('.pair-label'), direct() ? uiText('기기 번역') : uiText('한국어 번역'));
    setText($('pair-name'), local.preset || uiText('직접 선택'));
    setText($('pair-access'), captionModels.accessLabel(profile));
    const status = $('pair-status');
    const recommended = models.current && models.current === models.recommended;
    const load = captionModels.loadStatus(models, profile);
    const risk = riskLabel(local.warning, profile, load);
    $('pair-recommended').hidden = !recommended;
    status.hidden = !risk;
    status.title = (profile?.content_warning && profile.suitability_reason) || load?.message || local.warning || '';
    setText(status, risk);
    mt.dataset.id = local.id;
    setText($('current-asr'), profile?.asr || uiText('직접 선택'));
    setText($('current-mt'), label(local));
    for (const [id, button] of Object.entries(parts)) {
      const name = button.querySelector('.pair-label').textContent;
      button.setAttribute('aria-expanded', String(id === part));
      button.title = name + uiText(' 모델 변경 · ') + $('current-' + id).textContent;
      button.setAttribute('aria-label', button.title);
    }
  }

  // A provider's default may favor speed. Start at medium when available,
  // without overriding an explicit choice or inventing an unsupported level.
  function preferredEffort(item) {
    const previous = item.id === current.id ? data.effort : rememberedEffort.get(item.id);
    return [previous, 'medium', item.default_effort].find(level => item.efforts.includes(level))
      || item.efforts[0] || '';
  }

  function renderEffort(item) {
    const options = item.efforts.map(level => new Option(effortLabel(level), level));
    if (!options.length) options.push(new Option(effortLabel(''), ''));
    if (item.has_persistent) {
      const unavailable = new Option(uiText('장기 실행 (자막 미지원)'), 'persistent');
      unavailable.disabled = true;
      options.push(unavailable);
    }
    effort.replaceChildren(...options);
    effort.value = preferredEffort(item);
    effort.disabled = options.length === 1;
  }

  // Native scrolling is shared by the whole menu. Account for both sticky
  // edges when moving with the keyboard, but never chase focus on a status update.
  function revealChoice(button) {
    const bounds = button.getBoundingClientRect();
    const top = toolbar.getBoundingClientRect().bottom;
    const bottom = footer.getBoundingClientRect().top;
    if (bounds.top < top) menu.scrollTop += bounds.top - top;
    else if (bounds.bottom > bottom) menu.scrollTop += bounds.bottom - bottom;
  }

  function updateScrollEdges() {
    if (!menu.open) return;
    const remaining = menu.scrollHeight - menu.clientHeight - menu.scrollTop;
    menu.classList.toggle('more-above', !configuring && menu.scrollTop > 1);
    menu.classList.toggle('more-below', !configuring && remaining > 1);
  }

  function restoreFocus(button) {
    restoringFocus = true;
    button.focus({ preventScroll: true });
    restoringFocus = false;
  }

  function apply(item, confirmed, level = '', automatic = false) {
    if (!item || unavailable(item) || locked() || !menu.open) return;
    const fields = { id: item.id, confirmed };
    if (confirmed && item.provider === 'local' && item.warning_token) fields.warning_token = item.warning_token;
    if (external(item)) {
      if (confirmed && confirmationVersion !== data.consent_version) return;
      if (item.efforts.length ? !item.efforts.includes(level) : level !== '') return;
      if (automatic && (!confirmed || !canAutomate())) return;
      Object.assign(fields, { effort: level, automatic, consent_version: data.consent_version });
    }
    if (post('select_translation', fields)) {
      if (level) rememberedEffort.set(item.id, level);
      menu.close();
    }
  }

  function reviewAction(provider, pending = false, done = false) {
    const service = provider === 'claude' ? 'Claude' : labels[provider];
    if (pending) return uiPhrase('{service}로 재번역 중…', 'Retranslating with {service}…', { service });
    if (done) return uiPhrase('{service}로 재번역 완료', 'Retranslated with {service}', { service });
    return uiPhrase('{service}로 다시 번역', 'Retranslate with {service}', { service });
  }

  function updateConsent() {
    const item = choices.get(configuring);
    if (!item) return;
    const provider = labels[item.provider];
    setText($('external-scope'), auto.checked
      ? uiText('다음 문장부터 영어 원문을 ') + provider + uiText('에 보내 한국어로 번역합니다. 응답을 기다리는 동안에는 이 기기에서 번역합니다.')
      : uiPhrase('‘{action}’을 누르면 해당 문장의 영어 원문만 {provider}에 보냅니다.',
          'Choose “{action}” to send only that caption’s English text to {provider}.',
          { action: reviewAction(item.provider), provider }));
    const limit = $('automatic-limit');
    limit.hidden = !auto.checked || !Number.isInteger(data.live_timeout_s);
    if (!limit.hidden) setText(limit, uiPhrase(
      '{time} 안에 응답이 없으면 기기 번역으로 전환합니다.',
      'If there’s no response within {time}, CueThread switches to on-device translation.',
      { time: uiCount(data.live_timeout_s, '{n}초', 'second', 'seconds') }));
    setText($('confirm-translation'), auto.checked ? uiText('자동 번역 켜기') : uiText('선택한 문장만 허용'));
  }

  function showActiveService() {
    const outside = external(current);
    const automatic = direct();
    // Choosing a new model does not revoke an existing automatic grant.
    // Keep its destination and stop control visible until the host switches.
    $('labs-overview').hidden = configuring ? !automatic : !inLabs;
    $('labs-active').hidden = !outside;
    const name = outside ? [labels[current.provider], label(current)].join(' · ') : '';
    const full = speechMode() ? current.name : outside ? name + ' · ' + effortLabel(data.effort) : '';
    setText($('labs-model'), configuring && automatic && !speechMode() ? uiText('자동 전송 중 · ') + name : full);
    $('labs-model').title = full;
  }

  function configure(item, options = false) {
    browseTop = menu.scrollTop;
    returnToOptions = options;
    requestedSource = '';
    configuring = item.id;
    sourcesKey = '';
    confirmationVersion = data.consent_version;
    browse.hidden = true;
    confirm.hidden = false;
    tabs.hidden = true;
    $('translation-heading').hidden = true;
    $('back-to-choices').hidden = false;
    setText($('choice-title'), external(item) ? labels[item.provider] + ' · ' + label(item) : title(item));
    $('local-caution').hidden = external(item);
    const audio = speech.has(item.id);
    $('speech-options').hidden = !audio;
    $('external-options').hidden = audio || !external(item);
    manual.checked = true;
    $('review-details').open = false;
    showActiveService();
    menu.scrollTop = 0;
    $('back-to-choices').focus();
    if (audio) {
      $('speech-details').open = false;
      renderSpeechConsent(item);
      return;
    }
    if (!external(item)) {
      pendingOption = JSON.stringify(item);
      setText($('choice-title'), item.name);
      setText($('local-warning'), item.confirm);
      $('local-warning').classList.toggle('warning', !!item.warning);
      setText($('confirm-local'), item.action);
      return;
    }
    setText($('external-account'), uiText('이 기기에서 로그인한 ') + labels[item.provider] + uiText(' 계정의 사용 한도가 적용됩니다.')
      + (item.provider === 'claude' ? uiText(' 모델과 추론 수준은 계정 설정에 따라 달라질 수 있습니다.') : ''));
    renderEffort(item);
    const selected = item.id === current.id;
    automaticAvailable = canAutomate();
    modes.hidden = auto.disabled = !automaticAvailable;
    if (automaticAvailable && selected && data.automatic) auto.checked = true;
    updateConsent();
  }

  function chooseComponent(option, confirmed = false) {
    if (!option || locked() || !menu.open || inLabs) return;
    const fresh = componentMap().get(option.id);
    if (!fresh || fresh.blocked || JSON.stringify(fresh) !== JSON.stringify(option)) return;
    if (fallback(fresh)) { apply(choices.get(fresh.id), false); return; }
    if (fresh.selected) { togglePart(part); return; }
    if (fresh.confirm && !confirmed) { configure(fresh); return; }
    if (fresh.command === 'select_translation') apply(choices.get(fresh.id), confirmed);
    else {
      menu.close();
      if (fresh.command === 'review_profile') openModelSettings(fresh.profile, 'custom');
      else modelAction(fresh.command, fresh.profile, undefined, confirmed);
    }
  }

  function choose(item) {
    if (!item || locked()) return;
    if (!external(item)) chooseComponent(item);
    else if (quickSwitch(item)) apply(item, false, preferredEffort(item));
    else configure(item);
  }

  function row(item, favorite, sharedWarning) {
    const line = make('div', 'choice-row');
    const button = make('button', 'translation-choice');
    button.dataset.id = item.id;
    button.disabled = !!locked() || !!item.blocked || unavailable(item);
    const backup = fallback(item);
    const selected = external(item) ? item.id === current.id : item.selected && !backup;
    button.setAttribute('aria-pressed', String(selected));
    const risk = riskLabel(item.warning, item, item.load);
    const detail = external(item) ? selected && effortLabel(data.effort)
      : backup ? uiText('기기 번역으로 전환') : item.detail;
    button.setAttribute('aria-label', [title(item), item.access, detail, risk].filter(Boolean).join(' · '));
    button.title = [title(item), item.access, item.warning].filter(Boolean).join(' · ');
    const copy = make('span', 'choice-copy');
    copy.append(make('span', 'choice-name', label(item)));
    const caution = risk && !item.blocked && !selected && !sharedWarning;
    // A model outside the presets is its own configuration. Do not repeat its name.
    const preset = item.access || (item.preset === item.name ? '' : item.preset);
    if (preset || caution) {
      const note = make('small', 'choice-preset', preset);
      if (caution) note.append(make('span', 'choice-risk', (preset ? ' · ' : '') + risk));
      copy.append(note);
    }
    button.append(copy);
    if (detail) button.append(make('small', 'choice-detail', detail));
    line.append(button);
    if (!choices.has(item.id)) return line;
    const star = make('button', 'choice-star');
    star.innerHTML = '<svg width="16" height="16" viewBox="0 0 20 20" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" aria-hidden="true"><use href="#favorite-star"/></svg>';
    star.dataset.id = item.id;
    star.setAttribute('aria-pressed', String(favorite));
    star.title = favorite ? uiText('즐겨찾기 해제') : uiText('즐겨찾기에 추가');
    star.setAttribute('aria-label', label(item) + ' ' + star.title);
    // A first selection already opens settings. Only a one-click switch
    // needs an alternative route for picking a different reasoning level.
    if (quickSwitch(item) && !unavailable(item)) {
      const options = make('button', 'choice-options', effortLabel(preferredEffort(item)));
      options.dataset.id = item.id;
      options.title = uiText('추론 수준 및 번역 방식 변경');
      options.setAttribute('aria-label', [label(item), options.textContent, options.title].join(' · '));
      options.disabled = !!locked();
      line.append(options);
    }
    line.append(star);
    return line;
  }

  function rememberPane() {
    if (managing) return;
    panes.set(inLabs ? labsTab : liveTab, { query: search.value, top: menu.scrollTop });
  }

  function restorePane() {
    const saved = panes.get(inLabs ? labsTab : liveTab);
    search.value = saved?.query || '';
    renderBrowser();
    menu.scrollTop = saved?.top || 0;
  }

  function selectTab(tab) {
    if ((tab === labsTab) === inLabs || tabs.hidden) return;
    rememberPane();
    inLabs = tab === labsTab;
    managing = false;
    requestedSource = '';
    restorePane();
    restoreFocus(tab);
  }

  function toggleConnections() {
    if (managing) {
      managing = false;
      requestedSource = '';
      restorePane();
    } else {
      rememberPane();
      managing = true;
      renderBrowser();
      menu.scrollTop = 0;
    }
    restoreFocus(manage);
  }

  // A successful WebKit post only means the message left the web view.
  // Show feedback synchronously, until the host acknowledges this action.
  // The CLI's own login and model timeouts start on the host.
  function requestConnection(id, enabled) {
    const attempt = { id, enabled, previous: data.connection_error?.attempt, error: '', timer: 0 };
    clearTimeout(connectionAttempt?.timer);
    connectionAttempt = attempt;
    requestedSource = enabled ? id : '';
    const fail = message => {
      if (connectionAttempt !== attempt) return;
      attempt.error = message;
      requestedSource = '';
      if (menu.open && !configuring) renderBrowser();
    };
    attempt.timer = setTimeout(() => fail(uiText('앱에서 응답이 없습니다. 다시 시도해 주세요.')), 5000);
    renderBrowser();
    if (!post('connect_translation', { provider: id, enabled })) {
      clearTimeout(attempt.timer);
      fail(uiText('요청을 보내지 못했습니다. 앱을 다시 열어 주세요.'));
    }
  }

  function acknowledgeConnection() {
    if (!connectionAttempt) return;
    const { id, enabled, previous, timer } = connectionAttempt;
    const linked = [...choices.values()].some(item => item.provider === id);
    if (linked === enabled || !includes(data.providers, id) || data.connecting === id
        || (data.provider_scan === 'checking' && connectionAttempt.error)
        || (data.connection_error?.provider === id && previous !== data.connection_error.attempt)) {
      clearTimeout(timer);
      connectionAttempt = null;
    }
  }

  function renderProviders(counts) {
    const checking = data.provider_scan === 'checking';
    const sending = connectionAttempt && !connectionAttempt.error;
    const busy = checking || !!(sending || data.connecting || reviewing);
    let missing = false;
    let help = '';
    for (const [id, { entry, button, count, ready, status, error }] of providerRows) {
      const linked = counts[id] > 0;
      const found = includes(data.providers, id);
      const issue = data.provider_issues?.[id];
      const attempt = connectionAttempt?.id === id ? connectionAttempt : null;
      const pending = data.connecting === id || (!!attempt && !attempt.error);
      // Keep names in a stable order. Only a verified installation
      // gets a connect action, and an existing link can always be revoked.
      button.hidden = !linked && (checking || !found || !!issue);
      button.disabled = button.hidden || pending || (!linked && busy);
      button.setAttribute('aria-busy', String(pending));
      const failure = attempt ? attempt.error : !linked && data.connection_error?.provider === id
        ? data.connection_error.message : '';
      const failed = !button.hidden && !pending && !!failure;
      status.hidden = !failed && !button.hidden && !issue;
      status.classList.toggle('failed', failed);
      setText(status, failed ? (linked ? uiText('해제 실패') : uiText('연결 실패'))
        : checking ? uiText('확인 중…') : issue === 'invalid' ? uiText('서명 확인 불가')
        : issue === 'failed' ? uiText('확인 실패') : uiText('찾지 못함'));
      error.hidden = !failed;
      setText(error, failed ? uiText(failure) : '');
      if (failed) button.setAttribute('aria-describedby', error.id);
      else if (linked && issue) button.setAttribute('aria-describedby', status.id);
      else if (linked || button.hidden) button.removeAttribute('aria-describedby');
      else button.setAttribute('aria-describedby', 'labs-help');
      count.hidden = !linked || !!issue || failed;
      setText(count, count.hidden ? '' : uiText('연결됨') + ' · ' + uiCount(counts[id], '모델 {n}개', 'model', 'models'));
      // A verified CLI that is not linked yet says so beside its connect action.
      ready.hidden = linked || !status.hidden;
      entry.dataset.state = failed ? 'failed' : pending ? 'pending' : !status.hidden ? (checking ? 'checking' : 'issue')
        : linked ? 'linked' : 'ready';
      const action = pending ? (linked ? uiText('해제 중…') : uiText('연결 중…'))
        : linked ? uiText('연결 해제') : failed ? uiText('다시 연결') : uiText('연결');
      setText(button, action);
      button.classList.toggle('linked', linked);
      button.setAttribute('aria-label', labels[id] + ' ' + action);
      if ((!found && !issue) || issue === 'missing') missing = true;
      if (found && !linked && !issue) help = uiText(connectionHelp);
    }
    refreshProviders.hidden = !canScan();
    refreshProviders.disabled = checking || !!data.connecting || !!sending;
    if (checking) help = uiText('설치된 CLI를 찾고 있습니다.');
    else if (reviewing) help = uiText('번역이 끝나면 새 CLI를 연결할 수 있습니다.');
    else if (!help && services.some(id => data.provider_issues?.[id] === 'invalid'))
      help = uiText('공식 CLI를 설치한 뒤 다시 찾아보세요.');
    else if (!help && services.some(id => data.provider_issues?.[id] === 'failed'))
      help = uiText('잠시 후 다시 찾아보세요.');
    else if (!help && missing) help = services.some(id => counts[id])
      ? uiText('새 CLI를 설치했다면 다시 찾아보세요.') : uiText('사용할 CLI를 설치한 뒤 다시 찾아보세요.');
    setText($('labs-help'), help);
    const paths = $('provider-paths');
    paths.hidden = checking || !missing || !canScan();
    if (paths.hidden) paths.open = false;
  }

  function renderSources(counts, connected, showLabs) {
    const outside = external(current);
    const key = JSON.stringify([document.documentElement.lang, inLabs, managing, provider, counts, part, components.size, data.providers, data.connecting,
      data.provider_scan, data.provider_issues, data.connection_error, !!reviewing,
      connectionAttempt?.id, connectionAttempt?.error,
      data.selected, current.name, data.automatic, data.effort, audioPane, [...speech.values()], speechRoute(), canSelectSpeech()]);
    if (sourcesKey === key) return;
    sourcesKey = key;
    $('back-to-choices').hidden = true;
    tabs.hidden = !showLabs;
    $('translation-heading').hidden = showLabs;
    setText($('translation-heading'), uiText('실시간 자막'));
    const selectedTab = inLabs ? labsTab : liveTab;
    for (const tab of [liveTab, labsTab]) {
      tab.setAttribute('aria-selected', String(tab === selectedTab));
      tab.tabIndex = tab === selectedTab ? 0 : -1;
    }
    labsTab.classList.toggle('enabled', outside);
    labsTab.setAttribute('aria-label', unavailable(current) ? uiText('실험실 · 연결 확인 필요')
      : outside ? uiText('실험실 · ') + modeLabel() + uiText(' 사용 중') : uiText('실험실'));
    browse.setAttribute('role', showLabs ? 'tabpanel' : 'group');
    browse.setAttribute('aria-labelledby', showLabs ? selectedTab.id : 'translation-heading');
    $('model-destinations').hidden = inLabs;
    pair.hidden = inLabs;
    showActiveService();
    const audio = inLabs && audioPane && speech.size > 0;
    speechList.hidden = !audio;
    if (audio) renderSpeech();
    $('labs-inputs').hidden = !speech.size || !hasText();
    audioTab.setAttribute('aria-pressed', String(audio));
    textTab.setAttribute('aria-pressed', String(!audio));
    setText($('labs-title'), speech.size && hasText() ? uiPhrase('외부 서비스', 'External services')
      : audio ? uiText('음성 인식 및 번역') : uiText('외부 번역 모델'));
    $('labs-description').hidden = !audio && outside && !managing && !speechMode();
    setText($('labs-description'), audio ? uiPhrase('선택한 서비스에 이번 세션의 음성을 보냅니다.',
      'The selected service receives audio for one session.') : uiText(textPrivacy));
    $('labs-status').classList.toggle('enabled', outside);
    setText($('labs-status'), unavailable(current) ? uiText('연결 확인 필요') : outside ? modeLabel() : uiText('꺼짐'));
    manage.hidden = audio || !connected.length;
    manage.setAttribute('aria-expanded', String(managing));
    setText(manage, managing ? uiText('모델 목록') : uiText('연결 관리'));

    const showConnections = inLabs && !audio && (managing || !connected.length);
    providers.hidden = !showConnections;
    groupPanel.hidden = list.hidden = audio || showConnections || (inLabs ? !!data.provider_issues?.[provider] : !part);
    if (inLabs) {
      if (searchBox.parentElement !== toolbar) toolbar.append(searchBox);
      if (groupPanel.parentElement !== browse) footer.before(groupPanel);
    } else if (part) {
      if (groupPanel.previousElementSibling !== parts[part]) parts[part].after(groupPanel);
      if (searchBox.parentElement !== pairHeading) pairHeading.append(searchBox);
    }
    searchBox.hidden = groupPanel.hidden || (!inLabs && components.size < 3);
    $('pair-wave').hidden = !inLabs && !searchBox.hidden;
    const category = part === 'asr' ? uiText('음성 인식') : uiText('한국어 번역');
    search.placeholder = inLabs ? labels[provider] + uiText(' 모델 검색') : uiText('모델 검색');
    search.setAttribute('aria-label', inLabs ? search.placeholder : category + uiText(' 모델 검색'));
    list.setAttribute('aria-label', (inLabs ? labels[provider] : category) + uiText(' 모델 목록'));
    filters.hidden = !inLabs || audio || showConnections || connected.length < 2;
    for (const button of filters.children) {
      const id = button.dataset.provider;
      button.hidden = !counts[id];
      setText(button.lastElementChild, String(counts[id]));
      button.setAttribute('aria-label', labels[id] + ' ' + uiCount(counts[id], '모델 {n}개', 'model', 'models'));
      button.setAttribute('aria-pressed', String(id === provider));
    }
    renderProviders(counts);
  }

  function renderBrowser() {
    const counts = Object.fromEntries(Object.keys(labels).map(id => [id, 0]));
    for (const item of choices.values()) counts[item.provider]++;
    const showLabs = hasLabs();
    if (!hasText()) audioPane = true;
    const connected = services.filter(id => counts[id]);
    if (!connected.length) managing = false;
    if (inLabs && !showLabs) {
      inLabs = false;
      search.value = requestedSource = '';
    }
    if (!inLabs) {
      renderPair();
      components = componentMap();
      if (components.size < 3) search.value = '';
    }
    // A connection may finish after the user leaves Labs or resumes a search.
    const showNewModels = inLabs && requestedSource && counts[requestedSource];
    if (showNewModels) {
      provider = requestedSource;
      requestedSource = search.value = '';
      managing = false;
      menu.scrollTop = 0;
    } else if (!counts[provider]) {
      if (provider) {
        panes.delete(labsTab);
        if (inLabs) search.value = '';
      }
      provider = external(current) && !speechMode() ? current.provider : connected[0] || '';
    }
    if (!connectionAttempt && !data.connecting
        && (data.connection_error || !includes(data.providers, requestedSource))) requestedSource = '';
    let help = '';
    if (locked()) help = uiText('번역을 시작하기 전에 변경하세요.');
    else if (inLabs && audioPane && speech.size) {
      if (!canSelectSpeech()) help = uiPhrase('새 세션을 시작하기 전에 선택하세요.', 'Choose a service before starting a new session.');
    }
    else if (inLabs && !managing && data.provider_issues?.[provider])
      help = uiText('CLI를 확인할 수 없습니다. 연결 관리에서 다시 찾아보세요.');
    else if (!inLabs && !part && speechMode()) help = uiPhrase(
      '현재 {service}에서 음성을 인식하고 번역합니다.', '{service} is selected for transcription and translation.', { service: current.name });
    else if (!inLabs && !part && direct()) help = uiPhrase(
      '{service}의 응답을 기다리는 동안 이 기기에서 번역합니다.',
      'New sentences are translated on this device while you wait for {service}.', { service: labels[current.provider] });
    else if (!inLabs && part) {
      if (part === 'asr' && ['live', 'starting'].includes(getState().phase))
        help = uiText('음성 인식은 번역을 중지한 뒤 바꿀 수 있습니다.');
      else if (external(current)) help = uiPhrase('모델을 바꾸면 {mode}이 꺼집니다.', 'Changing models turns off {mode}.', { mode: modeLabel() });
      else if (part === 'mt' && ['live', 'starting'].includes(getState().phase)) help = uiText('선택한 번역 모델은 다음 문장부터 적용됩니다.');
    }
    setText($('choice-help'), help);
    renderSources(counts, connected, showLabs);
    renderList();
    if (showNewModels) restoreFocus(firstControl());
  }

  function renderList() {
    // Preserve keyboard focus, scroll, and an unfinished search during live updates.
    const query = search.value.trim().toLocaleLowerCase();
    const source = inLabs ? provider : 'local';
    const inventory = inLabs ? choices : components;
    const key = JSON.stringify([document.documentElement.lang, source, query, list.hidden, part, inLabs ? data.items : [...components.values()],
      data.selected, data.local, data.effort, data.approved, data.automatic, data.provider_issues,
      data.favorites, data.recent, !!locked()]);
    if (key === listKey) return;
    listKey = key;
    const focused = document.activeElement;
    const previous = list.contains(focused) && focused.dataset.id;
    const previousClass = focused.className;
    const scrollTop = menu.scrollTop;
    const rendered = new Set();
    const rows = document.createDocumentFragment();
    // A load warning shared by every choice is already visible above the list.
    // Keep individual warnings in each accessible name and confirmation.
    const sharedWarning = !inLabs && !$('pair-status').hidden && [...inventory.values()].every(item =>
      !item.content_warning && item.load?.message && item.load.message === $('pair-status').title);
    const terms = captionModels.searchTerms(query);
    const matches = item => {
      if (list.hidden || item?.provider !== source) return false;
      if (inLabs) return [title(item), item.id].join(' ').toLocaleLowerCase().includes(query);
      return terms.every(term => captionModels.matchesTerm(item.keywords, term));
    };
    const group = (name, ids) => {
      let first = true;
      for (const id of ids) {
        const item = inventory.get(id);
        if (rendered.has(id) || !matches(item)) continue;
        if (first && name) rows.append(make('h3', 'choice-heading', name));
        first = false;
        rows.append(row(item, includes(data.favorites, id), sharedWarning));
        rendered.add(id);
      }
    };
    if (inLabs) group(uiText('현재 선택'), [current.id]);
    else group('', [...inventory.values()].filter(item => item.selected).map(item => item.id));
    group(inLabs ? uiText('즐겨찾기') : '', data.favorites || []);
    if (inLabs) group(uiText('최근 사용'), data.recent || []);
    group(inLabs && rendered.size ? uiText('다른 모델') : '', inventory.keys());
    list.replaceChildren(rows);
    $('translation-empty').hidden = list.hidden || !query || rendered.size > 0;
    if (previous && ['translation-choice','choice-star','choice-options'].includes(previousClass)) {
      const next = find('.' + previousClass, previous);
      restoreFocus(next && !next.disabled ? next : firstControl());
    }
    if (menu.scrollTop !== scrollTop) menu.scrollTop = scrollTop;
    if (previousClass === 'choice-star' && focused.dataset.followPin === 'true'
        && document.activeElement.dataset.id === previous) revealChoice(document.activeElement);
  }

  function back() {
    const prev = configuring;
    configuring = pendingOption = '';
    confirm.hidden = true;
    browse.hidden = false;
    renderBrowser();
    const focus = prev && find(speech.has(prev) ? '.speech-service' : returnToOptions ? '.choice-options' : '.translation-choice', prev);
    menu.scrollTop = browseTop;
    const target = focus && !focus.disabled ? focus : firstControl();
    restoreFocus(target);
    if (browse.contains(target)) revealChoice(target);
  }

  function render(status) {
    const state = getState();
    lastStatus = status;
    data = state.translations || {};
    speech = new Map((data.items || []).filter(isSpeechService).map(item => [item.id, item]));
    if (state.language?.target === 'en') {
      // A text provider can leave a notice even after it returns to local translation.
      data = { local: data.local, selected: speech.has(data.selected) ? data.selected : data.local,
        consent_version: data.consent_version, automatic: speech.has(data.selected), notice: data.local_notice,
        items: data.items?.filter(item => item.provider === 'local') };
    }
    choices = new Map((data.items || []).filter(item => item && item.kind !== 'speech' && typeof item.name === 'string'
      && typeof item.id === 'string' && Object.hasOwn(labels, item.provider)
      && (!external(item) || (includes(data.providers, item.provider)
        && Array.isArray(item.efforts)))).map(item => [item.id, {
          ...item, preset: uiText(item.preset), warning: uiText(item.warning), detail: uiText(item.detail)
        }]));
    current = speech.get(data.selected) || choices.get(data.selected);
    local = choices.get(data.local);
    acknowledgeConnection();
    reviewing = data.reviewing || '';
    // Download-only jobs stage files without changing the live inventory. The
    // host locks model selection during verification and full installations.
    const { models } = state;
    const transfer = !models.installing && !models.scanning && models.hy && models.qwen
      && models.job?.action === 'download' && ['downloading', 'paused'].includes(models.job.stage);
    available = !models.route_pending && !!current && local?.provider === 'local' && (status.kind === 'ready' || transfer);
    host.dataset.status = available ? 'ready' : status.kind;
    host.classList.toggle('background-transfer', available && transfer);
    setText($('model-transfer'), transfer ? status.title : '');
    host.setAttribute('aria-controls', available ? menu.id : dom.models.id);
    host.classList.toggle('has-model', available);
    const outside = external(current);
    const access = captionModels.accessLabel(models.profiles.find(p => p.id === models.current));
    host.classList.toggle('has-preset', available && !direct() && !!(access || local.preset));
    $('models-role').hidden = !available;
    if (available) {
      setText($('models-role'), speechMode() ? modeLabel() : direct() ? labels[current.provider] : access || local.preset || uiText('번역'));
      setText($('models-label'), direct() ? label(current) : headerName(local));
      const description = speechMode() ? current.name + ' · ' + speechRoute() : direct() ? uiText('자동 번역 · ') + title(current) + uiText(' · 기기 번역 · ') + title(local)
        : uiText('실시간 자막 · ') + title(local) + (outside ? uiText(' · 수동 재번역 · ') + title(current) : '');
      host.title = [description, !speechMode() && access, transfer && status.title].filter(Boolean).join(' · ');
      host.setAttribute('aria-label', host.title);
    } else {
      setText($('models-label'), status.label);
      host.title = status.title;
      host.setAttribute('aria-label', uiText('모델 선택 · ') + status.title);
    }
    setText($('settings-intro'), speech.size ? uiPhrase(
      '기본적으로 이 기기에서 처리합니다. 실험실에서는 허용한 텍스트 또는 이번 세션의 음성을 선택한 서비스에 보냅니다.',
      'Processing is on device by default. Labs shares approved text or one session of audio with the service you choose.') : hasLabs()
      ? uiText('음성은 이 기기에서만 처리합니다. 실험실에서는 허용한 영어 원문만 외부로 보냅니다.')
      : uiText(localPrivacy));
    const strip = $('translation-strip');
    const notice = uiText(data.notice || '');
    strip.hidden = !!state.library.selected || (!outside && !notice);
    const running = speechMode() && ['starting', 'live', 'finishing'].includes(state.phase);
    $('return-local').hidden = !outside || running;
    const stop = direct() ? uiText('기기 번역으로 전환') : uiText('재번역 끄기');
    setText($('return-local'), stop);
    setText($('stop-review'), stop);
    if (!strip.hidden) {
      // The header already names the service, so the byline repeats it only
      // when the model name does not carry it.
      const service = outside ? labels[current.provider] : '';
      const lost = unavailable(current);
      const named = outside && !lost && !direct();
      const name = speechMode() ? current.name : named ? label(current) : service;
      const mode = speechMode() ? (running ? uiPhrase('음성 공유', 'Audio sharing') : uiPhrase('한 세션', 'One session'))
        : lost || !outside ? '' : direct() ? uiText('자동 번역') : reviewing ? uiText('재번역 중…') : uiText('재번역');
      const meta = speechMode() ? [speechRoute()] : lost ? [uiText('CLI를 확인할 수 없습니다.')] : !outside ? []
        : [named && !name.includes(service.split(' ')[0]) && service, uiText('추론 ') + effortLabel(data.effort),
          !direct() && uiText('선택한 문장만'), data.skipped && uiCount(data.skipped, '기기 번역 {n}문장', 'sentence translated on device', 'sentences translated on device')].filter(Boolean);
      const warning = lost ? '' : notice;
      strip.dataset.mode = lost ? 'issue' : !outside ? 'notice' : direct() ? 'auto' : 'manual';
      strip.toggleAttribute('data-busy', named && !!reviewing);
      $('strip-main').hidden = !outside;
      setText($('strip-name'), name);
      setText($('strip-mode'), mode);
      setText($('strip-meta'), meta.join(' · '));
      setText($('strip-meta-gap'), meta.length ? ' · ' : '');
      $('strip-notice').hidden = !warning;
      setText($('strip-notice-gap'), outside && warning ? ' · ' : '');
      setText($('strip-notice-text'), warning);
    }
    if (!menu.open) return;
    const stale = configuring && (locked() || confirmationVersion !== data.consent_version
      || (!$('speech-options').hidden ? !speech.has(configuring) || !canSelectSpeech()
        : !pendingOption && automaticAvailable !== canAutomate()));
    if (!available || stale || running) {
      manual.checked = true;
      menu.close();
      return;
    }
    if (configuring && !$('speech-options').hidden) renderSpeechConsent(speech.get(configuring));
    if (configuring && $('speech-options').hidden) {
      const item = pendingOption ? componentMap().get(configuring) : choices.get(configuring);
      if (!item || unavailable(item) || (pendingOption && pendingOption !== JSON.stringify(item))
          || (external(item) && (item.efforts.length ? !item.efforts.includes(effort.value) : !!effort.value))) back();
      else showActiveService();
    }
    setText($('translation-feedback'), notice);
    if (!configuring) renderBrowser();
    positionMenu(menu, host, false);
  }

  function reviewButton(node, caption) {
    const { phase, library } = getState();
    const model = external(current) && current;
    const show = model && !unavailable(model) && !direct() && caption.can_review && caption.review_version
      && !library.show && !library.selected && ['live', 'stopped', 'error'].includes(phase);
    if (!show) {
      if (!node.reviewButton) return false;
      node.reviewButton.remove();
      node.reviewButton = null;
      return true;
    }
    const key = model.id + '/' + caption.review_version;
    const changed = node.reviewButton?.dataset.key !== key;
    if (changed) {
      node.reviewButton?.remove();
      const button = make('button', 'review-translation text-button');
      button.innerHTML = '<span class="review-mark" aria-hidden="true"><svg class="mark-refresh" width="14" height="14" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M16 10a6 6 0 1 1-1.8-4.3"/><path d="M16.2 3.2v3.6h-3.6"/></svg><svg class="mark-check" width="14" height="14" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m4.5 10.5 3.5 3.5 7.5-8"/></svg><i class="spinner"></i></span><span class="review-action"></span>';
      button.dataset.key = key;
      button.addEventListener('click', event => {
        event.stopPropagation();
        if (button.disabled || button !== node.reviewButton || model.id !== current?.id || direct() || reviewing || data.connecting) return;
        post('review_translation', { id: model.id, caption: caption.id, version: caption.review_version, confirmed: true });
      });
      node.english.parentNode.append(button);
      node.reviewButton = button;
    }
    const button = node.reviewButton;
    const pending = reviewing === caption.id;
    const done = caption.reviewed_by === model.id;
    const action = reviewAction(model.provider, pending, done);
    button.disabled = done || !!reviewing || !!data.connecting || !!getState().library.busy;
    button.dataset.state = pending ? 'pending' : done ? 'done' : 'ready';
    setText(button.lastElementChild, action);
    const name = label(model) + ' · ' + action;
    button.setAttribute('aria-label', name);
    button.title = done || pending ? name : title(model) + uiText('에 이 문장의 영어 원문을 보내 다시 번역');
    return changed;
  }

  refreshProviders.addEventListener('click', () => {
    if (!menu.open || providers.hidden || configuring || refreshProviders.hidden || refreshProviders.disabled) return;
    post('refresh_translation_providers');
  });

  for (const id of services) {
    const name = labels[id];
    const filter = make('button', 'choice-filter', name);
    filter.dataset.provider = id;
    filter.setAttribute('aria-controls', list.id);
    filter.append(make('span', 'filter-count'));
    filter.addEventListener('click', () => {
      provider = id;
      requestedSource = '';
      menu.scrollTop = 0;
      renderBrowser();
    });
    filters.append(filter);
    const entry = make('div', 'provider-entry');
    entry.setAttribute('role', 'listitem');
    const row = make('div', 'provider-row');
    row.dataset.id = id;
    const count = make('small', 'connection-count');
    const ready = make('small', 'connection-ready', uiText('설치됨'));
    const status = make('small', 'connection-status');
    status.id = id + '-connection-status';
    const button = make('button', 'connect-provider');
    button.dataset.id = id;
    const error = make('p', 'connection-error');
    error.id = id + '-connection-error';
    error.setAttribute('role', 'status');
    const icon = make('span', 'provider-icon');
    icon.setAttribute('aria-hidden', 'true');
    icon.innerHTML = '<svg width="16" height="16" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="2.5" y="4" width="15" height="12" rx="2.5"/><path d="m6 8 2.3 2L6 12m4.5 0H14"/></svg>';
    const copy = make('span', 'provider-copy');
    copy.append(make('span', 'provider-name', id === 'antigravity' ? 'Antigravity CLI' : name), count, ready, status);
    row.append(icon, copy, button);
    entry.append(row, error);
    providerRows.set(id, { entry, button, count, ready, status, error });
    button.addEventListener('click', () => {
      if (!menu.open || providers.hidden || button.hidden || button.disabled || configuring) return;
      const enabled = ![...choices.values()].some(item => item.provider === id);
      requestConnection(id, enabled);
    });
    providerActions.append(entry);
  }

  host.addEventListener('click', () => {
    if (modalOpen()) return;
    if (!available) { openModelSettings(); return; }
    configuring = pendingOption = listKey = sourcesKey = part = '';
    search.value = requestedSource = provider = '';
    inLabs = direct();
    audioPane = !external(current) || speechMode();
    managing = false;
    $('provider-paths').open = false;
    panes.clear();
    browse.hidden = false;
    confirm.hidden = true;
    menu.showModal();
    host.setAttribute('aria-expanded', 'true');
    render(lastStatus);
    menu.scrollTop = 0;
    // WebKit can draw a focus ring on the first button of a mouse-opened
    // dialog. Give initial focus to the heading until keyboard navigation.
    restoreFocus(toolbar);
  });
  for (const [id, button] of Object.entries(parts)) {
    button.addEventListener('click', () => togglePart(id));
  }
  for (const tab of [liveTab, labsTab]) tab.addEventListener('click', () => selectTab(tab));
  toolbar.addEventListener('keydown', event => {
    if (event.target !== toolbar && !tabs.contains(event.target)) return;
    if (event.metaKey || event.ctrlKey || event.altKey || event.isComposing) return;
    if (event.key === 'ArrowDown') {
      const target = firstControl();
      event.preventDefault();
      event.stopPropagation();
      restoreFocus(target);
      if (browse.contains(target)) revealChoice(target);
      return;
    }
    if (tabs.hidden || !['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    event.stopPropagation();
    const labs = event.key === 'End' || (event.key !== 'Home' && !inLabs);
    const target = labs ? labsTab : liveTab;
    if (event.target === toolbar && labs === inLabs) restoreFocus(target);
    else selectTab(target);
  });
  for (const button of [audioTab, textTab]) button.addEventListener('click', () => {
    audioPane = button === audioTab;
    managing = false;
    requestedSource = '';
    menu.scrollTop = 0;
    renderBrowser();
  });
  manage.addEventListener('click', toggleConnections);
  const sizeObserver = new ResizeObserver(updateScrollEdges);
  for (const area of [menu, toolbar, browse]) sizeObserver.observe(area);
  menu.addEventListener('scroll', updateScrollEdges, { passive: true });
  menu.addEventListener('close', () => {
    if (!menu.open) host.setAttribute('aria-expanded', 'false');
  });
  menu.addEventListener('cancel', event => {
    if (configuring) { event.preventDefault(); back(); }
    else if (managing) { event.preventDefault(); toggleConnections(); }
    else if (!inLabs && part) { event.preventDefault(); togglePart(part); }
  });
  list.addEventListener('focusin', event => {
    if (!restoringFocus && event.target.matches(':focus-visible')) revealChoice(event.target);
  });
  menu.addEventListener('keydown', event => {
    if (event.isComposing || configuring || event.metaKey || event.ctrlKey || event.altKey) return;
    if (!['ArrowDown','ArrowUp','Home','End','PageUp','PageDown','Enter'].includes(event.key)) return;
    const onPart = event.target === asr || event.target === mt;
    if (onPart && ['ArrowDown','ArrowUp'].includes(event.key)) {
      event.preventDefault();
      const first = list.querySelector('.translation-choice:enabled');
      const down = event.key === 'ArrowDown';
      const target = down && parts[part] === event.target && first ? first : event.target === asr ? mt : asr;
      restoreFocus(target);
      revealChoice(target);
      return;
    }
    if (list.hidden) return;
    if (event.target === search && ['Home','End'].includes(event.key)) return;
    const buttons = Array.from(list.querySelectorAll('.translation-choice:enabled'));
    if (!buttons.length) return;
    if (event.key === 'Enter') {
      if (event.target === search) { event.preventDefault(); list.querySelector('.translation-choice:enabled')?.click(); }
      return;
    }
    const row = event.target.closest('.choice-row');
    const index = buttons.indexOf(row?.querySelector('.translation-choice'));
    if (index < 0 && event.target !== search && !filters.contains(event.target)) return;
    event.preventDefault();
    const last = buttons.length - 1;
    let next;
    switch (event.key) {
      case 'Home': next = 0; break;
      case 'End': next = last; break;
      case 'ArrowDown': next = index === last ? 0 : index + 1; break;
      case 'ArrowUp': next = index <= 0 ? last : index - 1; break;
      default: {
        const room = footer.getBoundingClientRect().top - toolbar.getBoundingClientRect().bottom;
        const page = Math.max(1, Math.floor(room / buttons[0].offsetHeight) - 1);
        next = Math.max(0, Math.min(last, index + (event.key === 'PageDown' ? page : -page)));
      }
    }
    restoreFocus(buttons[next]);
    revealChoice(buttons[next]);
  });
  list.addEventListener('click', event => {
    const button = event.target.closest('button');
    const item = (inLabs ? choices : components).get(button?.dataset.id);
    if (!item || button.disabled) return;
    if (button.classList.contains('choice-star')) {
      button.dataset.followPin = String(event.detail === 0);
      post('pin_translation', { id: item.id });
    }
    else if (button.classList.contains('choice-options')) configure(item, true);
    else choose(item);
  });
  search.addEventListener('input', () => { requestedSource = ''; menu.scrollTop = 0; renderList(); });
  for (const id of ['return-local', 'stop-review']) {
    $(id).addEventListener('click', () => {
      if (speechMode() && ['starting', 'live', 'finishing'].includes(getState().phase)) {
        return;
      }
      if (external(current) && post('select_translation', { id: data.local, confirmed: false }) && configuring) back();
    });
  }
  modes.addEventListener('change', updateConsent);
  $('back-to-choices').addEventListener('click', back);
  $('confirm-local').addEventListener('click', () => {
    const item = components.get(configuring);
    if (pendingOption && pendingOption === JSON.stringify(item)) chooseComponent(item, true);
  });
  $('confirm-speech').addEventListener('click', () => {
    const item = speech.get(configuring);
    if (item && menu.open && !confirm.hidden && !$('speech-options').hidden && canSelectSpeech()
        && confirmationVersion === data.consent_version && post('select_translation', {
          id: item.id, confirmed: true, effort: '', automatic: true, consent_version: data.consent_version
        })) menu.close();
  });
  $('confirm-translation').addEventListener('click', () => {
    const item = choices.get(configuring);
    if (external(item)) apply(item, true, effort.value, auto.checked);
  });
  $('manage-profiles').addEventListener('click', () => { menu.close(); openModelSettings('', 'presets'); });
  return { render, reviewButton };
}
