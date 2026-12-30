'use strict';

// Both the popover and the full installer work with complete catalog pairs.
// Never construct a profile id from a model name or from the displayed preset.
const captionModels = (() => {
  const recognizer = p => p.qwen || p.asr;
  const translator = p => p.hy || p.translation;
  const supported = p => p.available && p.suitability !== 'unsupported' && !p.failed;
  // Keep warnings when a model file changes, but retire its old timings.
  const measurement = (p, key) => !p.expired && Number.isFinite(p[key]) && p[key] >= 0 ? p[key] : null;
  const inUse = (models, p) => models.current && (p.id === models.current || p.id === models.active);
  // A recommendation never grants permission to switch the installed files.
  // Only legacy pairs, which have no access field, can use quick switches.
  const requiresActivation = p => p?.access !== undefined;
  const directOnly = p => requiresActivation(p) && p.access !== 'eligible';
  const accessLabel = p => p?.access === 'experimental' ? uiPhrase('시험용', 'Experimental') : '';
  const untested = p => !p.installed || p.expired || typeof p.slow !== 'boolean';
  const testFirst = (models, p) => !!p && !inUse(models, p) &&
    (p.test_first || p.manual_test || p.expired || p.id === models.trial ||
      (requiresActivation(p) && (p.test_first !== false || untested(p))));
  const untestedDeferred = p => p?.test_deferred && (p.test_first || untested(p));
  const testBlocked = (models, p) => !!p?.test_blocked && testFirst(models, p);
  const needsTest = (models, p) => p.needs_review || testFirst(models, p) || (untestedDeferred(p) && !inUse(models, p));
  const canActivate = (models, p) => supported(p) && !needsTest(models, p);

  function loadStatus(models, profile) {
    if (!profile || profile.id === 'speaker') return;
    if (profile.test_blocked) {
      return {
        label: uiPhrase('메모리 부족', 'Insufficient RAM'),
        message: testFirst(models, profile)
          ? uiText('이 컴퓨터의 전체 메모리가 검사 기준보다 적습니다. 더 작은 구성을 선택하세요.')
          : uiPhrase('이 컴퓨터의 전체 메모리가 부족해 성능을 다시 측정할 수 없습니다.',
            'This computer doesn’t have enough RAM to run the test again.')
      };
    }
    const free = models.available_memory;
    if (profile.memory_bytes && free === null) {
      return { label: uiText('확인 필요'), message: uiText('현재 메모리 여유나 CPU 부하를 확인할 수 없습니다.') };
    }
    if (Number.isFinite(free) && free < profile.memory_bytes) {
      const memory = Math.ceil((profile.memory_bytes - free) * 10 / 2 ** 30) / 10 + ' GiB';
      return {
        label: uiText('메모리 여유 적음'),
        message: uiPhrase('다른 앱을 닫아 메모리 여유를 약 {memory} 더 확보한 뒤 다시 분석하세요.',
          'Close other apps to free up about {memory} more RAM, then check again.', { memory })
      };
    }
    const message = models.resource_warning || profile.load_warning;
    if (message && typeof message === 'string') return { label: uiText('지연 주의'), message };
  }

  function parts(profile) {
    if (profile.id === 'speaker') {
      return [{ role: 'speaker', label: uiText('화자 구분'), id: 'speaker', name: profile.model_name,
        installed: profile.installed, bytes: profile.installed_bytes }];
    }
    return [
      { role: 'asr', label: uiText('음성 인식'), id: recognizer(profile), name: profile.asr,
        installed: profile.asr_installed ?? profile.installed, bytes: profile.asr_bytes },
      { role: 'mt', label: uiText('한국어 번역'), id: translator(profile), name: profile.translation,
        installed: profile.mt_installed ?? profile.installed, bytes: profile.mt_bytes }
    ];
  }

  // A setup counts each file in full. A download only counts missing bytes.
  // Keep inventory and removal sizes on the original, shared catalog records.
  function setupPlan(models, profile, offer, choice) {
    if (!profile || profile.id === 'speaker') return profile;
    const speaker = models.speaker_profile;
    const pair = profile.installed_bytes || profile.asr_bytes + profile.mt_bytes;
    const plan = { ...profile, installed_bytes: pair };
    if (!speaker) return plan;
    // A download-only action stages just the recognition and translation files.
    if (offer && !profile.test_deferred && !profile.installed && models.speaker_offer && speaker.available && !speaker.installed) {
      plan.tight = Number.isFinite(models.free_bytes) && models.free_bytes < profile.required_bytes + speaker.download_bytes;
      plan.include = !plan.tight && (choice ?? !!models.speaker_default);
      if (plan.include) {
        plan.download_bytes += speaker.download_bytes;
        plan.required_bytes += speaker.download_bytes;
        if (speaker.partial_bytes) plan.partial_bytes = (profile.partial_bytes || 0) + speaker.partial_bytes;
      }
    }
    if (plan.include || (speaker.installed && !speaker.needs_retry && models.speaker_enabled !== false)) {
      plan.installed_bytes += speaker.installed_bytes;
      plan.speaker_name = speaker.model_name;
    }
    return plan;
  }

  // A catalog entry is a combination, not an installed file. A recognizer can
  // remain on disk even when none of its compatible translators are installed.
  function inventory(models) {
    const byRole = { asr: new Map(), mt: new Map() };
    for (const profile of models.profiles) {
      for (const part of parts(profile)) {
        if (!part.installed || !part.id) continue;
        const group = byRole[part.role];
        if (!group.has(part.id)) group.set(part.id, part);
        const component = group.get(part.id);
        if (profile.id === models.current) component.selected = true;
        if (profile.id === models.active) component.base = true;
      }
    }
    return Object.values(byRole).flatMap(group =>
      [...group.values()].sort((a, b) => Number(!!b.selected) - Number(!!a.selected)));
  }

  function library(models) {
    const installed = models.profiles.filter(p => p.installed);
    const components = inventory(models);
    // Pin a quick pick before the saved default. A sole unselected pair can
    // still show its files, but only models.current earns the selection badge.
    const primary = installed.find(p => p.id === models.current) ||
      installed.find(p => p.id === models.active) || (installed.length === 1 ? installed[0] : null);
    const pair = primary ? parts(primary) : [];
    const extra = components.filter(file => !pair.some(p => p.role === file.role && p.id === file.id));
    const others = installed.filter(p => p !== primary);
    // Keep unmeasured combinations in catalog order after measured ones.
    const latency = p => measurement(p, 'final_ms') ?? Infinity;
    others.sort((a, b) => latency(a) - latency(b));
    return { installed, components, primary, extra, others };
  }

  // Bind the labels in the picker to the store's inventory. A missing or
  // unrecognized component must never become an unnamed deletion target.
  const tokenValid = token => typeof token === 'string' && /^[a-f0-9]{64}$/.test(token);
  function cleanupItems(models) {
    const { components, revision } = models.component_removal || {};
    if (!tokenValid(revision) || !Array.isArray(components) ||
        components.some(item => !item?.key || !Array.isArray(item.affected) || typeof item.reason !== 'string')) return [];
    const files = inventory(models);
    if (models.speaker_profile?.installed) {
      const [speaker] = parts(models.speaker_profile);
      speaker.selected = !!models.current && models.speaker_enabled !== false && !models.speaker_profile.needs_retry;
      files.push(speaker);
    }
    const byId = new Map(components.map(item => [item.key, item]));
    if (byId.size !== components.length || files.length !== byId.size) return [];
    for (const file of files) {
      const item = byId.get(file.id);
      if (!file.name || !Number.isSafeInteger(file.bytes) || file.bytes <= 0 ||
          item?.bytes !== file.bytes) return [];
      file.reason = uiText(item.reason);
      file.presets = item.affected.length;
    }
    return files;
  }

  function partialPlan(models) {
    const { keys, bytes, token } = models.partials || {};
    if (!Array.isArray(keys) || !keys.length || new Set(keys).size !== keys.length ||
        !Number.isSafeInteger(bytes) || bytes <= 0 || !tokenValid(token)) return null;
    const profiles = [...models.profiles, models.speaker_profile].filter(Boolean);
    const files = new Map(profiles.flatMap(parts).map(p => [p.id, p]));
    const components = keys.map(key => files.get(key));
    if (components.some(p => !p?.name)) return null;
    return {
      components, keys, bytes, token, command: 'clear_partials',
      title: uiText('미완료 다운로드를 삭제할까요?'), confirm: uiText('삭제'),
      info: uiText('설치한 모델은 유지됩니다. 삭제한 파일은 다음에 처음부터 다시 받아야 합니다.')
    };
  }

  // The host issues one confirmation token for the exact selection. A late
  // response for a previous checkbox state cannot enable the remove button.
  function removalPlan(models, keys) {
    const preview = models.removal_preview;
    if (!keys.length || !tokenValid(preview?.token) || preview.revision !== models.component_removal?.revision ||
        preview.current === undefined || (preview.current ?? '') !== (models.current ?? '') ||
        !Array.isArray(preview.keys) || keys.length !== preview.keys.length || !Array.isArray(preview.affected) ||
        keys.some((key, i) => key !== preview.keys[i] || (i && key <= keys[i - 1]))) return null;
    const components = cleanupItems(models).filter(item => keys.includes(item.id));
    if (components.length !== keys.length || components.some(item => item.reason) ||
        components.reduce((n, item) => n + item.bytes, 0) !== preview.bytes) return null;
    const installed = models.profiles.filter(p => p.installed);
    const affected = installed.filter(p => preview.affected.includes(p.id));
    if (affected.length !== preview.affected.length ||
        installed.some(p => affected.includes(p) !== parts(p).some(part => keys.includes(part.id)))) return null;
    const baseLost = preview.affected.includes(models.active);
    const currentLost = preview.affected.includes(models.current);
    const remaining = installed.filter(p => !affected.includes(p));
    const ready = remaining.filter(p => canActivate(models, p));
    const notes = [];
    if (baseLost || (!remaining.length && affected.length)) {
      notes.push(!remaining.length ? uiText('다음 번역 전에 모델을 다시 설치하세요.') :
        !ready.length ? uiPhrase('남은 구성은 바로 사용할 수 없습니다. 추천 구성에서 다른 모델을 확인하세요.',
          'The remaining presets aren’t ready to use. Check Suggested for other options.') :
        models.current && !currentLost ? uiText('기본 구성이 삭제됩니다. 다음 번역 전에 사용할 구성을 다시 선택하세요.') :
          uiText('다음 번역을 시작하려면 다른 구성을 선택하세요.'));
    } else if (currentLost) {
      const base = ready.find(p => p.id === models.active);
      notes.push(base ? uiPhrase('‘{name}’ 구성으로 돌아갑니다.', 'The “{name}” preset will be restored.', { name: base.name })
        : uiText('다음 번역을 시작하려면 다른 구성을 선택하세요.'));
    } else if (models.current && !models.unsupported && !models.retest_required &&
        ready.some(p => p.id === models.current)) {
      notes.push(uiText('현재 구성으로 계속 번역할 수 있습니다.'));
    }
    if (keys.includes('speaker')) notes.push(models.speaker_enabled === false ?
      uiText('화자를 다시 구분하려면 이 모델을 설치해야 합니다.') : uiText('모든 구성에서 화자 구분이 꺼집니다.'));
    const n = keys.length;
    const role = components[0].role === 'mt' ? uiText('번역') : components[0].label;
    return {
      components, keys, token: preview.token, bytes: preview.bytes, command: 'remove_model_components',
      active: models.active, current: models.current, affected: affected.map(p => p.name),
      warning: baseLost || currentLost || !!(affected.length && !remaining.length),
      info: notes.join(' '),
      title: n === 1 ? uiPhrase('{role} 모델을 삭제할까요?', 'Remove this model?', { role })
        : uiPhrase('모델 {n}개를 삭제할까요?', 'Remove {n} models?', { n }),
      confirm: n === 1 ? uiPhrase('모델 삭제', 'Remove model') : uiPhrase('모델 {n}개 삭제', 'Remove {n} models', { n })
    };
  }

  // Only compare the published variant in the host's catalog. The fixed sample
  // results never feed the local speed test or determine the current selection.
  function comparison(part, info, fixedEnglish = false) {
    const item = { ...part, family: '' };
    if (typeof info?.family === 'string' && info.family && typeof info.variant === 'string' && info.variant) {
      item.family = info.family;
      item.name = info.variant;
    }
    const { metric, reference, values, totals, environment, runtime_sha256 } = info?.benchmark || {};
    const fixedSpeech = metric === 'asr' && fixedEnglish;
    const count = fixedSpeech ? 1 : 2;
    if (metric !== part.role || !['asr', 'mt'].includes(metric) ||
        (reference === 'speech-en-fixed-v1') !== fixedSpeech ||
        typeof runtime_sha256 !== 'string' || !/^[0-9a-f]{64}$/.test(runtime_sha256) ||
        typeof reference !== 'string' || !reference.trim() || typeof environment !== 'string' || !environment.trim() ||
        !Array.isArray(totals) || totals.length !== count || totals.some(n => !Number.isSafeInteger(n) || n <= 0) ||
        !Array.isArray(values) || values.length !== count || values.some((n, i) => !Number.isFinite(n) || n < 0 ||
          (metric === 'mt' && (!Number.isInteger(n) || n > totals[i])))) return item;
    item.reference = reference;
    item.runtime_sha256 = runtime_sha256;
    item.environment = environment;
    item.values = values.slice(0, fixedEnglish ? 1 : count).map((value, i) => {
      const total = totals[i];
      if (metric === 'asr') {
        const text = value.toFixed(2) + '%';
        return { text, total, description: uiPhrase('{text} (음성 {total}개)', '{text} ({total} clips)', { text, total }) };
      }
      return { text: value + '/' + total, total, description: uiPhrase('검사 {total}개 중 {value}개 통과',
        '{value} of {total} checks passed', { value, total }) };
    });
    return item;
  }

  // The picker has one legend. Don't let row order decide which sample it describes.
  function sharedSample(items) {
    const sample = items.find(item => item.values);
    if (!sample) return;
    return items.every(item => !item.values || (item.role === sample.role && item.reference === sample.reference &&
      item.environment === sample.environment && item.runtime_sha256 === sample.runtime_sha256 &&
      item.values.length === sample.values.length && item.values.every((v, i) => v.total === sample.values[i].total)))
      ? sample : undefined;
  }

  const searchTerms = query => query.trim().toLowerCase().split(/\s+/);

  const matchesTerm = (name, term) => /^\d+(?:\.\d+)?b$/.test(term)
    ? name.startsWith(term) || name.includes(' ' + term) : name.includes(term);

  function searchProfiles(models, query) {
    const terms = searchTerms(query);
    if (!terms[0]) return models.profiles;
    const describe = (key, label) => {
      const info = models.component_info?.[key];
      return [label, info?.family, info?.variant, info?.publisher, info?.runtime, info?.precision].join(' ').toLowerCase();
    };
    const rows = models.profiles.map(profile => {
      const speech = describe(recognizer(profile), profile.asr);
      const translation = describe(translator(profile), profile.translation);
      const name = [profile.name, accessLabel(profile), speech, translation].join(' ').toLowerCase();
      return { profile, speech, translation, name };
    });
    // Resolve the role before filtering. A missing Medium Q8 must not turn
    // into Medium Q5 + Q8, and 7B must not match a 1.7B recognizer.
    const fields = terms.map(term => {
      if (/^i?q\d/.test(term)) return 'precision';
      const speech = rows.some(row => matchesTerm(row.speech, term));
      const translation = rows.some(row => matchesTerm(row.translation, term));
      return speech === translation ? '' : speech ? 'speech' : 'translation';
    });
    const isRole = field => field === 'speech' || field === 'translation';
    let role = fields.find(isRole);
    const filters = terms.map((term, i) => {
      if (isRole(fields[i])) role = fields[i];
      return { term, field: fields[i] === 'precision' && role ? role : 'name' };
    });
    return rows.filter(row => filters.every(({ field, term }) => matchesTerm(row[field], term))).map(row => row.profile);
  }

  function recognitionPair(models, key, preferred, candidates = models.profiles) {
    const matches = candidates.filter(p => recognizer(p) === key);
    const available = matches.filter(p => supported(p) && !testBlocked(models, p));
    const usable = available.filter(p => !p.needs_review);
    const choices = usable.length ? usable : available.length ? available : matches;
    const reuse = id => {
      const other = models.profiles.find(p => p.id === id);
      return other && choices.find(p => translator(p) === translator(other));
    };
    const picked = preferred && choices.find(p => translator(p) === preferred);
    if (picked) return { profile: picked, reason: '' };
    const current = reuse(models.current);
    if (current) return { profile: current, reason: uiText('사용 중인 번역 모델을 유지합니다.') };
    const installed = choices.find(p => p.installed) || choices.find(p => p.mt_installed);
    if (installed) return { profile: installed, reason: uiText('설치된 번역 모델을 선택했습니다.') };
    const recommended = reuse(models.recommended);
    if (recommended) return { profile: recommended, reason: uiText('추천 구성의 번역 모델을 선택했습니다.') };
    return { profile: choices[0], reason: uiText('호환되는 번역 모델을 선택했습니다.') };
  }

  const translationChange = p => uiPhrase('이 구성을 사용하면 번역 모델도 {model}로 바뀝니다.',
    'Using this setup will also switch translation to {model}.', { model: p.translation });

  function options(part, { models, phase }, { choices, enoughSpace, size, space, modelLocked, busy }) {
    const current = models.profiles.find(p => p.id === models.current);
    if (!current || !part) return [];
    const asr = part === 'asr';
    const profiles = asr
      ? [...new Set(models.profiles.map(recognizer))].map(key => recognitionPair(models, key).profile)
      : models.profiles.filter(p => recognizer(p) === recognizer(current));

    return profiles.map(p => {
      const selected = p.id === current.id;
      // Only the host's validated local choices may be hot-swapped while live.
      // A checked pair with an access level still needs a choice in setup.
      const needsReview = needsTest(models, p);
      const explicit = !selected && requiresActivation(p);
      const choice = !asr && !needsReview && !explicit && choices.get('local:' + p.hy);
      const quick = choice?.provider === 'local' && choice;
      const review = (needsReview || explicit) && phase !== 'live';
      const command = quick ? 'select_translation' : review ? 'review_profile' : p.installed ? 'activate_profile'
        : phase === 'live' ? 'download_models' : 'install_models';
      const downloading = command === 'download_models';
      const changedPair = asr && translator(current) !== translator(p);
      const load = loadStatus(models, p);
      const warning = (p.content_warning && p.suitability_reason) || load?.message ||
        (quick ? quick.warning : (p.suitability === 'possible_lag' || p.warning_token) &&
          (p.suitability_reason || uiText('자막이 늦어질 수 있습니다.')));
      let blocked = '';
      if (!selected) {
        if (!supported(p)) blocked = p.failed ? uiText('확인 필요') : uiText('사용 불가');
        else if (testBlocked(models, p)) blocked = load.label;
        else if (!quick && busy) blocked = uiText('작업 중');
        else if (!quick && modelLocked(command, p.id)) blocked = uiText('중지 후 변경');
        else if (!p.installed && !enoughSpace(p)) blocked = uiText('공간 부족');
        else if (!asr && p.installed && !quick && !review) blocked = uiText('확인 필요');
      }
      const needsFiles = !p.installed && !quick;
      const amount = Number.isFinite(p.download_bytes) && p.download_bytes > 0 && size(p.download_bytes);
      const reviewLabel = needsReview ? uiPhrase('검사 후 선택', 'Test before use') : uiPhrase('구성 확인', 'Review setup');
      const detail = selected ? uiText('현재 선택') : blocked || (review ? reviewLabel : needsFiles
        ? (downloading ? uiText('받기') : uiText('설치')) + (amount ? ' ' + amount : '') : uiText('설치됨'));
      const consequences = [
        needsFiles && space(p),
        downloading && uiText('파일만 받습니다. 번역을 중지한 뒤 적용할 수 있습니다.'),
        !downloading && changedPair && translationChange(p),
        !downloading && warning
      ].filter(Boolean);
      const name = asr ? p.asr : p.translation;
      const preset = quick?.preset || p.name;
      const access = accessLabel(p);
      // The profile ID and full pair name can include the other model's precision.
      const keywords = [name, access, asr ? recognizer(p) : translator(p), p.preset ? preset : ''];
      return {
        id: quick ? quick.id : 'profile:' + p.id,
        provider: 'local', profile: p.id, command, selected, blocked, detail, load, warning_token: p.warning_token,
        name, preset, access, keywords: keywords.join(' ').toLowerCase(),
        warning, content_warning: p.content_warning,
        confirm: review ? '' : consequences.join('\n'),
        action: downloading ? uiText('미리 받기') : needsFiles ? uiText('설치 후 사용') : uiText('이 모델 사용')
      };
    });
  }

  return { recognizer, translator, parts, setupPlan, measurement, comparison, sharedSample, library, cleanupItems, partialPlan, removalPlan,
    searchTerms, matchesTerm, searchProfiles, recognitionPair, translationChange, directOnly, requiresActivation, accessLabel, testFirst, testBlocked, untestedDeferred, canActivate, loadStatus, options };
})();
