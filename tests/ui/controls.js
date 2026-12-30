(() => {
  const el = id => document.getElementById(id);
  const mac = !document.documentElement.dataset.desktop;
  const choices = [
    { id: 'local:hy18q4', provider: 'local', name: 'Hy-MT3 1.8B Q4_K_M', preset: '가볍게' },
    { id: 'local:hy18q8', provider: 'local', name: 'Hy-MT3 1.8B Q8_0', preset: '균형 있게' },
    { id: 'local:hy7q4', provider: 'local', name: 'Hy-MT3 7B Q4_K_M' }
  ];
  const remote = [
    { id: 'claude:sonnet', provider: 'claude', name: 'Claude Sonnet (별칭)', efforts: ['low','medium','high'] },
    { id: 'codex:sample', provider: 'codex', name: 'GPT Test', efforts: ['low','medium'] }
  ];
  const codex = Array.from({length: 18}, (_, i) => ({
    ...remote[1], id:'codex:sample-' + i, name:'GPT Sample ' + (i + 1)
  }));
  const claude = ['Sonnet','Opus','Haiku'].map(name => ({
    ...remote[0], name:'Claude ' + name + ' (별칭)', id:'claude:' + name.toLowerCase()
  }));
  const catalog = [...choices,...codex,...claude];
  const fullCodex = Array.from({length:128}, (_, i) => ({
    ...remote[1], id:'codex:full-' + i, name:i === 127 ? 'GPT-' + 'x'.repeat(96) : 'GPT Sample ' + (i + 1)
  }));
  const filter = provider => document.querySelector('.choice-filter[data-provider="' + provider + '"]');
  const connect = provider => document.querySelector('.connect-provider[data-id="' + provider + '"]');
  const availability = id => connect(id).parentElement.querySelector('.connection-status');
  const showCatalog = (extra = {}) => show({priv:true, selected:choices[1], models:{...model,active:'balanced'},
    extra:{items:catalog, ...extra}});
  const supported = ['codex','claude','antigravity'];
  const agy = {id:'antigravity:gemini-test',provider:'antigravity',name:'Gemini Test',
    efforts:['low','medium','high','xhigh']};
  const signIn = {provider:'antigravity',attempt:1,message:'터미널에서 agy login으로 로그인한 뒤 다시 연결하세요.'};
  const verification = {provider:'antigravity',attempt:3,message:'Google 계정 확인이 필요합니다. 터미널에서 agy models를 실행해 안내를 따라 주세요.'};
  const linkedPair = {providers:supported, items:catalog};
  const scans = {
    labsEmpty: {},
    labsPaths: {},
    labsInstalled: {providers:supported},
    labsLogin: {providers:supported,connection_error:signIn},
    labsPending: {...linkedPair,connecting:'antigravity'},
    linkedLogin: {...linkedPair,connection_error:verification},
    labsChecking: {provider_scan:'checking'},
    labsSingle: {providers:['claude']},
    labsPartial: {providers:['codex'],provider_issues:{claude:'failed'}},
    labsFailed: {provider_issues:{codex:'failed',claude:'failed',antigravity:'failed'}},
    labsInvalid: {provider_issues:{codex:'invalid',claude:'invalid',antigravity:'invalid'}},
    labsMixed: {provider_issues:{codex:'failed',claude:'invalid'}}
  };
  const showScan = extra => show({extra:{items:choices,providers:[],provider_scan:'ready',...extra}});
  const connections = () => [...document.querySelectorAll('.connect-provider:not([hidden])')].map(b=>b.dataset.id);
  const profiles = choices.map((item, i) => ({
    id: ['light','balanced','custom'][i], name: ['가볍게','균형 있게','직접 선택'][i], preset: i < 2,
    qwen: 'qwen06', hy: item.id.slice(6), translation: item.name, installed: true, asr_installed:true, mt_installed:true,
    available: true, asr: 'Qwen3-ASR 0.6B 8-bit', suitability: 'estimated_good'
  }));
  const model = { active: 'custom', recommended: 'balanced', hy: true, qwen: true,
    profiles, tiers: ['light','balanced'] };
  // Both sets of model files can exist independently. The host only exposes
  // compatible installed translators as live quick picks.
  const recognizers = [
    ['accurate','qwen17','Qwen3-ASR 1.7B 8-bit',0],
    ['turbo_hy18q8','turbo','Whisper Large v3 Turbo Q8_0',874188075],
    ['wsmall_hy18q8','wsmall','Whisper Small Q5_1',190085487],
    ['qwen06lite_hy18q8','qwen06lite','Qwen3-ASR 0.6B 4-bit',712778752],
    ['qwen17lite_hy18q8','qwen17lite','Qwen3-ASR 1.7B 4-bit',1607630579]
  ].map(([id,qwen,asr,bytes]) => ({...profiles[1],id,qwen,asr,name:asr,installed:!bytes,
    asr_installed:!bytes,download_bytes:bytes,required_bytes:bytes + 500000000}));
  const translators = [
    ['hy7q8','Hy-MT3 7B Q8_0',8725748608], ['hy7iq2','Hy-MT3 7B IQ2',3868365664]
  ].map(([hy,translation,bytes]) => ({...profiles[1],hy,translation,name:translation,id:'qwen06_' + hy,
    installed:false,mt_installed:false,download_bytes:bytes,required_bytes:bytes + 500000000}));
  const expanded = {...model,active:'balanced',free_bytes:50e9,profiles:[...profiles,...recognizers,...translators]};
  const ptt = { session: 3, key: mac ? 'AltRight' : 'F8', fast: false, mode: 'hold',
    label: mac ? '오른쪽 Option' : 'F8', scope: 'window',
    reason: mac ? '입력 모니터링에서 CueThread를 허용하세요.' : '전역 단축키를 등록할 수 없습니다.' };
  function show({ microphone = ptt, systemSignal = 'speech', priv = false, selected = choices[2],
    phase = 'live', extra = {}, models = model, reviewedBy = '', library, pending = false, locale, target } = {}) {
    const base = models.profiles.find(p => p.id === models.active);
    const local = selected.provider === 'local' ? selected.id : 'local:' + base.hy;
    const localProfile = models.profiles.find(p => p.qwen === base.qwen && 'local:' + p.hy === local);
    window.cueReceive({ phase, elapsed_ms: phase === 'idle' ? 0 : 5000, models, language: { bilingual: true, locale, target }, library,
      inputs: { system: {enabled:true, state:'active', signal:systemSignal},
        microphone: {enabled:true, state:microphoneState(microphone), signal:microphone.signal || 'quiet'} },
      ptt: microphone,
      translations: { items: priv ? [...choices,...remote] : choices,
        providers: priv ? ['codex','claude'] : [], selected:selected.id, local,
        local_profile:localProfile.id, default_local:'local:' + base.hy, consent_version: 4, live_timeout_s:12,
        favorites: [choices[0].id], recent: [choices[0].id,choices[1].id], ...extra },
      captions:phase === 'idle' ? [] : [{ id:'21',source:'system',at_ms:1000,english:'Can you send us the schedule?',
        korean:pending ? '' : '일정을 보내 주시겠어요?',status:pending ? 'translating' : 'final',
        can_review:true,review_version:'15',reviewed_by:reviewedBy }]
    });
  }
  function microphoneState(mic) { return mic.state || (mic.mode === 'hold' && !mic.held ? 'ready' : 'active'); }
  const micPeak = peak => window.cueReceive({meter:'microphone', peak});
  function checkInputWaves(speech, hold) {
    const mic = el('microphone-input'), system = el('system-input');
    if (el('mic-feedback').offsetWidth || mic.getAttribute('aria-pressed') !== 'true'
        || (hold && (mic.dataset.holdState !== 'live'
          || !el('microphone-input-state').textContent.includes(ptt.label + ' · 입력 중')))) return 'live mic feedback';
    const key = hold ? el('mic-key') : mic.querySelector('.input-name'), name = system.querySelector('.input-name');
    const bounds = [system,mic].map(button => button.getBoundingClientRect());
    const icons = [system,mic].map(button => button.querySelector('svg').getBoundingClientRect());
    for (const button of [system, mic]) for (const transition of button.getAnimations()) transition.finish();
    if (['top','width','height'].some(prop => bounds[0][prop] !== bounds[1][prop] || icons[0][prop] !== icons[1][prop])
        || Math.abs((icons[0].left - bounds[0].left) - (icons[1].left - bounds[1].left)) > 1)
      return 'input buttons or icons misaligned';
    if (!hold && ['backgroundColor','color','borderColor'].some(prop =>
      getComputedStyle(mic)[prop] !== getComputedStyle(system)[prop])) return 'always-on input colors differ';
    const arrow = getComputedStyle(el('microphone-options'));
    if (['backgroundColor','color','borderTopColor'].some(prop => getComputedStyle(mic)[prop] !== arrow[prop]))
      return 'mic mode arrow not grouped with input';
    const swatch = document.body.appendChild(document.createElement('span'));
    swatch.style.cssText = 'position:absolute;color:var(--status-live);background:var(--status-live-soft)';
    const live = getComputedStyle(swatch).color, soft = getComputedStyle(swatch).backgroundColor;
    swatch.remove();
    const dot = getComputedStyle(el('session-indicator').querySelector('.state-dot'));
    if (dot.backgroundColor !== live || !dot.boxShadow.includes(soft)) return 'live indicator bypassed status tokens';
    if (hold && (getComputedStyle(mic).color !== live || getComputedStyle(mic).backgroundColor !== soft))
      return 'held mic bypassed status tokens';
    const keyStyle = getComputedStyle(key), nameStyle = getComputedStyle(name);
    if (['fontFamily','fontSize','fontWeight','lineHeight'].some(prop => keyStyle[prop] !== nameStyle[prop]))
      return 'input label typography differs';
    const waves = [];
    for (const [source, button, label] of [['system', system, name], ['microphone', mic, key]]) {
      const meters = button.querySelectorAll('.input-meter'), wave = meters[0];
      if (meters.length !== 1 || wave.getAttribute('aria-hidden') !== 'true')
        return source + ' meter missing, duplicated or exposed';
      if (speech) [32, 320, 8192, 480, 2400, 640, 64].forEach(peak => window.cueReceive({meter:source, peak}));
      // Chromium can lay out the first 2px frame before the height transition ends.
      for (const animation of wave.getAnimations({subtree:true})) animation.finish();
      const bounds = button.getBoundingClientRect(), title = label.getBoundingClientRect();
      const bars = [...wave.children].map(bar => bar.getBoundingClientRect());
      if (!title.width || bars.length !== 7 || bars.some(b => !b.width || !b.height || b.top < title.bottom
          || b.bottom > bounds.bottom || b.left < bounds.left || b.right > bounds.right))
        return source + ' wave clipped or overlapping label';
      if (Math.abs(bars[0].left + bars[6].right - title.left - title.right) > 1)
        return source + ' wave off center under label';
      if (wave.classList.contains('moving') !== speech) return source + ' activity without matching peaks';
      const bar = getComputedStyle(wave.firstElementChild);
      if (bar.backgroundColor !== getComputedStyle(button).color || (!speech && Number(bar.opacity) > .3))
        return source + ' meter color or rest contrast';
      waves.push(bars);
    }
    const [reference, bars] = waves;
    if (key.getBoundingClientRect().top !== name.getBoundingClientRect().top
        || bars.some((b,i) => b.width !== reference[i].width || b.height !== reference[i].height
          || b.top !== reference[i].top || b.left - bars[0].left !== reference[i].left - reference[0].left))
      return 'system and mic labels or waves misaligned';
    const heights = bars.map(b => b.height);
    if (!speech && new Set(heights).size !== 1) return 'uneven silent mic';
    if (speech && !matchMedia('(prefers-reduced-motion: reduce)').matches &&
        !(heights[0] < heights[1] && heights[1] < heights[2] && heights[2] > heights[4] && heights[4] > heights[6]))
      return 'mic wave does not follow measured peaks';
    return 'ok';
  }
  const click = id => el(id).click();
  const close = () => document.querySelectorAll('dialog[open]').forEach(dialog => dialog.close());
  window.controlScreen = (screen, theme, width) => {
    document.dispatchEvent(new PointerEvent('pointercancel', {pointerId:99}));
    close();
    el('theme').value = theme;
    el('theme').dispatchEvent(new Event('change'));
    const ready = screen === 'ready';
    const always = screen === 'alwaysQuiet' || screen === 'alwaysSpeech';
    const liveMic = always || screen === 'held' || screen === 'micSpeech';
    const speech = screen === 'micSpeech' || screen === 'alwaysSpeech';
    // Isolate live waveform fixtures from the previous screen's 260 ms peak history.
    if (liveMic || screen === 'autoWaiting') show({phase:'idle'});
    const warning = ['caution','cautionConfirm'].includes(screen);
    const connected = ['connected','connectedLabs'].includes(screen);
    const lost = ['lostCatalog','lostConnection'].includes(screen);
    const accurate = connected || ['accurate','accurateMenu'].includes(screen);
    const longList = ['catalog','catalogBottom','fullCatalog'].includes(screen);
    const consent = screen.startsWith('consent');
    const automatic = screen.startsWith('auto');
    const scan = scans[screen];
    const labs = !!scan || longList || consent || lost || ['connectedLabs','connections','labs','reviewPicker','claude','providers','singleProvider','favorites','antigravity'].includes(screen);
    const preset = accurate || warning || ['ready','preset','labs','reviewPicker'].includes(screen);
    if (scan) showScan(scan);
    else if (lost) showScan({...scans.labsInstalled, items:[...catalog,agy], selected:agy.id, effort:'medium',
      provider_issues:{antigravity:'invalid'}});
    else if (screen==='antigravity' || screen==='consentAgy') showCatalog({items:[...catalog,agy],providers:supported});
    else if (automatic) show({priv:true,selected:codex[0],pending:screen==='autoWaiting',
      models:{...model,active:'balanced'},extra:{items:catalog,automatic:true,effort:'medium',
        reviewing:screen==='autoWaiting'?'21':'',skipped:screen==='autoLive'?2:0}});
    else if (screen.startsWith('inline')) {
      show({selected:choices[1],models:expanded,phase:screen==='inlineLive'?'live':'idle'});
    } else if (screen === 'fullCatalog') showCatalog({items:[...choices,...fullCodex,...claude],
      notice:'지금은 기기에서만 번역합니다. 연결 상태를 확인한 뒤 다시 시도해 주세요.'});
    else if (longList || screen === 'claude' || screen === 'connections') showCatalog();
    else if (screen === 'singleProvider') showCatalog({items:[...choices,...claude]});
    else if (screen === 'favorites') showCatalog({favorites:[codex[2].id,codex[6].id],recent:[codex[1].id]});
    else if (screen === 'consentSwitch') show({priv:true,selected:codex[0],
      extra:{items:catalog,automatic:true,effort:'low'}});
    else if (accurate) {
      const item = {...choices[1],preset:'정확도 우선'};
      if (connected) item.warning = '현재 기기에서 자막이 늦어질 수 있어요.';
      const profile = {...profiles[1],id:'accurate',name:item.preset,preset:true,qwen:'qwen17',
        asr:'Qwen3-ASR 1.7B 8-bit',suitability:'measured_good',final_ms:530};
      show({selected:item,phase:'idle',models:{...model,active:'accurate',recommended:'accurate',
        tiers:['accurate'],profiles:[profile]},extra:{items:connected ? [item,...codex.slice(0,11),...claude] : [item],
          providers:supported}});
      if (el('models-role').innerText!==item.preset || el('models-label').innerText!=='1.8B Q8')
        return 'accurate header mismatch';
      if (el('system-input').dataset.signal === 'speech' || el('system-input').querySelector('.input-meter').offsetWidth)
        return 'stale live input indicator before a session';
    } else show({ microphone: screen === 'local' ? {...ptt,mode:'always'}
      : liveMic ? {...ptt,mode:always?'always':'hold',held:!always,signal:speech?'speech':'quiet'}
      : screen === 'micStalled' ? {...ptt,held:true,signal:'stalled'}
      : screen === 'micConnecting' ? {...ptt,held:true,state:'starting'} : ptt,
      systemSignal:liveMic && !speech ? 'quiet' : 'speech',
      priv:consent || ['providers','review','reviewPicker'].includes(screen),
      models:preset ? {...model,active:'balanced',job:{stage:'ready',id:'balanced',measurement:{slow:false}}} : model,
      selected:screen.startsWith('review') ? remote[0] : preset ? choices[1] : choices[2],
      phase:ready || screen==='labs' ? 'idle' : screen === 'consentReview' ? 'stopped' : 'live',
      extra:screen==='labs' ? {providers:supported,favorites:[],recent:[]}
        : warning ? {items:choices.map((item,i) => i!==2 ? item : {...item,
          warning:'더 가벼운 구성에서도 처리 속도가 부족하거나 실행 검사가 실패했어요.'})} : {} });
    const visible = ['#microphone-options','#system-input','#microphone-input','#record-button','#language-route','#settings-button','#models-button'];
    if (screen === 'pressed') {
      el('microphone-input').dispatchEvent(new PointerEvent('pointerdown',
        {isPrimary:true,button:0,pointerId:99,bubbles:true,cancelable:true}));
      if (el('mic-feedback').textContent !== '눌림') return 'delayed pointer feedback';
    }
    if (liveMic) {
      const result = checkInputWaves(speech, !always);
      if (result !== 'ok') return result;
      visible.push('#system-input .input-meter','#system-input .input-name','#microphone-input .input-meter',
        always ? '#microphone-input .input-name' : '#mic-key');
    } else if (['hold','pressed','micConnecting','micStalled'].includes(screen)) {
      const expected = {hold:'이 창에서만', pressed:'눌림', micConnecting:'연결 중', micStalled:'신호 없음'};
      if (el('mic-feedback').textContent !== expected[screen] || el('microphone-input').querySelector('.input-meter').offsetWidth)
        return 'missing microphone feedback or premature meter';
      visible.push('#mic-feedback','#mic-key');
    }
    if (innerWidth !== width) return 'wrong viewport';
    if (el('models-label').scrollWidth > el('models-label').clientWidth + 1) return 'model detail clipped';
    if (preset && screen!=='reviewPicker' && !el('models-role').getBoundingClientRect().width) return 'preset hidden';
    if (ready && !el('empty-title').innerText.includes('균형 있게')) return 'lost setup name';
    if (automatic) {
      if (document.querySelector('.review-translation') || el('models-label').textContent!==codex[0].name
          || el('models-role').textContent!=='Codex' || !el('translation-strip').innerText.includes('자동 번역')
          || el('translation-strip').innerText.includes('재번역')) return 'direct translation shown as retranslation';
      if (screen==='autoPicker' || screen==='autoLocal' || screen==='autoFallback') {
        click('models-button');
        if (el('labs-tab').getAttribute('aria-selected')!=='true') return 'wrong active translator tab';
        visible.length = 0;
        if (screen!=='autoPicker') {
          click('captions-tab');
          visible.push('#current-asr','#current-mt','#manage-profiles');
          if (screen==='autoFallback') {
            click('view-mt');
            visible.push('.translation-choice .choice-detail');
          }
        } else visible.push('#labs-model','#stop-review','#labs-status','.translation-choice');
      } else visible.push('#return-local','#translation-strip-label');
    } else if (labs || warning || screen.startsWith('inline') || ['picker','preset','connected','accurateMenu'].includes(screen)) {
      click('models-button');
      visible.length = 0;
      visible.push('#translation-menu');
      if (labs) click('labs-tab');
      if (warning) click('view-mt');
      if (screen.startsWith('inline')) {
        const mt = screen === 'inlineMt';
        const id = mt ? 'view-mt' : 'view-asr';
        click(id);
        if (screen === 'inlineInstall') {
          document.querySelector('[data-id="profile:turbo_hy18q8"]').click();
          visible.push('#choice-title','#local-warning','#confirm-local');
        } else {
          const rows = el('translation-items').querySelectorAll('.translation-choice');
          if (rows.length !== (mt ? 5 : 6) || rows[0].getAttribute('aria-pressed')!=='true'
              || el('component-list').previousElementSibling!==el(id) || el('models-dialog').open)
            return 'wrong inline catalog';
          if (el('translation-menu').scrollWidth > el('translation-menu').clientWidth+1
              || [...rows].some(row=>row.scrollWidth>row.clientWidth+1)) return 'overflow in component list';
          visible.push('#' + id, '#translation-query', '.translation-choice', '#manage-profiles');
        }
      } else if (longList) {
        const menu = el('translation-menu'), list = el('translation-items');
        const bottom = screen === 'catalogBottom' || screen === 'fullCatalog';
        if (bottom) menu.scrollTop = menu.scrollHeight;
        if (menu.scrollHeight <= menu.clientHeight || list.scrollHeight > list.clientHeight + 1
          || menu.scrollWidth > menu.clientWidth + 1) return 'menu must have a single vertical scroll area';
        visible.push('#translation-query','.choice-filter[aria-pressed="true"]','#captions-tab',
          '#manage-connections','#labs-title','#labs-tab',
          bottom ? '.choice-row:last-child .choice-star' : '.translation-choice');
        if (screen === 'fullCatalog') {
          if (list.querySelectorAll('.translation-choice').length !== 128
              || filter('codex').lastElementChild.textContent !== '128') return 'full catalog truncated';
          visible.push('#translation-feedback','.choice-row:last-child .translation-choice');
        }
      } else if (consent) {
        if (screen === 'consentOptions' || screen === 'consentSwitch') filter('claude').click();
        if (screen === 'consentAgy') filter('antigravity').click();
        document.querySelector('.translation-choice').click();
        if (screen === 'consentSwitch') visible.push('#stop-review','#labs-model');
        if (screen === 'consentAuto' || screen === 'consentAgy') click('auto-review');
        if (screen === 'consentOptions' || screen === 'consentAgy') {
          el('review-details').open = true;
          visible.push('#translation-effort');
        }
        if (screen === 'consentReview') {
          if (!el('review-modes').hidden || !el('auto-review').disabled) return 'automatic after stop';
        } else visible.push('#review-modes label');
        visible.push('#back-to-choices','#choice-title','#external-scope','#review-details summary','#translation-effort','#confirm-translation');
      } else if (scan) {
        visible.push('#labs-tab','#labs-title','#refresh-providers');
        if (screen==='labsPending' || screen==='linkedLogin') {
          click('manage-connections');
          visible.push('#manage-connections');
          for (const id of ['codex','claude']) {
            const button = connect(id);
            if (button.disabled || button.textContent!=='연결 해제') return 'existing connection unavailable';
            visible.push('.provider-row[data-id="'+id+'"] .connection-count');
          }
          const button = connect('antigravity');
          const pending = screen==='labsPending';
          if (button.disabled!==pending || button.getAttribute('aria-busy')!==String(pending)
              || button.textContent!==(pending?'연결 중…':'다시 연결')) return 'wrong managed connection state';
        }
        if (connections().join() !== (scan.providers || []).join()) return 'unexpected provider buttons';
        if (el('refresh-providers').disabled !== (scan.provider_scan==='checking' || !!scan.connecting)) return 'refresh availability';
        for (const id of supported) {
          const found = (scan.providers || []).includes(id);
          const failed = scan.connection_error?.provider===id;
          if (availability(id).hidden !== (found && !failed)) return 'supported name or state missing';
          if (failed && availability(id).textContent!=='연결 실패') return 'missing connection failure label';
          visible.push('.provider-row[data-id="'+id+'"] ' + (found ? '.connect-provider' : '.connection-status'));
        }
        if (screen==='labsPaths') {
          el('provider-paths').querySelector('summary').click();
          visible.push('#provider-paths p');
        }
        if (scan.connection_error) visible.push('#antigravity-connection-error');
        if (scan.provider_scan !== 'checking') visible.push('#labs-help');
        const menu = el('translation-menu');
        if (menu.scrollWidth > menu.clientWidth + 1) return 'provider discovery overflow';
      } else if (lost) {
        if (document.querySelector('.review-translation') || !el('translation-search').hidden
            || document.querySelector('.translation-choice')) return 'unverified model catalog remained interactive';
        if (el('translation-feedback').textContent || !el('translation-strip-label').textContent.includes('확인할 수 없습니다'))
          return 'missing CLI notice duplicated or absent';
        visible.push('#labs-status','#manage-connections','#stop-review');
        if (screen==='lostConnection') {
          click('manage-connections');
          visible.push('#antigravity-connection-status','.connect-provider[data-id="antigravity"]');
        } else visible.push('#choice-help');
      } else if (screen === 'labs' || screen === 'connections') {
        if (screen === 'connections') click('manage-connections');
        else visible.push('#labs-help');
        visible.push('#labs-title','.connect-provider');
      } else if (labs) {
        if (screen === 'claude') filter('claude').click();
        if (screen === 'antigravity') {
          filter('antigravity').click();
          visible.push(...supported.map(id=>'.choice-filter[data-provider="'+id+'"]'));
          if (document.querySelector('.translation-choice')?.dataset.id!==agy.id ||
              el('translation-filters').scrollWidth>el('translation-filters').clientWidth + 1)
            return 'three-provider tabs hidden or overflowing';
        }
        visible.push('#labs-title','#labs-status','#manage-connections','.translation-choice');
        if (screen === 'reviewPicker') visible.push('#labs-model','#stop-review');
        if (screen === 'connectedLabs' && document.querySelectorAll('.translation-choice').length!==11)
          return 'mixed provider catalogs';
        if (screen === 'singleProvider' && !el('translation-filters').hidden) return 'redundant filters';
      } else if (screen === 'cautionConfirm') {
        document.querySelector('.choice-risk').click();
        visible.push('#back-to-choices','#local-warning','#confirm-local');
      } else {
        visible.push('#view-asr','#manage-profiles','#view-mt');
        const components = [el('view-asr'),el('view-mt')];
        const [asrRect,mtRect] = components.map(button=>button.getBoundingClientRect());
        if (!components.every(button => button.hasAttribute('aria-expanded')
              && button.getAttribute('aria-controls') === 'component-list' && !button.hasAttribute('aria-pressed')
              && button.closest('.caption-pair[aria-current=true]') && getComputedStyle(button,'::after').content !== 'none')
            || Math.abs(asrRect.right - mtRect.right)>1 || Math.abs(asrRect.left - mtRect.left)>1
            || Math.abs(asrRect.height - mtRect.height)>1) return 'unbalanced model components';
        if (accurate) {
          visible.push('#captions-tab','#labs-tab');
          if (!el('translation-search').hidden || !el('translation-filters').hidden ||
              !el('translation-providers').hidden || document.querySelector('.translation-choice'))
            return 'connected services changed local overview';
        }
        if (warning) visible.push('.choice-risk');
      }
    }
    if (screen === 'shortcut') {
      click('microphone-options');
      visible.length = 0;
      visible.push('#microphone-menu','#capture-key','#mic-fast','#shortcut-retry');
    }
    if (screen === 'review') visible.push('.review-translation','#return-local');
    for (const selector of visible) {
      const node = document.querySelector(selector);
      const r = node?.getBoundingClientRect();
      if (!r?.width || !r.height || r.left < 0 || r.top < 0 || r.right > innerWidth || r.bottom > innerHeight) {
        return selector + ' outside ' + JSON.stringify(r);
      }
      if (!node.contains(document.elementFromPoint(r.x + r.width/2,r.y + r.height/2))) return selector + ' covered';
    }
    return 'ok';
  };

  async function checkModelIdentity(flush, messages) {
    const first = () => el('translation-items').querySelector('.translation-choice');
    const current = () => [...document.querySelectorAll('.translation-choice[aria-pressed="true"]')];
    const button = el('models-button');
    const query = el('translation-query');
    const search = term => {
      query.value = term;
      query.dispatchEvent(new Event('input'));
    };
    const models = {...model,active:'balanced'};
    const use = (selected, updates = {}) => show({models,phase:'idle',selected,...updates});
    close();
    use(choices[1], {locale:'en'});
    const gpu = {device:'GPU NVIDIA GeForce MX250 (VRAM 여유 1.5 GiB)'};
    if (modelCopy(gpu).device !== 'GPU NVIDIA GeForce MX250 (1.5 GiB VRAM free)') return 'English VRAM label';
    click('models-button'); click('view-mt');
    if (!first().innerText.includes('Balanced') || [...document.querySelectorAll('.translation-choice')].some(row =>
        /[가-힣]/.test([row.innerText, row.title, row.getAttribute('aria-label')].join()))) return 'untranslated quick choice';
    search('Light');
    if (first()?.dataset.id!==choices[0].id) return 'localized preset not searchable';
    close();
    use(choices[1], {locale:'ko',extra:{favorites:choices.map(item=>item.id)}});
    if (modelCopy(gpu).device !== gpu.device) return 'Korean VRAM label';
    if (el('models-role').textContent !== '균형 있게' || el('models-label').textContent !== '1.8B Q8'
        || !button.title.includes(choices[1].name) || !button.getAttribute('aria-label').includes('균형 있게')) return 'preset header';
    click('models-button');
    if (first() || !el('component-list').hidden) return 'local list opened without input';
    click('view-mt');
    if (current().length !== 1 || current()[0] !== first() || !first().closest('.caption-pair')?.textContent.includes('균형 있게')
        || !first().textContent.includes('Q8_0') || !document.querySelector('.choice-recommended:not([hidden])')
        || el('current-asr').textContent !== profiles[1].asr) return 'selected pair missing';
    if (document.querySelectorAll('.translation-choice').length !== 3 || !el('translation-providers').hidden
        || !el('translation-tabs').hidden) return 'duplicate favorite or labs';
    const favorite = first().parentElement.querySelector('.choice-star');
    if (!favorite.querySelector('svg') || favorite.getAttribute('aria-pressed') !== 'true') return 'missing favorite';
    favorite.click();
    await flush();
    const action = messages();
    if (action.length !== 1 || action[0].type !== 'pin_translation' || action[0].id !== choices[1].id
        || !el('translation-menu').open) return 'favorite changed model';
    use(choices[1], {extra:{favorites:[]}});
    const unpinned = first().parentElement.querySelector('.choice-star');
    unpinned.focus();
    // Offscreen WKWebView has an activeElement but no focused host window.
    if (document.activeElement !== unpinned || (document.hasFocus() && getComputedStyle(unpinned).opacity !== '1')
        || unpinned.getAttribute('aria-pressed') !== 'false'
        || !unpinned.getAttribute('aria-label').includes('추가')) return 'keyboard favorite unavailable ' +
          [unpinned.getAttribute('aria-label'), unpinned === document.activeElement,
            unpinned.matches(':focus'), unpinned.parentElement.matches(':focus-within'), getComputedStyle(unpinned).opacity];
    search('가볍게');
    if (first()?.dataset.id !== choices[0].id || document.querySelectorAll('.translation-choice').length!==1
        || el('view-mt').getAttribute('aria-expanded')!=='true') return 'search by setup name';
    first().click();
    await flush();
    const pick = messages();
    if (pick.length!==1 || pick[0].type!=='select_translation' || pick[0].id!==choices[0].id) return 'quick switch';
    use(choices[0]);
    if (el('models-role').textContent!=='가볍게' || el('models-label').textContent!=='1.8B Q4') return 'stale preset';
    click('models-button');
    if (document.querySelector('.choice-recommended:not([hidden])') || el('view-mt').dataset.id !== choices[0].id)
      return 'stale recommendation';
    click('view-mt');
    if (!el('translation-menu').open || el('models-dialog').open || first()?.dataset.id!==choices[0].id
        || el('component-list').previousElementSibling !== el('view-mt') || messages().length)
      return 'translation model control did not expand inline';
    click('view-asr');
    if (!el('translation-menu').open || el('models-dialog').open || !first()?.innerText.includes(profiles[0].asr)
        || el('component-list').previousElementSibling !== el('view-asr')
        || el('view-mt').getAttribute('aria-expanded')!=='false' || messages().length)
      return 'speech model control did not expand inline';
    el('translation-menu').dispatchEvent(new Event('cancel',{cancelable:true}));
    if (!el('translation-menu').open || !el('component-list').hidden || document.activeElement !== el('view-asr'))
      return 'inline dismissal lost focus';
    click('manage-profiles');
    if (!el('model-options').offsetHeight) return 'unexpected comparison visibility';
    document.querySelector('.model-option[data-id=light]').click();
    click('model-custom');
    if (el('model-mt').value!=='light' || !el('custom-name').innerText.includes('사용 중')
        || el('model-asr').title!=='사용 중' || el('model-mt').title!=='사용 중'
        || el('install-models').innerText!=='기본 구성으로 설정') return 'effective caption pair';
    click('model-installed');
    const installed = id => el('installed-models').querySelector('.installed-grid[data-id="'+id+'"]');
    if (el('other-setups').open || el('other-setups').hidden) return 'other presets should start collapsed';
    el('other-setups').querySelector('summary').click();
    if (!installed('light').innerText.includes('사용 중') || !installed('balanced').innerText.includes('기본 구성')
        || el('installed-models').querySelectorAll('[aria-current=true]').length!==1) return 'installed current versus default';
    const filesIn = root => [...root.querySelectorAll('.installed-component')].map(row=>row.dataset.model).join();
    if (filesIn(installed('light').parentElement)!=='qwen06,hy18q4' ||
        filesIn(el('installed-components'))!=='hy18q8,hy7q4' || el('installed-models').querySelectorAll('.installed-component').length!==4)
      return 'installed components lost the quick pick';
    installed('balanced').click();
    const restore = installed('balanced').parentElement.querySelector('[data-command=activate_profile]');
    if (!restore || restore.disabled || messages().length) return 'browsing changed selection';
    restore.click();
    await flush();
    const restoreRequests = messages();
    if (restoreRequests.length!==1 || restoreRequests[0].type!=='select_translation' ||
        restoreRequests[0].id!==choices[1].id || restoreRequests[0].confirmed) return 'restore verified default';
    use(choices[1]);
    if (el('models-dialog').open) return 'verified preset did not close setup';
    click('models-button'); click('manage-profiles'); click('model-installed');
    if (installed('balanced').getAttribute('aria-current')!=='true' || installed('light').hasAttribute('aria-current')) return 'stale installed status';
    if (filesIn(installed('balanced').parentElement)!=='qwen06,hy18q8' ||
        filesIn(el('installed-components'))!=='hy18q4,hy7q4') return 'stale installed component';
    close();
    const underLoad = available_memory => ({...models,available_memory,
      profiles:profiles.map(p=>({...p,memory_bytes:7*2**30}))});
    use(choices[1], {models:underLoad(2*2**30)});
    click('models-button');
    const risk = el('pair-status');
    const heading = el('current-pair').closest('.pair-heading');
    const warningHeight = heading.offsetHeight;
    if (risk.hidden || risk.textContent!=='메모리 여유 적음' || !risk.title.includes('5 GiB') || !risk.title.includes('다시 분석')
        || el('pair-recommended').hidden) return 'quick menu lost the memory warning or recommendation';
    click('view-mt');
    const lighter = () => el('translation-items').querySelector('[data-id="' + choices[0].id + '"]');
    if (risk.hidden || !lighter()?.getAttribute('aria-label').includes('메모리 여유 적음') ||
        el('translation-items').querySelector('.choice-risk')) return 'shared warning should appear once';
    const mixedLoad = underLoad(2*2**30);
    mixedLoad.profiles[1].memory_bytes=2**30;
    use(choices[1], {models:mixedLoad});
    if (!risk.hidden || !lighter()?.innerText.includes('메모리 여유 적음')) return 'quick choice missing memory warning';
    use(choices[1], {models:underLoad(9*2**30)});
    if (!risk.hidden || el('pair-recommended').hidden || heading.offsetHeight!==warningHeight
        || !lighter() || lighter().innerText.includes('메모리 여유 적음'))
      return 'stale low memory warning';
    close();
    use(choices[1],{models:{...models,recommended:'light'}});
    click('models-button'); click('manage-profiles');
    if (!document.querySelector('.model-picker[data-id=light] .model-tag').innerText.includes('사양 기반')
        || document.querySelector('.model-option[aria-current=true]')?.dataset.id!=='balanced'
        || el('models-role').textContent !== '균형 있게') return 'recommendation overrode user';
    close();
    use(choices[1], {models:{...models,recommended:'',reason:'메모리 압력이 높습니다.'}});
    click('models-button'); click('manage-profiles');
    if (document.querySelector('.model-picker')?.dataset.id!=='balanced' ||
        document.querySelector('.model-option.recommended') || !el('install-models').hidden)
      return 'no recommendation should keep the current pair in view';
    close();
    use(choices[2]);
    if (button.classList.contains('has-preset') || el('models-label').textContent!=='Hy-MT3 7B Q4') return 'custom header';
    const more = ['efficient','accurate'].map(id => ({...profiles[0],id,name:id,qwen:'qwen17'}));
    use(choices[2], {models:{...models,profiles:[...profiles.slice(0,2),...more,profiles[2]],
      tiers:['light','balanced','efficient','accurate']}});
    click('models-button'); click('manage-profiles');
    if (!document.querySelector('.model-option[aria-current=true]')?.innerText.includes('직접 선택')) return 'missing current selection';
    const visibleIds = [...document.querySelectorAll('.model-option:not([hidden])')].map(el=>el.dataset.id);
    if (visibleIds.length!==4 || !visibleIds.includes('light') || !visibleIds.includes('balanced')
        || document.querySelector('.model-option[aria-current=true]')?.dataset.id!=='custom'
        || !document.querySelector('.model-option.recommended[data-id=balanced]')) return 'quick choice lost in comparisons';
    close();
    use(choices[1], {extra:{items:[...choices,{id:'local:other',name:'Hy-MT3 1.8B Q8',provider:'local'}]}});
    if (!el('models-label').textContent.includes('Q8_0')) return 'ambiguous short name';
    use(choices[1], {extra:{providers:['codex','claude']}});
    click('models-button');
    if (el('translation-tabs').hidden || el('captions-tab').getAttribute('aria-selected')!=='true'
        || !el('translation-providers').hidden) return 'did not default to local pair';
    click('labs-tab');
    if (el('translation-providers').hidden || el('labs-title').innerText!=='외부 번역 모델'
        || first() || !el('model-destinations').hidden || !el('translation-search').hidden
        || document.querySelectorAll('.connect-provider[aria-describedby=labs-help]').length!==2) return 'labs';
    close();
    use(remote[0], {priv:true});
    click('models-button');
    click('view-mt');
    if (el('models-role').textContent!=='균형 있게' || first().dataset.id!==choices[1].id
        || !el('caption-pair').innerText.includes('한국어 번역') || !el('caption-pair').innerText.includes('음성 인식')
        || !el('choice-help').innerText.includes('재번역이 꺼집니다.') || !el('caption-pair').innerText.includes('균형 있게'))
      return 'local captions versus retranslation';
    click('labs-tab');
    if (first().dataset.id!==remote[0].id || !el('labs-model').innerText.includes('Sonnet')
        || el('labs-status').innerText!=='수동 재번역' || current().length!==1) return 'active service';
    use(remote[0], {priv:true,extra:{automatic:true, reviewing:'21',notice:'진행 상황'}});
    const strip = el('translation-strip-label').textContent;
    if (!['자동 번역','진행 상황'].every(s=>strip.includes(s)) || strip.includes('재번역')
        || el('labs-status').innerText!=='자동 번역' || el('models-role').textContent!=='Claude Code'
        || el('models-label').textContent!=='Claude Sonnet' || el('return-local').textContent!=='기기 번역으로 전환')
      return 'automatic scope lost';
    use(choices[1], {models:{...models,scanning:true}});
    if (!el('models-role').hidden || el('models-label').textContent!=='확인 중' || el('translation-menu').open) return 'stale scanning display';
    const localNotice = '현재 모델이 변경되었습니다. 다시 확인하세요.';
    use(choices[1], {target:'en', locale:'en', extra:{local_notice:localNotice,notice:localNotice}});
    if (el('translation-strip').hidden || el('strip-notice-text').textContent!==uiText(localNotice))
      return 'English target hid the local model notice';
    const live = {id:'codex-live',provider:'codex',kind:'speech',name:'Codex Live'};
    use(choices[1], {target:'en', locale:'ko', priv:true,
      extra:{items:[...choices,...remote,live],local_notice:'',notice:'private text provider notice'}});
    if (!el('translation-strip').hidden) return 'English target exposed a text provider notice';
    await flush();
    if (messages().length) return 'unrequested model or provider call';
    const warningToken = 'b'.repeat(64);
    const risky = choices.map((item,i)=>i===2 ? {...item,warning:'기기 여유 부족',warning_token:warningToken} : item);
    const downloading = {...models,job:{action:'download',stage:'downloading',received:45,total:100}};
    use(choices[1], {models:downloading});
    click('models-button');
    if (!el('translation-menu').open) return 'same-route download blocked the picker';
    use(choices[1], {target:'en',models:{...downloading,route_pending:true}});
    if (el('translation-menu').open || button.getAttribute('aria-controls')!=='models-dialog')
      return 'pending language check exposed stale quick picks during download';
    use(choices[1], {phase:'live',models:downloading,extra:{items:risky}});
    if (!button.title.includes('45%') || !button.title.includes('균형 있게')) return 'download hid current model';
    click('models-button');
    if (!el('translation-menu').open || !el('manage-profiles').innerText.includes('45%')) return 'download hid quick menu';
    click('view-mt');
    const caution = document.querySelector('.translation-choice[data-id="local:hy7q4"]');
    if (!caution?.textContent.includes('지연 주의')) return 'no warning on slow choice';
    caution.click();
    click('confirm-translation');
    await flush();
    if (el('local-caution').hidden || !el('external-options').hidden || messages().length
        || !el('local-warning').innerText.includes('기기 여유 부족')) return 'lag warning bypass';
    click('back-to-choices');
    if (el('translation-browse').hidden || messages().length) return 'lag warning cancellation';
    caution.click();
    click('confirm-local');
    await flush();
    const confirmed = messages();
    if (confirmed.length!==1 || confirmed[0].type!=='select_translation' || !confirmed[0].confirmed
        || confirmed[0].id!==choices[2].id || confirmed[0].warning_token!==warningToken
        || 'usage_checked' in confirmed[0]) return 'local approval';
    return 'ok';
  }

  async function checkComponents(flush, messages, key) {
    const menu = el('translation-menu');
    const entry = id => el('translation-items').querySelector('.translation-choice[data-id="profile:' + id + '"]');
    const display = (models = expanded, phase = 'idle', selected = choices[1]) => show({models,phase,selected});
    const expect = async (type, id) => {
      await flush();
      const actions = messages();
      return actions.length === 1 && actions[0].type === type && actions[0].id === id;
    };
    close();
    display();
    click('models-button');
    click('view-asr');
    key('keydown','ArrowDown',{},el('view-asr'));
    if (document.activeElement !== entry('balanced')) return 'keyboard missed selected ASR';
    entry('balanced').click();
    if (!menu.open || el('view-asr').getAttribute('aria-expanded')!=='false' || messages().length)
      return 'reselecting ASR had side effects';
    click('view-asr');
    entry('accurate').click();
    if (menu.open || !(await expect('activate_profile','accurate'))) return 'installed recognition pair did not activate';

    for (const [stage,label] of [['verifying','모델 변경 중'],['testing','성능 확인 중']]) {
      display({...expanded,installing:true,job:{id:'accurate',stage,action:'activate'}});
      click('models-button');
      if (menu.open || el('models-dialog').open || el('models-label').textContent!==label ||
          !el('models-button').disabled) return 'quick pick opened the installer during '+stage;
    }
    display({...expanded,active:'accurate',job:{id:'accurate',stage:'ready',action:'activate'}});
    if (el('models-dialog').open || el('models-button').disabled) return 'quick pick left the installer open';

    // A translation quick pick changes the preferred partner for the new ASR.
    const alternative = {...recognizers[0],id:'efficient',translation:profiles[0].translation,hy:profiles[0].hy};
    display({...expanded,profiles:[...expanded.profiles,alternative]},'idle',choices[0]);
    click('models-button'); click('view-asr');
    if (entry('accurate') || !entry('efficient')) return 'ASR ignored the current translator';
    entry('efficient').click();
    if (!(await expect('activate_profile','efficient'))) return 'incorrect ASR pair id';
    display(expanded,'idle',choices[0]);
    click('models-button'); click('view-asr');
    entry('accurate').click();
    if (el('translation-confirm').hidden || !el('local-warning').innerText.includes(profiles[1].translation)
        || messages().length) return 'implicit translation change';
    click('back-to-choices');
    if (document.activeElement !== entry('accurate')) return 'ASR confirmation did not restore focus';
    close();

    display();
    click('models-button'); click('view-asr');
    entry('turbo_hy18q8').click();
    if (!menu.open || !el('local-warning').innerText.includes('874.19 MB')
        || !el('confirm-local').innerText.includes('설치') || messages().length) return 'ASR install not explicit';
    display({...expanded, free_bytes: 1});
    click('confirm-local');
    if (!el('translation-confirm').hidden || !entry('turbo_hy18q8').disabled || messages().length)
      return 'stale disk check allowed installation';
    display();
    entry('turbo_hy18q8').click();
    click('confirm-local');
    if (!(await expect('install_models','turbo_hy18q8'))) return 'ASR install lost pair';
    const untested = {...expanded,profiles:expanded.profiles.map(p=>
      p.id==='wsmall_hy18q8' ? {...p,test_first:true} : p)};
    display(untested);
    click('models-button'); click('view-asr');
    const trial = entry('wsmall_hy18q8');
    if (!trial.innerText.includes('검사 후 선택')) return 'missing trial disclosure';
    trial.click();
    if (menu.open || !el('models-dialog').open || messages().length ||
        el('install-models').dataset.id!=='wsmall_hy18q8' || el('install-models').dataset.command!=='trial_models')
      return 'quick menu bypassed test-only setup';
    close();
    const candidate = {...profiles[1],id:'wmediumq5_hy18q8',access:'experimental',qwen:'wmediumq5',preset:false,
      asr:'Whisper Medium Q5_0',name:'Whisper Medium Q5_0 · 1.8B Q8_0',installed:false,asr_installed:false,
      download_bytes:539212467,required_bytes:606321331,test_first:true};
    const tested = {...candidate,installed:true,asr_installed:true,download_bytes:0,required_bytes:0,
      slow:false,test_first:false,first_ms:1100,final_ms:500,asr_ratio:0.4,suitability:'measured_good'};
    const withCandidate = (...pairs)=>({...expanded,profiles:[...expanded.profiles,...pairs]});
    const setup = el('install-models');
    for (const [pair,command] of [[candidate,'trial_models'],[{...tested,slow:undefined},'benchmark_models'],
        [tested,'activate_profile'],[{...tested,access:'manual'},'activate_profile'],
        [{...tested,access:'eligible',slow:undefined},'benchmark_models'],
        [{...tested,access:'eligible'},'activate_profile']]) {
      display(withCandidate(pair),'idle',choices[2]);
      click('models-button');click('view-asr');
      const query=el('translation-query');
      query.value='Whisper Medium Q8';query.dispatchEvent(new Event('input'));
      if (entry(candidate.id)) return 'speech search matched the paired translator';
      query.value='Whisper Q5 Medium';query.dispatchEvent(new Event('input'));
      const pick=entry(candidate.id), badge=pair.access==='experimental';
      if (!pick || pick.innerText.includes('시험용')!==badge ||
          pick.getAttribute('aria-label').includes('시험용')!==badge) return 'quick speech access label';
      pick.click();
      if (menu.open || !el('models-dialog').open || messages().length || setup.dataset.id!==candidate.id ||
          setup.dataset.command!==command || !el('model-pair').innerText.includes(candidate.translation) ||
          Boolean(el('custom-access').offsetHeight)!==badge) return 'direct speech choice bypassed setup '+command;
      close();
    }
    const second = {...tested,id:'wmediumq5_hy18q4',hy:'hy18q4',translation:profiles[0].translation,
      name:'Whisper Medium Q5_0 · 1.8B Q4_K_M'};
    const running = {...withCandidate(tested,second),active:tested.id};
    for (const [locale,tag] of [['ko','시험용'],['en','Experimental']]) {
      show({models:running,phase:'live',selected:choices[1],locale});
      click('models-button');
      if (el('models-role').innerText!==tag || el('pair-access').innerText!==tag ||
          !el('models-button').getAttribute('aria-label').includes(tag) || el('current-asr').innerText!==candidate.asr ||
          !el('pair-recommended').hidden) return 'active speech label '+locale;
      click('view-mt');
      if (!entry(second.id)?.disabled || entry('custom') || messages().length) return 'live experimental translation bypass';
      close();
    }
    display(running);click('models-button');click('view-mt');entry(second.id).click();
    if (menu.open || !el('models-dialog').open || setup.dataset.command!=='activate_profile' ||
        setup.dataset.id!==second.id || messages().length) return 'quick translation changed experimental pair silently';
    close();
    const reviewed = {...withCandidate(tested,{...second,access:'eligible'}),active:tested.id};
    display(reviewed,'live',choices[1]);click('models-button');click('view-mt');
    if (!entry(second.id)?.disabled || messages().length) return 'live translation bypassed pair activation';
    close();
    display(reviewed);click('models-button');click('view-mt');entry(second.id).click();
    if (menu.open || !el('models-dialog').open || setup.dataset.command!=='activate_profile' ||
        setup.dataset.id!==second.id || messages().length) return 'eligible pair bypassed explicit activation';
    close();
    const stagedTranslator = {...expanded, profiles:expanded.profiles.map(p=>
      p.id==='custom' ? {...p,test_first:true} : p)};
    display(stagedTranslator);
    click('models-button'); click('view-mt');
    entry('custom').click();
    if (!el('models-dialog').open || menu.open || el('install-models').dataset.command!=='benchmark_models'
        || el('install-models').dataset.id!=='custom' || messages().length)
      return 'downloaded translator skipped test';
    close();
    display(stagedTranslator,'live');
    click('models-button'); click('view-mt');
    entry('custom').click();
    if (!entry('custom').disabled || messages().length) return 'untested translator selected while live';
    close();
    for (const flags of [{test_deferred:true}, {expired:true,slow:false}]) {
      const unverified = {...expanded, profiles:expanded.profiles.map(p=>
        p.id==='custom' ? {...p,...flags} : p)};
      display(unverified,'live');
      click('models-button'); click('view-mt');
      entry('custom').click();
      if (!entry('custom').disabled || messages().length) return 'outdated or deferred sample enabled live choice';
      close();
      display(unverified);
      click('models-button'); click('view-mt'); entry('custom').click();
      if (!el('models-dialog').open || menu.open || el('install-models').dataset.id!=='custom' ||
          flags.expired && el('install-models').dataset.command!=='benchmark_models' ||
          flags.test_deferred && !el('install-models').disabled || messages().length)
        return 'unverified choice bypassed setup';
      close();
    }
    const oversized = {...expanded, profiles:expanded.profiles.map(p=>
      ['custom','wsmall_hy18q8'].includes(p.id) ? {...p,test_first:true,test_blocked:true} : p)};
    for (const phase of ['idle','live']) {
      display(oversized,phase);
      click('models-button'); click('view-mt');
      const blocked = entry('custom');
      blocked.click();
      if (!blocked.disabled || !blocked.innerText.includes('메모리 부족') || messages().length)
        return 'impossible test allowed in the quick menu';
      close();
    }
    display(untested,'live');
    click('models-button'); click('view-asr');
    entry('accurate').click();
    if (!entry('accurate').disabled || !entry('accurate').innerText.includes('중지 후 변경') || messages().length)
      return 'ASR activation during live captions';
    entry('wsmall_hy18q8').click();
    if (!el('confirm-local').innerText.includes('받기') || messages().length) return 'unexpected live install';
    click('confirm-local');
    if (!(await expect('download_models','wsmall_hy18q8'))) return 'live request must stage only';
    display();
    click('models-button'); click('view-mt');
    entry('qwen06_hy7q8').click();
    if (el('translation-confirm').hidden || messages().length) return 'MT install without confirmation';
    display(expanded,'live');
    click('confirm-local');
    if (!el('translation-confirm').hidden || messages().length) return 'install intent silently changed to download';
    entry('qwen06_hy7q8').click();
    window.cueReceive({phase:'idle',models:expanded,translations:null});
    if (menu.open || messages().length) return 'missing inventory kept stale confirmation';

    const failed = {...expanded,profiles:expanded.profiles.map(p=>p.id==='accurate'
      ? {...p,failed:true,suitability:'unknown'} : p)};
    display(failed);
    click('models-button'); click('view-asr');
    if (!entry('accurate')?.disabled) return 'failed profile available in shortcut';
    click('manage-profiles'); click('model-installed');
    const installed = el('installed-models').querySelector('button[data-id=accurate]');
    installed.click();
    if (installed.parentElement.querySelector('[data-command=activate_profile]')
        || !installed.parentElement.querySelector('[data-command=benchmark_models]:enabled'))
      return 'failed profile cannot be retested safely';
    click('model-custom');
    click('model-asr');
    el('model-catalog').querySelector('[value=qwen17]').click();
    if (el('install-models').dataset.command!=='benchmark_models' || messages().length)
      return 'unverified profile activation in full settings';
    close();
    return 'ok';
  }

  async function checkInitialFocus(flush, messages, key) {
    const toolbar = el('translation-toolbar');
    for (const priv of [false,true]) {
      close();
      show({priv});
      el('models-button').dispatchEvent(new MouseEvent('click',{bubbles:true,detail:1}));
      if (document.activeElement!==toolbar || getComputedStyle(toolbar).outlineStyle!=='none'
          || toolbar.querySelector('button:focus') || document.querySelector('#caption-pair button:focus'))
        return 'opening the menu highlighted the first button';
      if (priv) {
        if (el('captions-tab').getAttribute('aria-selected')!=='true') return 'lost default tab selection';
        key('keydown','ArrowRight',{},toolbar);
        if (document.activeElement!==el('labs-tab') || el('labs-tab').getAttribute('aria-selected')!=='true')
          return 'first keyboard action did not select labs';
        key('keydown','ArrowLeft',{},el('labs-tab'));
        if (document.activeElement!==el('captions-tab')) return 'tab keyboard focus lost';
      }
      key('keydown','ArrowDown',{},document.activeElement);
      if (document.activeElement!==el('view-asr')) return 'cannot reach the model list from the heading';
      click('close-translation-menu');
      if (el('translation-menu').open) return 'menu did not close';
    }
    await flush();
    if (messages().length) return 'model menu navigation dispatched a request';
    return 'ok';
  }

  async function checkCatalog(flush, messages, key) {
    const menu = el('translation-menu'), list = el('translation-items'), query = el('translation-query');
    const rows = () => [...list.querySelectorAll('.translation-choice')];
    const active = id => filter(id).getAttribute('aria-pressed') === 'true';
    const move = name => key('keydown',name,{},document.activeElement);
    const search = term => {
      query.value = term;
      query.dispatchEvent(new Event('input'));
    };
    const visible = button => {
      const bounds = button.getBoundingClientRect();
      return bounds.top >= el('translation-toolbar').getBoundingClientRect().bottom - 1
        && bounds.bottom <= el('translation-footer').getBoundingClientRect().top + 1;
    };
    close();
    showCatalog({items:choices});
    click('models-button');
    if (!el('translation-filters').hidden) return 'local-only filters';
    el('captions-tab').focus();
    move('ArrowRight');
    if (document.activeElement !== el('labs-tab') || el('translation-providers').hidden) return 'keyboard tab navigation';
    move('ArrowDown');
    if (document.activeElement !== connect('codex')) return 'keyboard connection focus';
    let items = choices;
    for (const [provider, additions] of [['codex',codex],['claude',claude]]) {
      if (provider === 'claude') click('manage-connections');
      if (el('translation-providers').hidden) return 'connection controls hidden';
      connect(provider).click();
      await flush();
      const sent = messages();
      if (sent.length !== 1 || sent[0].type !== 'connect_translation' || sent[0].provider !== provider
          || !sent[0].enabled) return 'connection should only fetch inventory';
      showCatalog({items,connecting:provider});
      if (!connect(provider).disabled) return 'duplicate connection allowed';
      items = [...items,...additions];
      showCatalog({items});
      if (!active(provider) || rows().length !== additions.length || rows()[0].dataset.id !== additions[0].id
          || filter(provider).lastElementChild.textContent !== String(additions.length) || menu.scrollTop
          || !query.placeholder.startsWith(provider === 'codex' ? 'Codex' : 'Claude Code')
          || !el('labs-description').textContent.includes('영어 원문') || el('labs-status').textContent!=='꺼짐'
          || document.activeElement !== query || !el('translation-providers').hidden || list.querySelector('.choice-options')
          || el('models-role').textContent !== '균형 있게') return 'connected catalog ' + provider;
    }
    showCatalog({items:[...choices,...codex]});
    if (!active('codex') || !filter('claude').hidden) return 'missing source stayed active';
    showCatalog();
    filter('codex').click();
    query.focus();
    move('ArrowDown');
    if (document.activeElement !== rows()[0]) return 'search to first model';
    move('End');
    const last = rows().at(-1);
    if (document.activeElement !== last || !visible(last) || !menu.scrollTop) return 'end hidden behind footer';
    move('PageUp');
    const middle = document.activeElement;
    if (middle === last || !visible(middle)) return 'page up hidden by toolbar';
    move('PageDown');
    if (document.activeElement !== last || !visible(last)) return 'page down';
    move('Home');
    if (document.activeElement !== rows()[0] || !visible(rows()[0])) return 'home';
    move('ArrowUp');
    if (document.activeElement !== last || !visible(last)) return 'wrap around';

    // A keyboard pin moves the focused row to the top. Keep the action visible.
    const target = last.dataset.id;
    const star = last.parentElement.querySelector('.choice-star');
    star.focus();
    star.click();
    await flush();
    if (messages().map(m=>m.type).join() !== 'pin_translation') return 'pin request';
    showCatalog({favorites:[target]});
    if (document.activeElement.dataset.id !== target || !visible(document.activeElement)
        || !document.activeElement.classList.contains('choice-star')) return 'pin focus outside viewport';
    document.activeElement.click();
    await flush();
    if (messages().map(m=>m.type).join() !== 'pin_translation') return 'unpin request';
    showCatalog();
    if (document.activeElement.dataset.id !== target || !visible(document.activeElement)) return 'unpin moved focus offscreen';
    const restored = rows().at(-1);
    restored.focus();

    // Wheel away from a focused row, then simulate live updates from the host.
    menu.scrollTop = 110;
    showCatalog({reviewing:'21',notice:'지금은 기기에서만 번역합니다. 연결 상태를 확인한 뒤 다시 시도해 주세요.'});
    if (restored !== rows().at(-1) || menu.scrollTop !== 110) return 'status update moved the list';
    showCatalog({favorites:[codex[1].id]});
    if (menu.scrollTop !== 110 || document.activeElement.dataset.id !== target
        || rows().length !== codex.length) return 'favorite update lost scroll or focus';
    menu.scrollTop = menu.scrollHeight;
    const top = menu.scrollTop;
    const options = rows().at(-1);
    options.click();
    if (el('translation-confirm').hidden || menu.scrollTop) return 'options not visible';
    click('back-to-choices');
    if (document.activeElement !== options || menu.scrollTop !== top || !visible(options)) return 'back lost position';
    click('captions-tab');
    click('view-mt');
    if (rows().length !== choices.length || !el('translation-filters').hidden || el('view-asr').hidden)
      return 'local choices mixed with labs';
    search('가볍게');
    click('labs-tab');
    if (query.value || menu.scrollTop !== top || rows().length !== codex.length) return 'tab lost position';
    click('manage-connections');
    if (el('translation-providers').hidden || !list.hidden) return 'connection controls mixed with models';
    click('manage-connections');
    if (menu.scrollTop !== top || rows().length !== codex.length) return 'management lost position';
    search('haiku');
    if (menu.scrollTop || el('translation-empty').hidden || rows().length) return 'search outside source';
    filter('claude').click();
    if (query.value !== 'haiku' || !el('translation-empty').hidden || rows()[0]?.dataset.id !== claude[2].id)
      return 'search lost on source change';
    filter('codex').click();
    search('sample 14');
    if (rows().length !== 1 || rows()[0].dataset.id !== codex[13].id) return 'search within source';
    click('captions-tab');
    if (query.value !== '가볍게' || rows().length !== 1 || rows()[0].dataset.id !== choices[0].id) return 'local tab query lost';
    move('End');
    if (query.value !== 'sample 14' || rows().length !== 1 || !active('codex')) return 'labs tab query lost';
    search('');
    await flush();
    if (messages().length) return 'browsing sent a selection or text';
    showCatalog({items:[...choices,...claude]});
    click('manage-connections');
    connect('codex').click();
    await flush();
    if (messages()[0]?.type !== 'connect_translation') return 'reconnect';
    showCatalog({items:[...choices,...claude],connecting:'codex'});
    click('manage-connections');
    search('sonnet');
    showCatalog();
    if (!active('claude') || query.value !== 'sonnet' || rows().length !== 1
        || rows()[0].dataset.id !== claude[0].id) return 'late connection replaced an active search';
    close();

    showCatalog({items:choices});
    click('models-button');
    click('labs-tab');
    connect('codex').click();
    showCatalog({items:choices,connecting:'codex'});
    click('captions-tab');
    click('view-mt');
    search('균형');
    showCatalog({items:[...choices,...codex]});
    if (el('captions-tab').getAttribute('aria-selected')!=='true' || query.value!=='균형'
        || rows()[0]?.dataset.id!==choices[1].id) return 'late connection changed the selected tab';
    show({priv:true,selected:choices[1],models:{...model,active:'balanced',profiles:[profiles[1]]},
      extra:{items:[choices[1],...codex]}});
    if (!el('translation-search').hidden || query.value || rows().length!==1) return 'hidden local filter';
    await flush();
    if (messages().map(event=>event.type).join()!=='connect_translation') return 'unexpected connection side effect';
    close();
    return 'ok';
  }

  async function checkDiscovery(flush, messages, key) {
    close();
    show();
    click('models-button');
    if (el('labs-tab').offsetWidth || el('refresh-providers').offsetWidth) return 'public discovery controls';
    showScan(scans.labsEmpty);
    click('labs-tab');
    const refresh = el('refresh-providers');
    const help = () => el('labs-help').innerText.trim();
    const empty = help();
    const states = () => supported.map(id => availability(id).hidden ? '' : availability(id).textContent).join('/');
    const paths = el('provider-paths');
    if (!empty.includes('설치') || paths.hidden || connections().length
        || states()!=='찾지 못함/찾지 못함/찾지 못함'
        || !['Claude Code','Codex','Antigravity CLI'].every(name=>el('provider-actions').innerText.includes(name))) return 'empty discovery guidance';
    connect('codex').click();
    availability('claude').click();
    paths.querySelector('summary').click();
    if (!paths.open || !['~/.local/bin','/opt/homebrew/bin','/usr/local/bin'].every(dir=>paths.innerText.includes(dir)))
      return 'missing CLI path guidance';
    key('keydown','ArrowDown',{},el('labs-tab'));
    if (document.activeElement !== refresh) return 'cannot reach refresh from empty Labs';
    showScan(scans.labsFailed);
    if (!paths.hidden || paths.open || states()!=='확인 실패/확인 실패/확인 실패' || help().includes('설치')) return 'scan failure mistaken for missing providers';
    showScan(scans.labsInvalid);
    if (states()!=='서명 확인 불가/서명 확인 불가/서명 확인 불가' || !help().includes('공식 CLI')) return 'invalid signature guidance missing';
    showScan(scans.labsMixed);
    if (states()!=='확인 실패/서명 확인 불가/찾지 못함' || connections().length) return 'mixed signature and scan errors confused';
    for (const result of ['failed','invalid']) {
      showScan({...scans.labsPartial,provider_issues:{claude:result}});
      if (states()!==(result==='failed'?'/확인 실패/찾지 못함':'/서명 확인 불가/찾지 못함') || !help().includes('로그인 상태')
          || connections().join() !== 'codex' || connect('codex').disabled) return 'partial discovery lost usable provider';
    }
    showScan({...scans.labsSingle,reviewing:'21'});
    if (refresh.disabled || !connect('claude').disabled) return 'inventory refresh blocked by review';
    showScan(scans.labsEmpty);
    if (help() !== empty || states()!=='찾지 못함/찾지 못함/찾지 못함') return 'stale scan error';

    refresh.click();
    await flush();
    if (JSON.stringify(messages()) !== JSON.stringify([{type:'refresh_translation_providers'}])) return 'unexpected refresh payload';
    showScan(scans.labsChecking);
    if (!refresh.disabled || !help().includes('찾고 있') || states()!=='확인 중…/확인 중…/확인 중…') return 'missing scan progress';
    refresh.click();
    showScan(scans.labsSingle);
    if (refresh.disabled || states()!=='찾지 못함//찾지 못함' || connections().join()!=='claude' || connect('claude').disabled
        || !el('labs-tab').offsetWidth || !connect('claude').offsetWidth) return 'stale provider after refresh';
    showScan({providers:['cursor','unknown','codex']});
    if (connections().join()!=='codex') return 'stale or unsupported connection';
    show();
    if (el('labs-tab').offsetWidth || refresh.offsetWidth || !el('view-mt').offsetWidth) return 'private controls survived public snapshot';
    await flush();
    if (messages().length) return 'duplicate scan or automatic connection';
    close();
    return 'ok';
  }

  async function checkManagedConnection(flush, messages, key) {
    const button = connect('antigravity'), error = el('antigravity-connection-error');
    const manage = el('manage-connections'), refresh = el('refresh-providers');
    const managing = () => manage.getAttribute('aria-expanded')==='true' && !el('translation-providers').hidden;
    const pending = () => managing() && button.disabled && button.textContent==='연결 중…'
      && button.getAttribute('aria-busy')==='true' && refresh.disabled && error.hidden && !error.textContent;
    const failed = () => managing() && !button.disabled && button.textContent==='다시 연결'
      && button.getAttribute('aria-busy')==='false' && !refresh.disabled && error.offsetHeight
      && button.getAttribute('aria-describedby')===error.id;
    const oneRequest = async () => {
      await flush();
      const sent = messages();
      return sent.length===1 && sent[0].type==='connect_translation' && sent[0].provider==='antigravity'
        && sent[0].enabled===true && Object.keys(sent[0]).length===3;
    };
    close();
    showScan(linkedPair);
    click('models-button');
    key('keydown','ArrowRight',{},el('captions-tab'));
    if (document.activeElement!==el('labs-tab') || manage.hidden) return 'cannot reach linked providers';
    manage.click();
    if (!managing() || document.activeElement!==manage || button.disabled || button.textContent!=='연결')
      return 'Antigravity missing from connection management';
    // Hit-test the name, since the user can press anywhere on an unlinked row.
    const name = button.parentNode.querySelector('span').getBoundingClientRect();
    const hit = document.elementFromPoint(name.x+name.width/2,name.y+name.height/2);
    if (hit!==button) return 'Antigravity name is not a connect target';
    hit.click();
    if (!pending()) return 'missing immediate progress before host acknowledgement';
    button.click();
    if (!await oneRequest()) return 'duplicate or unexpected managed connection request';

    // A fast failure can arrive in the very first snapshot, without a pending frame.
    showScan(scans.linkedLogin);
    if (!failed() || error.textContent!==verification.message || !el('translation-strip').hidden)
      return 'direct login failure lost in connection management';
    button.focus();
    if (document.activeElement!==button) return 'cannot focus retry after login failure';
    // Intercept only this synchronous click's acknowledgement timer. Other timers
    // and subsequent requests must use the browser's normal implementation.
    let expire;
    const schedule = window.setTimeout;
    try {
      window.setTimeout = (callback, delay, ...args) => {
        if (delay!==5000) return schedule(callback, delay, ...args);
        expire = callback;
        return 0;
      };
      button.click();
    } finally {
      window.setTimeout = schedule;
    }
    if (!pending() || !expire || !await oneRequest()) return 'retry did not clear the login error and start a watchdog';
    showScan({...scans.linkedLogin,connection_error:{...verification}});
    if (!pending()) return 'stale login snapshot ended an active retry';
    expire();
    if (!failed() || !error.textContent.includes('응답이 없습니다')) return 'silent lost connection request';
    button.click();
    if (!pending() || !await oneRequest()) return 'retry after missing acknowledgement failed';
    showScan({...scans.linkedLogin,connection_error:{...verification,attempt:4}});
    if (!failed() || error.textContent!==verification.message) return 'new attempt with identical failure ignored';
    button.click();
    if (!pending() || !await oneRequest()) return 'retry after repeated failure failed';
    showScan({...linkedPair,items:[...catalog,agy]});
    if (document.activeElement!==el('translation-query') || !el('translation-providers').hidden
        || !error.hidden || error.textContent || filter('antigravity').getAttribute('aria-pressed')!=='true'
        || document.querySelector('.translation-choice')?.dataset.id!==agy.id || el('labs-status').textContent!=='꺼짐')
      return 'successful retry did not open the Antigravity catalog';
    await flush();
    if (messages().length) return 'connection sent a caption or changed the active model';
    close();
    return 'ok';
  }

  async function checkAntigravity(flush, messages) {
    const choice = id => document.querySelector('.translation-choice[data-id="' + id + '"]');
    const connected = {...scans.labsInstalled, items:[...choices, codex[0], agy]};
    const retry = connect('antigravity');
    const error = el('antigravity-connection-error');
    close();
    showScan(scans.labsLogin);
    click('models-button');
    click('labs-tab');
    if (retry.hidden || retry.disabled || retry.textContent!=='다시 연결' || error.hidden
        || error.textContent!==signIn.message || retry.getAttribute('aria-describedby')!==error.id
        || document.querySelectorAll('.connection-error:not([hidden])').length!==1
        || !el('translation-strip').hidden) return 'login error not scoped to Antigravity';
    retry.click();
    await flush();
    const sent = messages();
    if (sent.length!==1 || sent[0].type!=='connect_translation' || sent[0].provider!=='antigravity'
        || !sent[0].enabled || Object.keys(sent[0]).length!==3) return 'unexpected Antigravity retry';
    showScan({...scans.labsInstalled,connecting:'antigravity'});
    if (!error.hidden || error.textContent || !retry.disabled) return 'login error survived retry';
    showScan(connected);
    if (document.activeElement!==el('translation-query') || !choice(agy.id) || choice(codex[0].id)
        || !el('translation-providers').hidden) return 'retry opened wrong catalog';
    choice(agy.id).click();
    if (!el('manual-review').checked || el('translation-effort').value!=='medium') return 'Antigravity default consent';
    el('translation-effort').value = 'high';
    click('auto-review');
    if (!['다음 문장','한국어','Antigravity'].every(word=>el('external-scope').textContent.includes(word)))
      return 'automatic speech boundary or target missing';
    await flush();
    if (messages().length) return 'retry or effort sent a caption';
    click('confirm-translation');
    await flush();
    const grant = messages();
    if (grant.length!==1 || grant[0].type!=='select_translation' || grant[0].id!==agy.id
        || !grant[0].automatic || !grant[0].confirmed || grant[0].effort!=='high' || grant[0].consent_version!==4)
      return 'Antigravity grant payload';
    const active = {...connected,selected:agy.id,automatic:true,consent_version:5,effort:'high'};
    showScan(active);
    click('models-button');
    if (!choice(agy.id) || choice(codex[0].id) || document.querySelector('.review-translation')
        || el('models-label').textContent!==agy.name || el('labs-status').textContent!=='자동 번역')
      return 'automatic selection lost on reopen';
    click('captions-tab');
    click('view-mt');
    const backup = choice(choices[2].id);
    if (backup?.getAttribute('aria-pressed')!=='false' || !backup.innerText.includes('기기 번역으로 전환'))
      return 'local fallback marked as active instead of actionable';
    backup.click();
    await flush();
    const off = messages();
    if (off.length!==1 || off[0].id!==choices[2].id || off[0].type!=='select_translation') return 'local switch ignored';
    showScan({...connected,selected:agy.id,automatic:false});
    const manual = document.querySelector('.review-translation');
    if (!manual || !manual.textContent.includes('Antigravity로 다시 번역')) return 'manual review missing';
    showScan(active);
    manual.click();
    await flush();
    if (messages().length) return 'stale manual click while automatic';
    showScan(connected);
    click('models-button');
    click('labs-tab');
    filter('antigravity').click();
    choice(agy.id).click();
    for (const [issue, label] of [['missing','찾지 못함'],['invalid','서명 확인 불가'],['failed','확인 실패']]) {
      showScan({...connected,provider_issues:{antigravity:issue}});
      if (!el('translation-confirm').hidden || choice(agy.id) || !el('translation-search').hidden
          || !el('choice-help').innerText.includes('연결 관리')) return 'unverified CLI remained selectable';
      click('manage-connections');
      if (retry.hidden || retry.disabled || retry.textContent!=='연결 해제' || availability('antigravity').hidden
          || availability('antigravity').textContent!==label || retry.parentNode.innerText.includes('모델 1개'))
        return 'linked CLI issue hidden';
      click('manage-connections');
    }
    showScan(connected);
    if (!choice(agy.id) || choice(agy.id).disabled) return 'verified catalog stayed disabled';
    await flush();
    if (messages().length) return 'rescan triggered a selection';
    close();
    return 'ok';
  }

  async function checkLabsPermissions(flush, messages) {
    const current = () => document.querySelector('.caption-pair:not([hidden]) #view-mt, .translation-choice[aria-pressed="true"]');
    const button = id => document.querySelector('.translation-choice[data-id="' + id + '"]');
    const labs = (options = {}) => show({priv:true,selected:codex[0],models:{...model,active:'balanced'},
      extra:{items:catalog,approved:['codex'],effort:'medium',...options}});
    labs();
    click('models-button');
    if (current()?.dataset.id!==choices[1].id || !el('labs-tab').classList.contains('enabled')) return 'active labs masked captions';
    click('labs-tab');
    const options = button(codex[1].id).parentElement.querySelector('.choice-options');
    if (current()?.dataset.id!==codex[0].id || !options || current().parentElement.querySelector('.choice-options'))
      return 'redundant or missing settings';
    options.click();
    if (el('translation-confirm').hidden || el('translation-effort').value!=='medium') return 'quick switch settings skipped confirmation';
    el('translation-menu').dispatchEvent(new Event('cancel',{cancelable:true}));
    if (document.activeElement!==options || el('labs-tab').getAttribute('aria-selected')!=='true')
      return 'settings did not return to labs';
    button(codex[1].id).click();
    await flush();
    const selection = messages();
    if (selection.length!==1 || selection[0].type!=='select_translation' || selection[0].id!==codex[1].id
        || selection[0].automatic || selection[0].confirmed || selection[0].effort!=='medium') return 'manual quick switch changed permissions';
    labs({automatic:true});
    click('models-button');
    click('labs-tab');
    button(codex[1].id).click();
    if (el('translation-confirm').hidden || el('auto-review').checked) return 'new model inherited automatic sending';
    if (el('labs-overview').hidden || !el('labs-model').textContent.includes(codex[0].name)
        || !el('labs-model').textContent.includes('자동 전송 중')) return 'automatic status hidden during change';
    click('stop-review');
    if (!el('translation-confirm').hidden) return 'stale settings after stop';
    await flush();
    const off = messages();
    if (off.length!==1 || off[0].type!=='select_translation' || off[0].id!==choices[1].id) return 'stop review disconnected service';
    showCatalog();
    if (el('labs-status').textContent!=='꺼짐' || !el('labs-active').hidden || !button(codex[0].id))
      return 'connected state confused with sending';
    click('manage-connections');
    connect('codex').click();
    await flush();
    const disconnect = messages();
    if (disconnect.length!==1 || disconnect[0].type!=='connect_translation' || disconnect[0].enabled
        || disconnect[0].provider!=='codex') return 'disconnect changed a model';
    showCatalog({items:[...choices,...claude]});
    click('manage-connections');
    if (button(codex[0].id) || !button(claude[0].id)) return 'stale disconnected catalog';
    close();
    return 'ok';
  }

  async function checkSpeech(flush, messages, key) {
    const live = { id:'codex-live', provider:'codex', kind:'speech', name:'Codex Live', efforts:[] };
    const local = choices[2].id;
    for (const target of ['ko', 'en']) {
      const snapshot = (selected = local, phase = 'idle', system = true, microphone = false, mode = 'always', version = 10, home = false, captions = []) =>
        window.cueReceive({phase, models:model, captions, library:{show:home},
          language:{target, recognition:'auto', locale:target, show_original:target==='ko'},
          ptt:{...ptt, mode},
          inputs:{system:{enabled:system},microphone:{enabled:microphone}},
          translations:{items:[...choices,...remote,live],providers:['codex','claude'],local,selected,
            automatic:selected===live.id,approved:['codex'],consent_version:version}});
      close();
      snapshot(local,'idle',true,false,'always',10,true);
      await flush();
      messages();
      click('models-button');
      click('labs-tab');
      if (!document.querySelector('.speech-service')?.offsetWidth || !el('translation-providers').hidden
          || !el('translation-items').hidden) return 'speech list mixed with text connections';
      if (target==='ko') {
        click('labs-text');
        if (!el('speech-services').hidden || document.querySelector('.translation-choice[data-id="codex-live"]'))
          return 'speech mixed with text models';
        click('labs-audio');
      } else if (!el('labs-inputs').hidden) return 'English target text choices';
      document.querySelector('.speech-service').click();
      if (el('speech-options').hidden || !el('external-options').hidden
          || !el('speech-scope').textContent.includes(live.name)) return 'missing speech consent';
      await flush();
      const ko = target === 'ko';
      const sourceIs = (label = ko ? '음성 입력' : 'Audio input', alternative = '') =>
        el('speech-alternative').hidden === !alternative && el('speech-alternative').textContent === alternative &&
        el('speech-input-label').textContent === label && el('speech-input').querySelectorAll('svg').length === 1;
      const note = el('speech-input-note');
      if (!sourceIs(ko ? '시스템 소리만' : 'System audio only', ko ? '(또는 마이크 소리만)' : '(or microphone only)')
          || el('speech-output').textContent !== (ko ? '한국어 + 원문' : 'English')
          || el('speech-details').open || !note.hidden
          || !el('speech-scope').innerText.includes(ko ? '등록한 용어' : 'Your glossary'))
        return 'speech route or privacy labels';
      el('speech-account').click();
      if (!el('speech-details').open || !el('speech-login').innerText.includes('Codex CLI'))
        return 'speech setup details unavailable';
      snapshot(local,'idle',false,true);
      if (!sourceIs(ko ? '마이크만' : 'Microphone only', ko ? '(또는 시스템 소리만)' : '(or system audio only)') || !note.hidden) return 'speech microphone route missing';
      snapshot(local,'idle',true,true);
      if (!sourceIs() || note.hidden || !note.textContent.includes(ko ? '꺼' : 'Turn off'))
        return 'missing dual-input notice';
      snapshot(local,'idle',false,false);
      if (!sourceIs() || note.hidden || !note.textContent.includes(ko ? '켜' : 'Turn on'))
        return 'missing no-input notice';
      snapshot(local,'idle',false,true,'hold');
      if (!sourceIs() || note.hidden || !note.textContent.includes(ko ? '계속 켬' : 'Always on'))
        return 'missing hold microphone notice';
      await flush();
      if (messages().length) return 'shared text approval applied to audio';
      snapshot(local,'idle',true,false,'always',11);
      click('confirm-speech');
      await flush();
      if (messages().length || el('translation-menu').open) return 'stale speech grant';
      snapshot();
      click('models-button');
      click('labs-tab');
      document.querySelector('.speech-service').click();
      if (el('speech-details').open) return 'speech setup remained expanded';
      click('confirm-speech');
      await flush();
      const approvals = messages();
      if (approvals.length!==1 || approvals[0].id!==live.id || !approvals[0].confirmed
          || !approvals[0].automatic || approvals[0].consent_version!==10) return 'speech approval missing';
      for (const inputs of [[true,true],[false,false],[false,true,'hold']]) {
        snapshot(live.id,'idle',...inputs);
        if (!el('record-button').disabled) return 'invalid speech input';
      }
      snapshot(live.id);
      if (!el('settings-intro').textContent.includes(target==='ko' ? '세션의 음성' : 'session of audio'))
        return 'speech sharing absent from privacy copy';
      if (el('record-button').disabled || el('strip-name').innerText!==live.name) return 'speech selection not shown';
      click('return-local');
      await flush();
      if (messages()[0]?.id!==local) return 'cannot reset speech';
      const draft = { id:'31', source:'system', status:'partial', english:'Codex', korean:'Codex' };
      const unchanged = target === 'en' ? 'Please start now.' : '지금 시작하세요.';
      snapshot(live.id,'live',true,false,'always',10,false,[{...draft,id:'30',english:unchanged,korean:unchanged}]);
      const mainLine = document.querySelector('.caption-text');
      if (!mainLine || mainLine.hidden || mainLine.textContent!==unchanged || mainLine.getAttribute('aria-hidden')==='true'
          || !document.querySelector('.original-text')?.hidden) return 'target-language speech lost or duplicated';
      snapshot(live.id,'live',true,false,'always',10,false,[draft]);
      const original = document.querySelector('.original-text');
      if (!original || original.hidden !== (target==='en')) return 'source vanished while streams matched';
      snapshot(live.id,'live',true,false,'always',10,false,[{...draft,english:'Codex Live',korean:'Codex 실시간'}]);
      if (original!==document.querySelector('.original-text') || original.textContent!=='Codex Live'
          || document.querySelector('.caption-change')) return 'live append marked as correction';
      const liveText = (korean, at_ms=0) => snapshot(live.id,'live',true,false,'always',10,false,[{...draft,korean,at_ms}]);
      liveText('Codex');
      if (document.querySelector('.caption-change') || document.querySelector('.caption time').title) return 'live split marked as correction';
      liveText('시작은 15분', 3000);
      if (document.querySelector('.caption-change')) return 'live reflow marked as correction';
      liveText('시작은 16분', 3000);
      liveText('시작은 16분 후', 3000);
      if (!document.querySelector('.caption-change') || !document.querySelector('.caption-text').textContent.endsWith(' 후')) return 'live correction lost on append';
      if (!el('models-button').disabled || !el('microphone-input').disabled || !el('system-input').disabled
          || !el('microphone-options').disabled) return 'speech session controls unlocked';
      key('keydown','Digit2',mac ? {metaKey:true} : {ctrlKey:true});
      if (!el('return-local').hidden) return 'duplicate stop control';
      click('record-button');
      await flush();
      const actions = messages();
      if (actions.length!==1 || actions[0].type!=='stop') return 'speech stop or shortcut';
    }
    show();
    return 'ok';
  }

  async function checkEfforts(flush, messages) {
    const menu = el('translation-menu'), effort = el('translation-effort');
    const all = ['low','medium','high','xhigh','max','ultra'];
    const models = [
      {...codex[0],id:'codex:full',efforts:all,default_effort:'low',has_persistent:true},
      {...codex[1],id:'codex:fallback',efforts:['low','high'],default_effort:'high'},
      {...codex[2],id:'codex:one',efforts:['minimal']},
      {...codex[3],id:'codex:implicit',efforts:[]},
      {...codex[4],id:'codex:off',efforts:['none','minimal','new_level']},
      {...claude[0],id:'claude:test',efforts:all.slice(0,5)}
    ];
    const display = (extra = {}, selected = choices[1]) => show({priv:true,selected,models:{...model,active:'balanced'},
      extra:{items:[...choices,...models],...extra}});
    const button = item => document.querySelector('.translation-choice[data-id="' + item.id + '"]');
    const open = () => { click('models-button'); click('labs-tab'); };
    const levels = () => [...effort.options].filter(o=>!o.disabled).map(o=>o.value).join();
    close();
    display(); open();
    for (const [index,expected] of ['medium','high','minimal','','none','medium'].entries()) {
      const item = models[index];
      if (item.provider==='claude') filter('claude').click();
      button(item).click();
      if (effort.value!==expected || !effort.offsetHeight || effort.disabled!==(item.efforts.length<=1)
          || levels()!==(item.efforts.length ? item.efforts.join() : '') || el('review-details').open)
        return 'effort metadata mismatch for ' + item.id;
      if (!index) {
        const last = effort.options[effort.options.length-1];
        if (last.value!=='persistent' || !last.disabled || !last.text.includes('자막 미지원')) return 'persistent selectable';
        effort.value='persistent';
        click('confirm-translation');
        if (messages().length || !menu.open) return 'persistent dispatched';
      }
      click('back-to-choices');
    }
    filter('codex').click();
    button(models[0]).click();
    effort.value='ultra';
    click('confirm-translation');
    await flush();
    const selected = messages();
    if (selected.length!==1 || selected[0].effort!=='ultra') return 'effort not forwarded';
    display({approved:['codex']},choices[1]);
    open();
    const option = button(models[0]).parentElement.querySelector('.choice-options');
    if (option.textContent!=='울트라' || getComputedStyle(option).opacity==='0') return 'effort not visible on quick switch';
    button(models[0]).click();
    await flush();
    const quick = messages();
    if (quick.length!==1 || quick[0].effort!=='ultra' || quick[0].confirmed || quick[0].automatic)
      return 'per-model effort lost on quick switch';
    display({automatic:true,approved:['codex'],effort:'high'},models[0]);
    open(); button(models[0]).click();
    if (effort.value!=='high' || !el('auto-review').checked) return 'current effort masked by remembered value';
    display({notice:'연결 실패',consent_version:5});
    click('confirm-translation');
    if (menu.open || el('auto-review').checked || messages().length) return 'stale automatic effort after failure';
    display();
    open(); button(models[1]).click();
    display({items:choices});
    if (!menu.open || !el('translation-confirm').hidden || !document.activeElement.closest('#provider-actions')
        || messages().length) return 'missing provider left focus in hidden options';
    close();
    return 'ok';
  }

  async function checkPlatforms(flush, messages) {
    const windows = document.documentElement.dataset.desktop === 'windows';
    const linux = document.documentElement.dataset.desktop === 'linux';
    const manager = mac ? 'Finder' : windows ? '파일 탐색기' : '파일 관리자';
    const text = id => el(id).textContent.trim();
    const sendKey = (code, key, extra = {}) => document.dispatchEvent(new KeyboardEvent('keydown', {
      code, key, metaKey:mac, ctrlKey:!mac, bubbles:true, cancelable:true, ...extra
    }));
    const snapshot = data => window.cueReceive({ phase:'idle', models:model, captions:[], ...data });
    const session = { id:'s1', title:'제목', caption_count:1 };
    close();
    snapshot({phase:'stopped',library:{selected:session}});
    if (text('reveal-session') !== manager + '에서 보기') return 'archive file manager';
    for (const id of ['reveal-session','reveal-models']) {
      if (!el(id).title.includes(manager) || el(id).getAttribute('aria-label') !== el(id).title) return 'folder label ' + id;
    }
    await flush();
    messages();
    click('reveal-session');
    snapshot({library:{show:true,sessions:[session]}});
    sendKey('KeyF','ㄹ');
    if (document.activeElement !== el('library-search')) return 'non-Latin search';
    sendKey('KeyN','ㅜ');
    sendKey('Comma','，');
    await flush();
    if (messages().map(m=>m.type).join() !== 'reveal_session,prepare_session' || !el('settings-dialog').open)
      return 'non-Latin library shortcuts';
    if (el('refresh-status').hidden !== !mac || el('open-microphone-permissions').hidden !== linux ||
        !text('open-permissions').includes(mac ? '시스템 설정' : '소리 설정') ||
        windows && !text('open-microphone-permissions').includes('마이크 개인정보 설정') ||
        linux && !el('open-permissions').closest('.section-heading')) return 'platform audio settings';
    click('open-permissions');
    if (!linux) click('open-microphone-permissions');
    await flush();
    if (messages().map(m=>m.type).join() !== (linux ? 'open_permissions' : 'open_permissions,open_microphone_permissions'))
      return 'settings routes';
    window.cueSettingsUnavailable(true);
    if (el('settings-unavailable').hidden !== mac || !mac && !text('settings-unavailable').includes('열지 못'))
      return 'missing manual settings route';
    close();
    for (const mic of [true,false]) {
      const error = { phase:'live', action:mic ? 'microphone_permissions' : 'permissions',
        inputs:{ system:{enabled:mic,state:mic?'active':'error'}, microphone:{enabled:false,state:mic?'error':'off'} } };
      snapshot(error);
      const target = mac ? '시스템 설정' : windows && mic ? '마이크 개인정보 설정' : '소리 설정';
      if (text('recovery-button') !== target + ' 열기' || text('notice-text').includes('열지 못')) return 'recovery label';
      click('recovery-button');
      await flush();
      if (messages()[0]?.type !== (mic ? 'open_microphone_permissions' : 'open_permissions')) return 'recovery route';
      if (!mac) {
        window.cueSettingsUnavailable(mic);
        snapshot(error);
        if (!text('notice-text').includes('열지 못') || el('retry-input').hidden) return 'silent settings failure';
      }
    }
    snapshot({phase:'stopped',library:{can_save:true}});
    if (!el('save-session').title.includes(mac ? '⌘ ↵' : 'Ctrl + Enter') ||
        el('save-session').getAttribute('aria-keyshortcuts') !== (mac ? 'Meta+Enter' : 'Control+Enter')) return 'save shortcut';
    sendKey('NumpadEnter','한');
    await flush();
    if (messages()[0]?.type !== 'save_session') return 'save via physical Enter';

    show({phase:'idle',microphone:{...ptt, session:0, label:mac ? ptt.label : 'Ctrl+F6'}});
    click('microphone-options');
    if (!el('reset-key').title.includes(mac ? '오른쪽 Option' : 'F8')) return 'default hold key';
    if (mac && el('shortcut-retry').hidden) return 'missing Mac permission preflight';
    if (!mac && (text('mic-key') !== 'F8' || text('capture-key') !== 'F8' || !text('empty-instruction').includes('F8') ||
        text('shortcut-reason') || !el('shortcut-retry').hidden || text('mic-fast-hint').includes('녹음') ||
        text('shortcut-scope') !== '번역 시작 시 사용 범위 확인')) return 'stale portable assignment';
    show({microphone:{...ptt, label:'', reason:''}});
    if (text('shortcut-scope') !== '단축키 등록 확인 중' || !el('shortcut-retry').hidden) return 'pending hotkey';
    if (!mac) {
      const assigned = windows ? 'Maj+F8' : 'Ctrl+F6';
      show({microphone:{...ptt,key:'Shift+F8',label:assigned,scope:'global',reason:''}});
      if (text('mic-key') !== assigned || text('capture-key') !== assigned ||
          el('microphone-input').getAttribute('aria-keyshortcuts') !== (windows ? 'Shift+F8' : null)) return 'assigned trigger';
    }
    show();
    click('shortcut-retry');
    await flush();
    if (messages().map(m=>m.type).join() !== 'ptt_permission') return 'hold key retry';
    close();
    return 'ok';
  }

  async function checkHoldMeter(defaults, key) {
    const mic = el('microphone-input'), wave = mic.querySelector('.input-meter');
    const system = el('system-input').querySelector('.input-meter');
    const layout = () => JSON.stringify([mic, el('mic-key'), system].map(node => node.getBoundingClientRect()));
    const idleLayout = layout();
    const systemLevels = () => [...system.children].map(bar => bar.style.height).join();
    const held = (extra = {}) => show({microphone:{...defaults,held:true,...extra}});
    const flat = () => wave.offsetWidth && !wave.classList.contains('moving')
      && [...wave.children].every(bar => bar.offsetHeight === 2);
    const textOnly = status => !wave.offsetWidth && !wave.classList.contains('moving')
      && el('mic-feedback').offsetWidth && el('mic-feedback').textContent === status;

    key('keydown','F8');
    if (layout() !== idleLayout) return 'input layout shifted on press';
    micPeak(4096);
    if (!textOnly('눌림') || mic.getAttribute('aria-pressed') !== 'false') return 'mic preview started meter';
    held({state:'starting'});
    micPeak(4096);
    if (!textOnly('연결 중')) return 'mic meter before connection';
    held({signal:'waiting'});
    window.cueReceive({meter:'system',peak:1024});
    if (!system.classList.contains('moving') || !flat()) return 'system peak leaked to waiting mic';
    const levels = systemLevels();
    held();
    [0, 8, 32, NaN, Infinity].forEach(micPeak);
    if (!flat()) return 'invalid or silent peak moved mic';
    micPeak(512);
    if (systemLevels() !== levels) return 'mic peak changed system meter';
    if (layout() !== idleLayout) return 'input layout shifted when mic went live';
    if (!wave.classList.contains('moving') || el('mic-key').textContent !== 'F8'
        || mic.getAttribute('aria-keyshortcuts') !== 'F8' || mic.getAttribute('aria-describedby') !== 'microphone-input-state'
        || !mic.title.includes('입력 중') || !mic.title.includes('이 창에서만') || el('shortcut-scope').textContent !== '입력 중')
      return 'live mic lost shortcut, scope or status';
    for (let i = 0; i < 7; i++) micPeak(512);
    const steady = [...wave.children].map(bar => parseFloat(bar.style.height));
    if (new Set(steady).size !== 1 || steady[0] <= 2 || steady[0] > 4) return 'quiet constant peak exaggerated or pulsing';
    micPeak(32768);
    micPeak(65536);
    const max = parseFloat(wave.lastElementChild.style.height);
    if (max !== parseFloat(wave.lastElementChild.previousElementSibling.style.height) || max <= 8 || max > 12)
      return 'full-scale mic peak outside meter bounds';

    // A release can precede the host snapshot, and a final packet can arrive after either.
    key('keyup','F8');
    micPeak(4096);
    if (wave.classList.contains('moving')) return 'mic activity after key release';
    held({held:false,state:'active'});
    micPeak(4096);
    if (!system.classList.contains('moving') || systemLevels() !== levels) return 'mic release cleared system meter';
    if (layout() !== idleLayout) return 'input layout shifted on release';
    if (!textOnly('이 창에서만') || mic.getAttribute('aria-pressed') !== 'false'
        || el('shortcut-scope').textContent !== 'CueThread 창에서만 사용') return 'unheld active mic retained input';
    held();
    if (!flat()) return 'stale peak on next press';
    if ([...wave.children].some(bar => bar.getAnimations().length)) return 'mic reset kept a fading peak';
    micPeak(1024);
    if (!wave.classList.contains('moving') || [...wave.children].slice(0,-1).some(bar => bar.style.height !== '2px'))
      return 'previous mic history appeared on first peak';
    held({signal:'stalled'});
    micPeak(4096);
    if (!textOnly('신호 없음')) return 'stalled mic still moving';
    held({state:'error'});
    if (!textOnly('다시 연결')) return 'mic meter obscured retry';
    held();
    if (mac) {
      window.cueMicrophoneAccess('authorized',true);
      micPeak(4096);
      if (!textOnly('덮개 닫힘')) return 'meter on covered mic';
      window.cueMicrophoneAccess('authorized',false);
    }
    micPeak(2048);
    if (!wave.classList.contains('moving')) return 'mic meter did not recover';
    await new Promise(resolve => setTimeout(resolve,350));
    if (!flat()) return 'mic did not settle after silence';
    show({microphone:{...defaults,mode:'always'}});
    micPeak(512);
    if (!wave.offsetWidth || !wave.classList.contains('moving') || el('mic-key').offsetWidth) return 'always-on mic lost meter';
    held();
    if (!flat()) return 'always-on peaks leaked into press';
    micPeak(2048);
    show({microphone:{...defaults,mode:'always'}});
    if (!flat()) return 'held peaks leaked into always-on mic';
    return 'ok';
  }

  window.controlActions = async () => {
    const flush = async () => { for (let i=0; i<20; i++) await Promise.resolve(); };
    const key = (type, code, props = {}, target = document) => target.dispatchEvent(
      new KeyboardEvent(type, { code, key: code, bubbles: true, cancelable: true, ...props }));
    const pointer = type => el('microphone-input').dispatchEvent(new PointerEvent(type,
      { isPrimary:true, button:0, pointerId:7, bubbles:true, cancelable:true }));
    const defaults = { ...ptt, key:'F8', label:'F8' };
    const messages = () => sent.splice(0);
    const platformResult = await checkPlatforms(flush, messages);
    if (platformResult !== 'ok') return platformResult;
    close();
    show({microphone:defaults});
    await flush();
    messages();
    const mod = mac ? 'Meta' : 'Control';
    for (const id of ['settings-button','new-session','first-session','library-search','save-session','system-input','record-button']) {
      if (!el(id).getAttribute('aria-keyshortcuts')?.startsWith(mod + '+')) return 'shortcut ' + id;
      if (!mac && el(id).title.includes('⌘')) return 'Mac hint ' + id;
    }
    if (el('microphone-input').getAttribute('aria-keyshortcuts') !== 'F8') return 'hold key';
    key('keydown','F8'); key('keydown','F8',{repeat:true}); key('keyup','F8');
    pointer('pointerdown'); pointer('pointercancel'); pointer('pointerup');
    key('keydown','F8'); window.dispatchEvent(new Event('blur')); key('keyup','F8');
    key('keydown','F8',{ctrlKey:true}); key('keydown','F8',{isComposing:true});
    await flush();
    const holds = messages();
    if (holds.length !== 6 || holds.some((p,i)=>p.type!=='ptt_held' || p.session!==3 || p.held!==(i%2===0)
        || p.origin!==([2,3].includes(i)?'button':'window'))) return 'hold events ' + JSON.stringify(holds);
    show({ microphone:{...defaults,scope:'global'} });
    key('keydown','F8'); key('keyup','F8');
    key('keydown','Digit2',{key:'2',ctrlKey:!mac,metaKey:mac});
    key('keydown','Digit1',{key:'&',ctrlKey:!mac,metaKey:mac});
    key('keydown','Digit2',{key:'2',ctrlKey:mac,metaKey:!mac});
    await flush();
    const toggles = messages();
    if (toggles.map(x=>x.type).join() !== 'toggle_microphone,toggle_system') return 'platform dispatch';
    show({ microphone:{...defaults,key:'Shift+F8',label:'Shift+F8'} });
    pointer('pointerdown');
    key('keyup','ShiftLeft',{key:'Shift'});
    await flush();
    if (sent.length !== 1 || !messages()[0].held) return 'Shift interrupted a pointer press';
    pointer('pointerup');
    await flush();
    if (sent.length !== 1 || messages()[0].held) return 'pointer release';
    click('microphone-options'); click('capture-key');
    key('keydown','KeyQ');
    if (el('capture-key').getAttribute('aria-pressed')!=='true') return 'invalid binding';
    key('keydown','F9',{shiftKey:true});
    await flush();
    const binding = messages();
    if (binding.map(p=>p.type).join()!=='edit_ptt,set_ptt,edit_ptt' || binding[1].key!=='Shift+F9') return 'binding ' + JSON.stringify(binding);
    close();
    show({microphone:{...defaults,mode:'off'}});
    click('microphone-options');
    document.querySelector('[data-mic-mode=hold]').click();
    await flush();
    if (el('microphone-menu').open || messages()[0]?.mode !== 'hold') return 'hold menu blocked input';
    show({microphone:defaults});
    click('microphone-options');
    const meterResult = await checkHoldMeter(defaults, key);
    if (meterResult !== 'ok') return meterResult;
    await flush();
    if (messages().map(p=>p.held).join() !== 'true,false') return 'shortcut in mic settings';
    close();
    if (mac) {
      show();
      if (el('microphone-input').hasAttribute('aria-keyshortcuts')) return 'modifier-only ARIA';
      const mic = el('microphone-input');
      window.cueShortcutPreview(2, 'AltRight', true);
      window.cueShortcutPreview(3, 'ControlRight', true);
      if (mic.classList.contains('pressing')) return 'stale preview';
      window.cueShortcutPreview(3, 'AltRight', true);
      if (!mic.classList.contains('pressing') || el('mic-feedback').textContent !== '눌림'
          || mic.getAttribute('aria-pressed') !== 'false') return 'missing native preview';
      window.cueShortcutPreview(3, 'AltRight', false);
      if (mic.classList.contains('pressing') || messages().length) return 'native preview changed capture';
      key('keydown','AltRight',{altKey:true}); key('keydown','KeyX',{altKey:true}); key('keyup','AltRight');
      await new Promise(resolve=>setTimeout(resolve,110));
      if (messages().length) return 'modifier chord';
      for (const code of ['AltRight','']) {
        const props = {key:'Alt', location:2};
        key('keydown',code,{...props,altKey:true});
        if (!mic.classList.contains('pressing') || sent.length || el('mic-feedback').textContent !== '눌림')
          return 'modifier feedback delayed or audio started during grace period';
        await new Promise(resolve=>setTimeout(resolve,110));
        key('keyup',code,props);
        if (mic.classList.contains('pressing')) return 'stuck preview';
        const events = messages();
        if (events.map(p=>p.held).join() !== 'true,false' ||
            events.some(p=>p.type!=='ptt_held' || p.origin!=='window' || p.session!==3)) return 'right Option press ' + code;
      }
      key('keydown','AltLeft',{key:'Alt',location:1,altKey:true});
      await new Promise(resolve=>setTimeout(resolve,110));
      key('keyup','AltLeft',{key:'Alt',location:1});
      if (messages().length) return 'left Option triggered microphone';
      key('keydown','AltRight',{altKey:true});
      await new Promise(resolve=>setTimeout(resolve,110));
      key('keyup','',{key:'Alt'});
      if (messages().map(p=>p.held).join() !== 'true,false' || mic.classList.contains('pressing'))
        return 'modifier release without physical code';
      show({microphone:{...ptt, held:true, signal:'stalled'}});
      if (el('mic-feedback').textContent !== '신호 없음' || mic.dataset.holdState !== 'warning') return 'stalled mic hidden';
      show();
    }
    click('models-button');
    click('view-mt');
    if (document.querySelectorAll('.translation-choice').length!==3 || !el('translation-providers').hidden) return 'deduplication';
    if (el('model-destinations').querySelectorAll('button').length !== 1) return 'competing management links';
    click('manage-profiles');
    if (!el('models-dialog').open || el('setup-models').hidden || !el('setup-models').querySelector('.model-picker[data-id="balanced"]')) return 'recommended setup';
    click('model-installed');
    if (el('model-library').hidden || messages().length) return 'install management unavailable';
    close();
    show({priv:true});
    click('models-button');
    click('labs-tab');
    const query = el('translation-query');
    query.value = 'codex'; query.dispatchEvent(new Event('input'));
    if (document.querySelectorAll('.translation-choice').length !== 1) return 'search';
    key('keydown','Enter',{},query);
    await flush();
    if (el('translation-confirm').hidden || messages().length || !el('manual-review').checked
        || el('auto-review').checked || el('review-details').open) return 'unapproved selection';
    const effort = el('translation-effort');
    if (effort.value !== 'medium' || effort.selectedOptions[0].text!=='보통' || !effort.offsetHeight
        || effort.closest('details') || effort.getBoundingClientRect().bottom > el('review-modes').getBoundingClientRect().top
        || el('usage-checked') || el('external-options').textContent.includes('충전')) return 'effort hidden or wrong default';
    effort.value = 'low';
    click('confirm-translation');
    await flush();
    const selected = messages();
    if (selected.length!==1 || !selected[0].confirmed || selected[0].automatic || selected[0].id!=='codex:sample'
        || 'usage_checked' in selected[0] || selected[0].consent_version!==4 || selected[0].effort!=='low') return 'consent fields';
    click('models-button'); click('labs-tab');
    document.querySelector('.translation-choice').click();
    if (el('review-details').open || effort.value !== 'low') return 'stored effort lost';
    click('auto-review');
    if (el('confirm-translation').innerText!=='자동 번역 켜기' || !el('external-scope').textContent.includes('기기에서 번역')
        || el('external-scope').textContent.includes('재번역') || el('automatic-limit').hidden)
      return 'automatic scope missing';
    click('manual-review');
    if (el('confirm-translation').innerText.includes('자동') || !el('external-scope').textContent.includes('다시 번역')
        || !el('automatic-limit').hidden)
      return 'manual scope missing';
    click('auto-review');
    await flush();
    if (messages().length) return 'switching scope transmitted without consent';
    click('confirm-translation');
    await flush();
    const automatic = messages();
    if (automatic.length!==1 || !automatic[0].confirmed || !automatic[0].automatic || automatic[0].id!=='codex:sample'
        || automatic[0].effort!=='low' || automatic[0].consent_version!==4) return 'automatic consent';
    show({priv:true,selected:remote[1],extra:{connecting:'claude'}});
    if (!document.querySelector('.review-translation').disabled) return 'review while connecting';
    click('models-button');
    click('labs-tab');
    document.querySelector('.translation-choice').click();
    click('auto-review');
    show({priv:true,phase:'error',extra:{consent_version:5}});
    if (el('translation-menu').open || el('auto-review').checked) return 'stale consent';
    click('confirm-translation');
    await flush();
    if (messages().length) return 'stale confirmation dispatched';
    show({priv:true,selected:remote[1]});
    if (document.querySelector('.review-translation').textContent.trim()!=='Codex로 다시 번역') return 'Codex action label';
    document.querySelector('.review-translation').click();
    click('return-local');
    await flush();
    const actions=messages();
    if (actions.length!==2 || actions[0].type!=='review_translation' || actions[0].caption!=='21'
        || actions[0].version!=='15' || actions[1].id!==choices[2].id) return 'review or local switch';
    show({priv:true,selected:remote[1],reviewedBy:remote[1].id});
    const done = document.querySelector('.review-translation');
    done.click();
    await flush();
    if (!done.disabled || !done.textContent.includes('완료') || messages().length) return 'resubmitted completed review';
    show({priv:true,selected:remote[0],reviewedBy:remote[1].id});
    if (document.querySelector('.review-translation').disabled) return 'cannot review with a different model';
    if (document.querySelector('.review-translation').textContent.trim()!=='Claude로 다시 번역') return 'Claude action label';
    show({priv:true,selected:remote[1],locale:'en'});
    if (document.querySelector('.review-translation').textContent.trim()!=='Retranslate with Codex') return 'English action label';
    show({priv:true,selected:remote[1],locale:'ko'});
    for (const check of [checkInitialFocus, checkModelIdentity, checkComponents, checkCatalog, checkDiscovery,
      checkManagedConnection, checkAntigravity, checkLabsPermissions, checkEfforts, checkSpeech]) {
      const result = await check(flush, messages, key);
      if (result !== 'ok') return result;
    }
    return 'ok';
  };
})();
