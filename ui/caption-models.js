'use strict';

// Both the popover and the full installer work with complete catalog pairs.
// Never construct a profile id from a model name or from the displayed preset.
const captionModels = (() => {
  const recognizer = p => p.qwen || p.asr;
  const translator = p => p.hy || p.translation;
  const supported = p => p.available && p.suitability !== 'unsupported' && !p.failed;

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
    const latency = p => Number.isFinite(p.final_ms) && p.final_ms >= 0 ? p.final_ms : Infinity;
    others.sort((a, b) => latency(a) - latency(b));
    return { installed, components, primary, extra, others };
  }

  // The installer decides what can be deleted. Never offer a confirmation
  // unless every key in its preview has a visible model name.
  function validPreview(token, keys, components) {
    return typeof token === 'string' && /^[a-f0-9]{64}$/.test(token) &&
      Array.isArray(keys) && keys.length > 0 &&
      keys.every(key => components.some(p => p.id === key && p.name));
  }
  const removable = p => p?.installed && p.removable && validPreview(p.removal_token, p.removal_parts, parts(p));
  const clearable = (models, components) => models.clear_bytes > 0 &&
    validPreview(models.clear_token, models.clear_keys, components);

  function selectionAfterRemoval(models, affected, remaining) {
    // A quick pick relies on the saved default, even when both use the same recognizer.
    if (affected.includes(models.active)) {
      if (!remaining.length) return uiText('다시 번역하려면 자막 구성을 설치해야 합니다.');
      return models.current && !affected.includes(models.current)
        ? uiText('기본 구성이 삭제됩니다. 다음 번역 전에 사용할 구성을 다시 선택하세요.')
        : uiText('다음 번역을 시작하려면 다른 구성을 선택하세요.');
    }
    const base = remaining.find(p => p.id === models.active);
    return base && affected.includes(models.current) ? '‘' + base.name + uiText('’ 구성으로 돌아갑니다.') : '';
  }

  function removalPlan(models, id) {
    if (id === 'partials') {
      const { keys, bytes, token } = models.partials || {};
      if (!keys?.length || !bytes || !token) return null;
      const profiles = [...models.profiles, models.speaker_profile].filter(Boolean);
      const files = new Map(profiles.flatMap(parts).map(p => [p.id, p]));
      const components = keys.map(key => files.get(key));
      if (components.some(p => !p)) return null;
      return {
        id, keys, components, bytes, token, command: 'clear_partials',
        title: uiText('미완료 다운로드를 삭제할까요?'), confirm: uiText('삭제'),
        info: uiText('설치한 모델은 유지됩니다. 삭제한 파일은 다음에 처음부터 다시 받아야 합니다.')
      };
    }
    const bulk = id === null;
    const speaker = id === 'speaker';
    const profile = speaker ? models.speaker_profile : models.profiles.find(p => p.id === id);
    if (!bulk && !removable(profile)) return null;
    const components = bulk ? inventory(models) : parts(profile);
    if (bulk && !clearable(models, components)) return null;
    const keys = bulk ? models.clear_keys : profile.removal_parts;
    const affected = bulk ? models.clear_profiles || [] : [id, ...(profile.removal_affects || [])];
    const remaining = models.profiles.filter(p => p.installed && !affected.includes(p.id));
    const info = [];
    if (speaker) {
      info.push(uiText('화자를 다시 구분하려면 이 모델을 설치해야 합니다.'));
    } else {
      info.push(selectionAfterRemoval(models, affected, remaining));
      if (bulk) {
        if (components.some(p => !keys.includes(p.id))) info.push(uiText('이전 버전의 원본 파일은 유지됩니다.'));
      } else {
        for (const part of components) {
          if (keys.includes(part.id)) continue;
          const shared = remaining.filter(p => parts(p).some(other => other.id === part.id));
          if (shared.length) {
            const name = shared[0].name;
            part.note = shared.length === 1
              ? uiPhrase('‘{name}’에서도 사용', 'Also used by “{name}”', { name })
              : uiPhrase('‘{name}’ 외 {others}에서 사용', 'Also used by “{name}” and {others}', {
                name, others: uiCount(shared.length - 1, '{n}개 구성', 'other preset', 'other presets')
              });
          }
        }
        const impact = affected.slice(1).map(key => models.profiles.find(p => p.id === key)?.name || key);
        if (impact.length) info.push(uiText('다시 설치해야 하는 구성 · ') + impact.slice(0, 3).join(', ') +
          (impact.length > 3 ? uiText(' 외 ') + (impact.length - 3) + uiText('개') : ''));
      }
      if (models.speaker_profile?.installed) components.push(...parts(models.speaker_profile));
    }
    return {
      id, keys, components, info: info.filter(Boolean).join('\n'),
      title: bulk ? uiText('음성 인식·번역 모델을 삭제할까요?') : speaker
        ? uiPhrase('‘{name}’ 모델을 삭제할까요?', 'Remove the “{name}” model?', { name: profile.name })
        : uiPhrase('‘{name}’ 구성을 삭제할까요?', 'Remove the “{name}” preset?', { name: profile.name }),
      confirm: bulk ? uiText('일괄 삭제') : speaker ? uiText('모델 삭제') : uiText('구성 삭제'),
      command: bulk ? 'clear_models' : id === models.active ? 'remove_current_profile' : 'remove_profile',
      token: bulk ? models.clear_token : profile.removal_token,
      bytes: bulk ? models.clear_bytes : profile.removal_bytes
    };
  }

  function recognitionPair(models, key) {
    const matches = models.profiles.filter(p => recognizer(p) === key);
    const usable = matches.filter(supported);
    const choices = usable.length ? usable : matches;
    const reuse = id => {
      const other = models.profiles.find(p => p.id === id);
      return other && choices.find(p => translator(p) === translator(other));
    };
    const current = reuse(models.current);
    if (current) return { profile: current, reason: uiText('사용 중인 번역 모델을 유지합니다.') };
    const installed = choices.find(p => p.installed) || choices.find(p => p.mt_installed);
    if (installed) return { profile: installed, reason: uiText('설치된 번역 모델을 선택했습니다.') };
    const recommended = reuse(models.recommended);
    if (recommended) return { profile: recommended, reason: uiText('추천 구성의 번역 모델을 선택했습니다.') };
    return { profile: choices[0], reason: uiText('호환되는 번역 모델을 선택했습니다.') };
  }

  function options(part, state, { enoughSpace, size, space, modelLocked, busy }) {
    const { models, translations, phase } = state;
    const current = models.profiles.find(p => p.id === models.current);
    if (!current || !part || !Array.isArray(translations?.items)) return [];
    const asr = part === 'asr';
    const profiles = asr
      ? [...new Set(models.profiles.map(recognizer))].map(key => recognitionPair(models, key).profile)
      : models.profiles.filter(p => recognizer(p) === recognizer(current));
    const installed = new Map(translations.items.filter(item => item.provider === 'local')
      .map(item => [item.id, item]));

    return profiles.map(p => {
      const selected = p.id === current.id;
      // Only the host's validated local choices may be hot-swapped while live.
      const quick = !asr && installed.get('local:' + p.hy);
      const command = quick ? 'select_translation' : p.installed ? 'activate_profile'
        : phase === 'live' ? 'download_models' : 'install_models';
      const downloading = command === 'download_models';
      const changedPair = asr && translator(current) !== translator(p);
      const warning = p.load_warning || (p.content_warning && p.suitability_reason) ||
        (quick ? quick.warning : p.suitability === 'possible_lag' && (p.suitability_reason || uiText('자막이 늦어질 수 있습니다.')));
      let blocked = '';
      if (!selected) {
        if (!supported(p)) blocked = p.failed ? uiText('확인 필요') : uiText('사용 불가');
        else if (!quick && busy) blocked = uiText('작업 중');
        else if (!quick && modelLocked(command, p.id)) blocked = uiText('중지 후 변경');
        else if (!p.installed && !enoughSpace(p)) blocked = uiText('공간 부족');
        else if (!asr && p.installed && !quick) blocked = uiText('확인 필요');
      }
      const needsFiles = !p.installed && !quick;
      const amount = Number.isFinite(p.download_bytes) && p.download_bytes > 0 && size(p.download_bytes);
      const detail = selected ? uiText('현재 선택') : blocked || (needsFiles
        ? (downloading ? uiText('받기') : uiText('설치')) + (amount ? ' ' + amount : '') : uiText('설치됨'));
      const consequences = [
        needsFiles && space(p),
        downloading && uiText('파일만 받습니다. 번역을 중지한 뒤 적용할 수 있습니다.'),
        !downloading && changedPair && uiPhrase('{role} 모델도 {model}로 변경됩니다.',
          'The translation model will also switch to {model}.', { role: uiText('한국어 번역'), model: p.translation }),
        !downloading && warning
      ].filter(Boolean);
      return {
        id: quick ? quick.id : 'profile:' + p.id,
        provider: 'local', profile: p.id, command, selected, blocked, detail, load_warning: p.load_warning,
        name: asr ? p.asr : p.translation, preset: quick?.preset || p.name, warning, content_warning: p.content_warning,
        confirm: consequences.join('\n'),
        action: downloading ? uiText('미리 받기') : needsFiles ? uiText('설치 후 사용') : uiText('이 모델 사용')
      };
    });
  }

  return { recognizer, translator, parts, library, removable, clearable, removalPlan, recognitionPair, options };
})();
