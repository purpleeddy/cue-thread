// From the repository root, xcrun swift -suppress-warnings tests/ui/test_setup.swift [snapshot-directory]
// Pass --wk for the WKWebView layout matrix or --layout for the in-process WebView fallback.
// Use --wk --pressure to run only the macOS, Windows and Linux catalog and test-resume scenarios.
// Use --wk --reports=<directory> to replay fresh.json and installed.json from --model-report
// (empty store, then the three experimental Whisper models and Hy-MT3 1.8B Q4, untested).
// Add --fresh-only when checking a clean package without any model files.
// Use --executable=<path> to verify that the tested UI is embedded in the package.
// All messages go to a local array. No native commands or downloads run.
import Cocoa
import WebKit

let application = NSApplication.shared
var currentCase = "loading"
let reports = CommandLine.arguments.first(where: { $0.hasPrefix("--reports=") }).map {
  URL(fileURLWithPath: String($0.dropFirst("--reports=".count)))
}
let output = CommandLine.arguments.dropFirst().first(where: { !$0.hasPrefix("--") }).map {
  URL(fileURLWithPath: $0)
}
if let output {
  try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
}
let executable = try CommandLine.arguments.first(where: { $0.hasPrefix("--executable=") }).map {
  try Data(contentsOf: URL(fileURLWithPath: String($0.dropFirst("--executable=".count))), options: .mappedIfSafe)
}
func source(_ file: String) throws -> String {
  let text = try String(contentsOfFile: "ui/" + file, encoding: .utf8)
  if let executable, executable.range(of: Data(text.utf8)) == nil {
    print("Packaged UI differs from ui/" + file)
    exit(1)
  }
  return text
}
let catalog = try String(contentsOfFile: "support/catalog.json", encoding: .utf8)
let portable = try String(contentsOfFile: "support/portable_catalog.json", encoding: .utf8)
let mock = """
  window.sent = [];
  window.uiErrors = [];
  window.addEventListener('error', event => uiErrors.push(event.message));
  window.webkit = { messageHandlers: { cue: { postMessage: payload => sent.push(payload) } } };
  window.cueDesktop = { post: payload => sent.push(payload) };
  const catalog = \(catalog);
  if (document.documentElement.dataset.desktop) {
    const overlay = \(portable);
    for (const id of [...overlay.exclude_recognizers,...Object.keys(overlay.recognizers)]) delete catalog.components[id];
    Object.assign(catalog.components,overlay.components);
    catalog.profiles=catalog.profiles.filter(p=>!overlay.exclude_recognizers.includes(p.qwen))
      .map(p=>({...p,...overlay.recognizers[p.qwen],name:p.name.replace('8-bit','(CPU)')}));
    for (const {qwen} of catalog.profiles) {
      catalog.components[qwen].info.benchmark=overlay.asr_benchmarks?.[qwen];
    }
  }
  const componentBytes = key => catalog.components[key].files.reduce((n,f)=>n+f.size,0);
  const speakerBytes = componentBytes('speaker');
  const experimentalSpeech = {
    wsmallq8:['Small Q8_0','264 MB'], wmediumq5:['Medium Q5_0','539 MB'], turboq5:['Large v3 Turbo Q5_0','574 MB']
  };
  const whisperOrder = ['wsmall','wsmallq8','wmediumq5','turboq5','turbo'];
  const speechOrder = (document.documentElement.dataset.desktop ? ['qwen06cpu','qwen17cpu'] :
    ['qwen06lite','qwen06','qwen17lite','qwen17']).concat(whisperOrder);
  const speechScoresMatch = (row,info) => {
    const values=info[row.value].benchmark?.values;
    const scores=[...row.children].slice(2);
    return scores.length===(document.documentElement.dataset.desktop ? 1 : 2) && scores.every((cell,i)=>
      cell.textContent===(values ? values[i].toFixed(2)+'%' : '—'));
  };
  // Expected pairs are independent of the catalog records loaded above.
  const expectedPairs = key => {
    if (['qwen06','qwen06cpu'].includes(key)) return ['light','balanced','qwen06_hy7iq2','qwen06_hy7q4','qwen06_hy7q8'];
    if (['qwen17','qwen17cpu'].includes(key)) return ['efficient','accurate','qwen17_hy7iq2','advanced','maximum'];
    const translators=['hy18q4','hy18q8','hy7iq2','hy7q4','hy7q8'];
    return translators.slice(0,experimentalSpeech[key] ? 2 : 5).map(id=>key+'_'+id);
  };
  const componentInfo = Object.fromEntries(Object.entries(catalog.components).map(([key, component])=>{
    const file=component.files[0];
    const revision=file.url?.split('/resolve/')[1]?.split('/')[0] || file.sha256;
    return [key,{...component.info,revision}];
  }));
  const presetParts = id => {
    const {qwen,hy}=catalog.profiles.find(p=>p.id===id);
    return {qwen,hy,asr_bytes:componentBytes(qwen),mt_bytes:componentBytes(hy)};
  };
  const removalToken = 'c'.repeat(64);
  // Model the host's unique file inventory independently of the UI's component list.
  let revisionNumber = 0;
  window.scanFiles = (protectedFiles = {}) => {
    const files = new Set();
    for (const pair of model.profiles) {
      if (pair.asr_installed ?? pair.installed) files.add(pair.qwen);
      if (pair.mt_installed ?? pair.installed) files.add(pair.hy);
    }
    model.unique_bytes=[...files].reduce((total,key)=>total+componentBytes(key),0);
    if (model.speaker_profile?.installed) files.add('speaker');
    model.component_removal = {
      revision:(++revisionNumber).toString(16).padStart(64,'0'),
      components:[...files].sort().map(key=>({
        key, bytes:componentBytes(key), reason:protectedFiles[key] || '',
        affected:model.profiles.filter(pair=>pair.installed && [pair.qwen,pair.hy].includes(key)).map(pair=>pair.id)
      }))
    };
    delete model.removal_preview;
  };
  window.setSpeaker = (installed, overrides = {}) => {
    model.speaker = installed;
    model.speaker_profile = {
      id:'speaker', name:'화자 구분', model_name:catalog.components.speaker.model_name,
      available:true, installed, installed_bytes:speakerBytes, download_bytes:installed?0:speakerBytes,
      required_bytes:installed?0:speakerBytes+67108864, ...overrides
    };
    if (model.component_removal) scanFiles();
  };
  const profiles = [
    ['light', '가볍게', '0.6B', 'Q4_K_M'], ['balanced', '균형 있게', '0.6B', 'Q8_0'],
    ['accurate', '정확도 우선', '1.7B', 'Q8_0'], ['efficient', '인식 강화', '1.7B', 'Q4_K_M']
  ].map(([id, name, asr, quant], i) => ({
    id, name, ...presetParts(id), asr: 'Qwen3-ASR ' + asr + ' 8-bit', translation: 'Hy-MT3 1.8B ' + quant,
    download_bytes: [2359203394, 2919299682, 4376384951, 3816288663][i],
    required_bytes: [2426312258, 2986408546, 4443493815, 3883397527][i],
    reason:['저장 공간과 메모리 사용을 줄입니다.', '0.6B로 음성을 인식하고 1.8B 8비트 모델로 번역합니다.',
            '1.7B로 음성을 인식하고 1.8B 8비트 모델로 번역합니다.', '1.7B로 음성을 인식하고 1.8B 4비트 모델로 번역합니다.'][i],
    suitability: ['measured_good', 'estimated_good', 'possible_lag', 'estimated_good'][i],
    suitability_reason: ['실측 결과가 좋습니다.', '이 Mac의 성능에 잘 맞을 것으로 예상합니다.',
      '긴 문장을 인식할 때 번역이 늦어질 수 있습니다.', '아직 측정한 결과가 없습니다.'][i],
    installed: false, available: true, partial_bytes: 0
  }));
  for (const p of profiles) p.stage_required_bytes=p.download_bytes+536870912;
  window.model = {
    tiers: ['light','balanced','efficient','accurate'],
    profiles, component_info:componentInfo, active: '', recommended: 'balanced', free_bytes: 48300000000,
    device: 'Apple M2 · CPU 8코어 · 메모리 16 GiB · 메모리 여유 5.5 GiB · GPU Apple M2 · Metal 권장 한도 12.0 GiB · GPU 공유 여유 추정 5.5 GiB · CPU 부하 32%',
    device_overview:'Apple M2 · 메모리 16 GiB\\n메모리 여유 5.5 GiB',
    reason: '예상 추천 · 음성 인식 부담을 낮추면서 번역은 8비트 정밀도를 유지해요.',
  };
  setSpeaker(false);
  window.el = id => document.getElementById(id);
  window.refresh = (phase='idle') => cueReceive({phase, models:model});
  window.orphan = token => ({
    stage:'paused',action:'orphan',dismiss_token:token,
    message:'다운로드 정보를 확인할 수 없습니다. 기록을 지워도 설치한 모델과 이미 받은 파일은 유지됩니다.'
  });
  window.picker = selector => el('setup-models').querySelector(selector);
  window.selected = id => picker('.model-picker')?.dataset.id === id;
  window.presetMatches = id => {
    const profile=model.profiles.find(p=>p?.id===id), list=el('preset-models');
    if (!profile || !list?.offsetHeight || el('model-summary').innerText!=='모델 정보' ||
        list.querySelectorAll('.profile-part').length!==2) return false;
    return [['asr','음성 인식',profile.asr],['mt','한국어 번역',profile.translation]].every(([role,label,name])=>{
      const row=list.querySelector('.profile-part[data-role='+role+']');
      const title=row?.querySelector('.component-role'), value=row?.querySelector('.component-name');
      return title?.innerText===label && value?.innerText===name && title.offsetHeight && value.offsetHeight &&
        row.scrollWidth<=row.clientWidth+1 && value.scrollWidth<=value.clientWidth+1;
    });
  };
  window.compare = id => {
    const option=picker('.model-option[data-id='+id+']');
    if (!option?.offsetHeight) throw Error('Missing comparison for '+id);
    option.focus(); option.click();
  };
  window.optionIds = () => [...el('setup-models').querySelectorAll('.model-option')].map(o=>o.dataset.id);
  window.fullCatalog = (stored = ['qwen06','hy18q4','hy18q8']) => {
    model.component_info=componentInfo;
    model.profiles = catalog.profiles.map((p,i) => {
      const asr_installed=stored.includes(p.qwen), mt_installed=stored.includes(p.hy);
      const asr_bytes=componentBytes(p.qwen), mt_bytes=componentBytes(p.hy);
      const download_bytes=(asr_installed?0:asr_bytes)+(mt_installed?0:mt_bytes);
      const installed=asr_installed && mt_installed;
      return {...p, preset:i<6, available:true, test_first:p.access==='experimental', asr_installed, mt_installed, asr_bytes, mt_bytes,
        installed, installed_bytes:asr_bytes+mt_bytes,
        download_bytes, required_bytes:download_bytes ? download_bytes+67108864 : 0,
        stage_required_bytes:download_bytes ? download_bytes+536870912 : 0,
        suitability:'unknown', suitability_reason:'설치 후 이 기기에서 자막 속도를 확인합니다.'};
    });
    Object.assign(model.profiles.find(p=>p.id==='light'), {suitability:'estimated_good'});
    Object.assign(model.profiles.find(p=>p.id==='balanced'), {
      suitability:'measured_good',suitability_reason:'이 기기에서 내장 음성을 검사했을 때 자막이 제때 표시됐습니다.',
      first_ms:2110, final_ms:420, asr_ratio:0.25
    });
    model.model_folder_available=true;
    scanFiles();
    refresh();
  };
  window.menuItems = id => {
    el(id).click();
    const rows = [...el('model-catalog').querySelectorAll('button')].map(row=>({
      value:row.value, text:row.innerText, selected:row.getAttribute('aria-pressed')==='true'
    }));
    el(id).click();
    return rows;
  };
  window.change = (id,value) => {
    el(id).click();
    const row=[...el('model-catalog').querySelectorAll('button')].find(o=>o.value===value);
    if (!row || !row.offsetHeight) throw Error('Missing model option '+value+' in '+id);
    row.click();
  };
  window.installedRows = () => [...el('installed-models').querySelectorAll('.installed-row')];
  window.manage = id => el('installed-models').querySelector('.installed-grid[data-id='+id+']');
  window.expandProfile = id => {
    const button=manage(id);
    if (button.closest('details')) button.closest('details').open=true;
    if (button.getAttribute('aria-expanded')==='false') button.click();
    return button.parentElement;
  };
  window.components = (root=el('installed-models')) => [...root.querySelectorAll('.installed-component')];
  window.component = (role,key) => components().find(row=>row.dataset.role===role && row.dataset.model===key);
  window.showsPart = (row,role,name,size) => {
    const fields = [['role',role],['name',name],['size',size]];
    return fields.every(([key,value])=>{
      const field=row?.querySelector('.component-'+key);
      return field?.offsetHeight && field.innerText===value;
    });
  };
  window.primaryPair = (id,current=true) => {
    const inventory=el('installed-models'), primary=el('primary-profile');
    const row=installedRows()[0], toggle=manage(id), profile=model.profiles.find(p=>p.id===id);
    if (!row || !primary?.contains(row) || toggle?.parentElement!==row || !toggle.innerText.includes(profile.name)) return false;
    const [asr,mt]=components(row);
    const selected=inventory.querySelectorAll('[aria-current=true]');
    const badges=[...inventory.querySelectorAll('.model-state')].filter(badge=>badge.offsetHeight && badge.innerText==='사용 중');
    return components(primary).length===2 && asr===component('asr',profile.qwen) && mt===component('mt',profile.hy) &&
      asr?.offsetHeight && mt?.offsetHeight && !row.querySelector('.profile-part') &&
      components().every(part=>!part.hasAttribute('aria-current') && !part.querySelector('.component-state, button')) &&
      (current ? selected.length===1 && selected[0]===toggle && badges.length===1 && row.contains(badges[0]) :
        selected.length===0 && badges.length===0);
  };
  window.speakerIdentity = () => {
    const row=el('speaker-model');
    return document.querySelectorAll('#speaker-model').length===1 && row.offsetHeight>0 &&
      row.querySelector('.component-role')===el('speaker-label') && el('speaker-label').innerText==='화자 구분' &&
      el('speaker-info').innerText==='WeSpeaker ResNet34 (VoxCeleb)' && el('speaker-size').textContent==='26.53 MB' &&
      ['speaker-label','speaker-info','speaker-size'].every(id=>row.contains(el(id))) &&
      el('speaker-label').offsetHeight && el('speaker-info').offsetHeight &&
      (el('speaker-size').offsetHeight>0 || (el('speaker-size').hidden && el('speaker-installed').offsetHeight>0));
  };
  window.speakerHidden = () => el('speaker-model').hidden && !el('speaker-model').offsetHeight &&
    !el('installed-models').contains(el('speaker-model')) &&
    el('install-speaker').hidden && el('install-speaker').disabled;
  window.speakerSetup = installed => {
    const custom=el('model-custom').getAttribute('aria-pressed')==='true';
    const slot=el(custom?'model-customize':'preset-models'), row=el('speaker-model');
    const action=el('install-speaker'), status=el('speaker-installed');
    return speakerIdentity() && row.parentElement===slot &&
      el(custom?'model-mt':'preset-pair').nextElementSibling===row &&
      (row.compareDocumentPosition(el('setup-space'))&Node.DOCUMENT_POSITION_FOLLOWING) &&
      !el('manage-storage').offsetHeight && el('model-cleanup').hidden &&
      (installed ? action.hidden && action.disabled &&
        (status.hidden ? el('speaker-size').offsetHeight>0 : ['설치됨','사용 안 함'].includes(status.innerText)) :
        status.hidden && (el('speaker-offer').hidden ? action.offsetHeight>0 && action.innerText==='추가 설치' :
          action.hidden && action.disabled && el('include-speaker').offsetHeight>0));
  };
  window.threeInstalled = () => {
    model.active='accurate'; model.previous=''; model.hy=model.qwen=true;
    setSpeaker(true);
    fullCatalog(['qwen17','hy18q8']);
    Object.assign(model.profiles.find(p=>p.id==='accurate'), {
      suitability:'measured_good', suitability_reason:'이 기기에서 내장 음성을 검사했을 때 자막이 제때 표시됐습니다.',
      final_ms:552, asr_ratio:0.3125, first_ms:1194
    });
    refresh();
  };
  window.checkThreeInstalled = () => {
    const inventory=el('installed-models'), pairs=el('installed-profiles'), rest=el('installed-components');
    const speaker=el('speaker-model'), primary=el('primary-profile'), row=installedRows()[0];
    if (primary.parentElement!==inventory || pairs.parentElement!==el('other-setups') ||
        speaker.parentElement!==row || speaker.previousElementSibling!==component('mt','hy18q8') ||
        !inventory.contains(rest) || el('additional-models').offsetHeight ||
        !(speaker.compareDocumentPosition(pairs)&Node.DOCUMENT_POSITION_FOLLOWING) ||
        components(rest).length || !el('other-setups').hidden)
      return 'expected one setup with its shared speaker model below translation';
    if (el('installed-total').innerText!=='설치된 모델 3개 · 4.4 GB' || components().length!==2 ||
        !speakerIdentity() || el('speaker-installed').hidden || !el('install-speaker').hidden)
      return 'three installed models';
    if (installedRows().length!==1 || !primaryPair('accurate') ||
        !showsPart(component('asr','qwen17'),'음성 인식','Qwen3-ASR 1.7B 8-bit','2.47 GB') ||
        !showsPart(component('mt','hy18q8'),'한국어 번역','Hy-MT3 1.8B Q8_0','1.91 GB'))
      return 'the current configuration must own both model files exactly once';
    if (!row.querySelector('.profile-performance span:last-child')?.title.includes('샘플 음성이 끝난 뒤'))
      return 'missing translation delay definition';
    if (!['정확도 우선','인식 속도','3.20배','번역 지연','552 ms'].every(text=>row.innerText.includes(text)) ||
        !el('manage-storage').offsetHeight || el('manage-storage').disabled ||
        row.querySelectorAll('.profile-actions button').length!==2 ||
        !command('benchmark_models')?.offsetHeight || !command('verify_models')?.offsetHeight || command('activate_profile'))
      return 'expected visible performance, separate removal and two diagnostic actions';
    if (!manage('accurate').matches('h4') || manage('accurate').hasAttribute('aria-expanded') ||
        row.querySelector('.component-manage') || row.querySelectorAll('.component-name').length!==3)
      return 'current configuration should be a static heading with unique components';
    return 'ok';
  };
  window.fileCheck = key => el('cleanup-items').querySelector('input[type=checkbox][value="'+key+'"]');
  window.chooseFile = (key, ...expected) => {
    const input=fileCheck(key), before=sent.length;
    if (!input?.offsetHeight || input.disabled) throw Error('Cannot select '+key);
    input.click();
    const request = {type:'preview_model_removal',keys:expected};
    if (sent.length!==before+Number(!!expected.length) ||
        (expected.length && JSON.stringify(sent.at(-1))!==JSON.stringify(request)))
      throw Error('Wrong preview request for '+key+': '+JSON.stringify(sent.slice(before)));
  };
  // Deliver replies separately from checkbox events so an earlier request can finish last.
  window.replyPreview = (keys, overrides={}, translations) => {
    const {components,revision}=model.component_removal;
    const files=keys.map(key=>components.find(item=>item.key===key));
    model.removal_preview={
      revision, keys, current:translations?.local_profile || model.active || null, token:removalToken,
      bytes:files.reduce((sum,file)=>sum+file.bytes,0),
      affected:[...new Set(files.flatMap(file=>file.affected))].sort(), ...overrides
    };
    cueReceive({phase:'idle', models:model, translations});
  };
  window.finishReview = (value='cancel') => {
    const dialog=el('remove-dialog');
    if (!dialog.open) throw Error('Missing removal dialog');
    dialog.querySelector('button[value='+value+']').click();
    // The in-process driver runs synchronously, before the queued close event.
    dialog.dispatchEvent(new Event('close'));
    if (dialog.open) throw Error('Removal dialog did not close');
  };
  window.removalNames = () => [...el('remove-components').querySelectorAll('.component-name')].map(e=>e.innerText);
  window.sharedRemoval = () => el('remove-dialog').open && el('remove-title').innerText==='번역 모델을 삭제할까요?' &&
    el('confirm-remove').innerText==='모델 삭제' && el('remove-space').innerText.includes('1.35 GB') &&
    removalNames().join()==='Hy-MT3 1.8B Q4_K_M' && el('remove-affected').open &&
    el('remove-affected').querySelector('ul').innerText.trim()==='가볍게' &&
    el('remove-impact').innerText.includes('현재 구성으로 계속 번역') &&
    !el('remove-impact').classList.contains('warning');
  window.command = type => (el('installed-profiles').querySelector('.installed-grid[aria-expanded=true]')?.parentElement ||
    el('primary-profile')).querySelector('button[data-command='+type+']');
  window.infoMatches = id => {
    const info=el('model-details'), system=el('device-info');
    const pair=model.profiles.find(p=>p.id===id);
    if (!pair || !info.open || info.contains(system) || !el('device-details').contains(system) ||
        info.querySelector('button') || info.querySelectorAll('summary').length!==1 ||
        info.querySelectorAll('article').length!==3 ||
        !info.querySelector('article[data-role=speaker] + .local-performance:last-child')) return false;
    return [['asr',pair.qwen,pair.asr],['mt',pair.hy,pair.translation],
      ['speaker','speaker',model.speaker_profile.model_name]].every(([role,key,name])=>{
      const part=info.querySelector('article[data-role='+role+']'), fields=model.component_info[key];
      return part?.offsetHeight && part.querySelector('dd[title]')?.title===fields.revision &&
        [name,fields.publisher,fields.runtime,fields.revision.slice(0,12),fields.precision,fields.license]
        .every(value=>part.innerText.includes(value));
    });
  };
  window.highTiers = () => {
    if (!model.profiles.some(p=>p.id==='advanced')) {
      const large = {asr:'Qwen3-ASR 1.7B 8-bit', available:true, installed:false, suitability:'estimated_good'};
      model.profiles.push(
        {...large,...presetParts('advanced'),id:'advanced',name:'번역 강화',translation:'Hy-MT3 7B Q4_K_M',download_bytes:7613387735,required_bytes:7680496599},
        {...large,...presetParts('maximum'),id:'maximum',name:'최고 사양',translation:'Hy-MT3 7B Q8_0',download_bytes:11193605111,required_bytes:11260713975});
    }
    model.tiers=['efficient','accurate','advanced','maximum'];
    model.recommended='advanced';
    refresh();
  };
  window.standardTiers = () => {
    model.tiers=['light','balanced','efficient','accurate'];
    model.recommended='balanced';
    refresh();
  };
  window.steadyRecommendation = () => {
    el('models-dialog').close();
    Object.assign(model, {
      tiers:['light','balanced','accurate','advanced'], active:'accurate', recommended:'accurate',
      hy:true, qwen:true, previous:'', reason:'샘플 음성이 끝나고 548 ms 뒤에 최종 번역이 나왔어요.',
      device:'Apple M4 Pro · CPU 12코어 · 메모리 24 GiB · 메모리 여유 5.2 GiB · GPU Apple M4 Pro',
      device_overview:'Apple M4 Pro · 메모리 24 GiB\\n메모리 여유 5.2 GiB'
    });
    fullCatalog(['qwen17','hy18q8']);
    Object.assign(model.profiles.find(p=>p.id==='balanced'), {
      suitability:'estimated_good', suitability_reason:'원활한 실행이 예상돼요.', first_ms:null, final_ms:null, asr_ratio:null
    });
    Object.assign(model.profiles.find(p=>p.id==='accurate'), {
      suitability:'measured_good', suitability_reason:'이 기기에서 내장 음성을 검사했을 때 자막이 제때 표시됐습니다.',
      slow:false, asr_ratio:0.3125, first_ms:1194, final_ms:548, load_warning:'지금은 메모리 여유가 적어요.'
    });
    Object.assign(model.profiles.find(p=>p.id==='advanced'), {suitability:'possible_lag',suitability_reason:'지연 주의'});
    refresh(); el('models-button').click();
  };
  window.steadyMatches = (warning=true) => {
    const option=picker('.model-option.recommended'), summary=picker('.model-picker');
    const tag=summary.querySelector('.model-tag').innerText, copy=summary.querySelector('.model-reason');
    const note=summary.querySelector('.model-load-warning');
    return optionIds().join()==='light,balanced,accurate,advanced' && option?.dataset.id==='accurate' &&
      option.getAttribute('aria-current')==='true' && summary.getAttribute('aria-live')==='polite' &&
      option.querySelector('.model-badge').innerText==='추천' && option.querySelector('.model-installed-state').innerText==='사용 중' &&
      option.querySelector('.model-cost').innerText===(model.speaker && model.speaker_enabled!==false ? '총 4.4 GB' : '총 4.38 GB') &&
      selected('accurate') && presetMatches('accurate') && summary.querySelector('strong').innerText==='정확도 우선' &&
      tag==='샘플 검사 기반 추천' && el('install-models').hidden &&
      copy.innerText===model.reason && copy.innerText.includes('548 ms') &&
      (warning ? note?.offsetHeight>0 && note.offsetWidth>0 && note.innerText.includes('메모리') : !note?.textContent);
  };
  window.browse = () => {
    const count = sent.length, active = model.active;
    const ids=optionIds();
    if (ids.join()!==model.tiers.join()) return 'unexpected comparisons '+ids;
    if (!selected('balanced') || !presetMatches('balanced') || el('model-options').hidden ||
        !picker('.model-option').offsetHeight || picker('.model-picker').hidden) return 'initial recommendation';
    compare('light');
    if (!selected('light') || !presetMatches('light') || document.activeElement!==picker('.model-option[aria-pressed=true]'))
      return 'comparison lost the selected model or focus';
    refresh();
    if (!selected('light') || !presetMatches('light')) return 'option selection lost on refresh';
    compare('balanced');
    if (!selected('balanced') || !presetMatches('balanced')) return 'return to recommendation';
    if (sent.length!==count || model.active!==active) return 'browsing changed active model or sent a command';
    return 'ok';
  };
  window.last = (type, id) => sent.at(-1).type === type && sent.at(-1).id === id;
  """
let html = try source("index.html")
  .replacingOccurrences(of: "<!--__CUE_VERSION__-->", with: "1.2.3")
  .replacingOccurrences(of: "/*__CUE_TOKENS__*/", with: source("tokens.css"))
  .replacingOccurrences(
    of: "/*__CUE_STYLE__*/",
    with: source("controls.css") + "\n" + source("welcome.css") + "\n"
      + source("caption-render.css") + "\n" + source("style.css")
  )
  .replacingOccurrences(of: "<!--__CUE_SPEAKER_AVATARS__-->", with: source("speaker-avatars.svg"))
  .replacingOccurrences(
    of: "/*__CUE_SCRIPT__*/",
    with: mock + "\n" + source("locale.js") + "\n" + source("shortcuts.js") + "\n"
      + source("caption-models.js") + "\n"
      + source("translation-picker.js") + "\n"
      + source("welcome.js") + "\n" + source("caption-render.js") + "\n" + source("app.js"))

// Both the real WKWebView and the in-process fallback use the same UI, fixtures and assertions.
@MainActor
func inspectLayout(
  _ view: NSView, evaluate: (String) async throws -> String?,
  snapshot: () async throws -> NSBitmapImageRep
) async throws {
  let screens = [
    (
      "high-recommended",
      """
          highTiers(); el('models-button').click();
          model.device='Apple M4 Max · CPU 16코어 · 메모리 64 GiB · 메모리 여유 18.0 GiB · GPU Apple M4 Max';
          model.device_overview='Apple M4 Max · 메모리 64 GiB\\n메모리 여유 18.0 GiB';
          model.tiers=['light','accurate','advanced','maximum'];
          model.profiles.find(p=>p.id==='light').suitability='estimated_good';
          model.profiles.find(p=>p.id==='accurate').suitability='estimated_good';
          Object.assign(model.profiles.find(p=>p.id==='maximum'),{
            suitability:'possible_lag',suitability_reason:'큰 번역 모델을 사용하면 자막이 밀릴 수 있습니다.'});
          model.reason='예상 추천 · 7B 번역 모델을 4비트로 사용해 메모리 부담을 줄여요.';
          refresh()
      """, "#install-models, #models-heading"
    ),
    (
      "high-alternative",
      """
          el('models-dialog').scrollTop=0;
          compare('accurate')
      """, "#close-models, #analyze-device, #install-models"
    ),
    (
      "pressure",
      """
          model.available_memory=2**30;
          model.device=model.device.replace('18.0 GiB','1.0 GiB');
          model.device_overview=model.device_overview.replace('18.0 GiB','1.0 GiB');
          model.resource_warning='메모리 압력이 높습니다. 메모리를 많이 쓰는 앱을 닫고 다시 분석하세요.';
          model.profiles.forEach(p=>Object.assign(p,{test_deferred:true,memory_bytes:5*2**30,suitability:'possible_lag',suitability_reason:model.resource_warning}));
          refresh();
      """, "#analyze-device, .model-picker .model-load-warning"
    ),
    (
      "steady", "steadyRecommendation()",
      ".model-picker .model-tag, .model-picker .model-load-warning, #preset-models"
    ),
    (
      "setup",
      """
          el('models-dialog').close();
          window.model=JSON.parse(window.baseline);
          model.profiles[0].suitability='estimated_good';
          model.profiles[3].suitability='possible_lag';
          standardTiers(); el('models-button').click()
      """,
      "#install-models, #models-heading"
    ),
    (
      "missing", "el('close-models').click(); refresh()",
      "#record-button, #models-button, #settings-button, #library-back"
    ),
    (
      "alternative",
      "el('record-button').click(); compare('light')",
      "#install-models, #model-options, #models-heading"
    ),
    (
      "details",
      "el('model-details').open=true; el('model-details').scrollIntoView({block:'start'})",
      "#close-models, #model-details summary, #profile-list .component-details"
    ),
    (
      "download",
      """
          el('model-details').open=false; el('models-dialog').scrollTop=0;
          compare(model.recommended);
          el('install-models').click();
          if (!last('install_models','balanced')) return 'expected balanced installation';
          sent.pop();
          model.job={id:'balanced',stage:'downloading',received:1340000000,total:2919299682,speed:25000000,eta:63};
          refresh()
      """, "#setup-models progress, #install-models, #setup-models .setup-cancel"
    ),
    (
      "paused", "model.job.stage='paused'; refresh()",
      "#install-models, #setup-models .setup-cancel"
    ),
    (
      "error",
      """
          model.job={id:'balanced',stage:'error',action:'install',message:'네트워크 연결이 끊어졌습니다. 인터넷 연결을 확인하고 다시 시도하세요.'};
          refresh()
      """, "#install-models, #setup-models .setup-cancel"
    ),
    (
      "ready",
      """
          model.job={}; model.active='balanced'; model.hy=model.qwen=model.profiles[1].installed=true;
          model.previous='light'; model.profiles[0].installed=true;
          model.profiles.slice(0,2).forEach(p=>{p.installed_bytes=p.download_bytes;p.download_bytes=p.required_bytes=0});
          refresh()
      """, "#record-button, #system-input, #microphone-input, #settings-button"
    ),
    (
      "models", "el('models-button').click(); el('models-dialog').scrollTop=0",
      "#close-models, #analyze-device"
    ),
    (
      "manual",
      """
          fullCatalog(); el('model-custom').click()
      """, "#model-asr, #model-mt, #custom-name"
    ),
    (
      "manual-download",
      """
          change('model-asr','turbo')
      """, "#model-asr, #model-mt, .download-only, #install-models"
    ),
    (
      "manual-live",
      "refresh('live')", "#model-asr, #model-mt, .download-only, .setup-message"
    ),
    (
      "installed-more",
      """
          refresh(); el('model-installed').click();
          el('models-dialog').scrollTop=0
      """,
      "#installed-total, #primary-profile .installed-row, #additional-models, #other-setups summary, #manage-storage"
    ),
    (
      "installed",
      """
          expandProfile('light').scrollIntoView({block:'nearest'})
      """,
      "#installed-heading, #installed-profiles button[aria-expanded=true], #installed-profiles .profile-actions"
    ),
    (
      "cleanup-extra",
      """
          el('manage-storage').click();chooseFile('hy18q4','hy18q4');replyPreview(['hy18q4'])
      """, "#models-heading, #cancel-cleanup, #cleanup-items, #cleanup-count, #cleanup-space, #review-removal"
    ),
    (
      "remove-extra",
      "el('review-removal').click()",
      "#remove-title, #remove-space, #remove-components, #remove-help, #confirm-remove"
    ),
    (
      "installed-three",
      """
          finishReview();el('cancel-cleanup').click();
          threeInstalled(); el('models-dialog').scrollTop=0
      """,
      "#installed-total, #primary-profile .installed-row, #speaker-info, #speaker-size, #speaker-installed, #manage-storage"
    ),
    (
      "installed-device", "el('device-details').open=true",
      "#device-info, #primary-profile .installed-row, #primary-profile .profile-actions"
    ),
    (
      "cleanup-current",
      """
          el('device-details').open=false;scanFiles({hy18q8:'기존 버전에서 설치한 모델은 삭제할 수 없습니다.'});refresh();
          el('manage-storage').click();
          chooseFile('speaker','speaker');chooseFile('qwen17','qwen17','speaker');replyPreview(['qwen17','speaker'])
      """,
      "#cancel-cleanup, #cleanup-items .component-reason, #cleanup-impact, #cleanup-space, #review-removal"
    ),
    (
      "remove-current",
      "el('review-removal').click()",
      "#remove-title, #remove-space, #remove-impact, #remove-help, #confirm-remove"
    ),
    (
      "installed-all",
      """
          finishReview();el('cancel-cleanup').click();setSpeaker(false);model.active='balanced';
          fullCatalog(Object.keys(catalog.components)); expandProfile('light');
          el('models-dialog').scrollTop=0
      """, "#close-models, #model-modes, #installed-total, #primary-profile .installed-component"
    ),
    (
      "installed-long",
      """
          for (const pair of model.profiles) {
            if (pair.qwen==='turbo') pair.asr='Whisper Large v3 Turbo Q8_0 ' + 'SpeechRecognition'.repeat(4);
            if (pair.hy==='hy7q8') pair.translation='Hy-MT3 7B Q8_0 ' + '한국어 번역 모델 '.repeat(6).trim();
          }
          refresh(); el('installed-heading').scrollIntoView({block:'center'})
      """, "#installed-heading, #installed-profiles .installed-row"
    ),
    (
      "cleanup-all",
      """
          el('manage-storage').click();chooseFile('qwen06','qwen06');replyPreview(['qwen06'])
      """, "#models-heading, #cancel-cleanup, #cleanup-items, #cleanup-impact, #review-removal"
    ),
    (
      "remove-shared",
      "el('review-removal').click()",
      "#remove-title, #remove-affected summary, #remove-impact, #confirm-remove"
    ),
    (
      "turbo-active",
      """
          finishReview();el('cancel-cleanup').click();
          model.active='turbo_hy18q8';fullCatalog(Object.keys(catalog.components));el('model-custom').click()
      """, "#model-asr, #model-mt, #custom-name"
    ),
    (
      "direct-comparison",
      """
          model.active='qwen17lite_hy7q8';model.tiers=['light','balanced','efficient',model.active];
          refresh();el('model-presets').click();
          compare('qwen17lite_hy7q8')
      """, "#close-models, .model-picker strong, #model-options"
    ),
    (
      "profiles",
      """
          model.active='balanced';standardTiers();el('model-presets').click();
          compare('light');
          el('model-details').open=true; el('model-details').scrollIntoView({block:'start'})
      """, "#close-models, #model-details summary, #profile-list .component-details"
    ),
    (
      "speaker",
      """
          fullCatalog(); el('model-presets').click();
          compare('balanced')
      """,
      "#close-models, #preset-models, #speaker-label, #speaker-info, #speaker-size, #install-speaker"
    ),
    (
      "speaker-custom", "el('model-custom').click()",
      "#model-asr, #model-mt, #speaker-label, #speaker-info, #speaker-size, #install-speaker"
    ),
    (
      "speaker-space", "model.free_bytes=1; refresh()",
      "#speaker-info, #speaker-notice, #install-speaker"
    ),
    (
      "speaker-added",
      """
          model.free_bytes=48300000000;
          setSpeaker(true);scanFiles({speaker:'기존 버전에서 설치한 모델은 삭제할 수 없습니다.'});
          refresh()
      """, "#model-asr, #model-mt, #speaker-info, #speaker-size"
    ),
    (
      "speaker-protected", "el('model-installed').click();el('manage-storage').click()",
      "#models-heading, #cleanup-items, #cleanup-count, #review-removal"
    ),
    (
      "language",
      """
          el('cancel-cleanup').click();el('models-dialog').close(); el('settings-button').click();
          cueReceive({phase:'idle', models:model, language:{bilingual:true,forced:false}});
          el('recognition-language').open=true;
          el('speech-language').scrollIntoView({block:'center'})
      """, "#close-settings, #speech-language, #language-help"
    ),
    (
      "location",
      """
          model.custom_folder=true; model.model_folder='CueThread Models'; refresh();
          el('model-location').scrollIntoView({block:'center'})
      """, "#theme, #choose-model-folder, #restore-model-folder"
    ),
    (
      "permissions", "el('settings-dialog').scrollTop=el('settings-dialog').scrollHeight",
      "#close-settings, #open-permissions, #refresh-status"
    ),
    (
      "live",
      """
          el('settings-dialog').close(); el('model-details').open=false;
          cueReceive({phase:'live', models:model, captions:[{id:'sample', english:'Good morning, everyone.', korean:'여러분, 좋은 아침입니다.', status:'final'}]})
      """, "#record-button, #system-input, #microphone-input"
    ),
  ]
  let initialTheme = try await evaluate(
    "document.documentElement.dataset.theme + '/' + el('theme').value")
  precondition(initialTheme == "system/system", "Expected the system appearance on first launch")
  let selections = [
    "high-recommended-dark-520", "high-alternative-light-520",
    "steady-dark-520", "steady-light-520", "steady-dark-860", "steady-light-860",
    "pressure-dark-520", "setup-dark-520", "alternative-light-520",
    "missing-dark-520", "language-light-520", "language-dark-860", "download-light-680",
    "models-dark-860", "profiles-light-980",
    "error-dark-520", "manual-dark-520", "manual-download-light-520", "manual-dark-860",
    "installed-dark-520", "installed-light-520", "installed-all-dark-520", "location-light-520",
    "installed-more-dark-680", "installed-more-light-520", "cleanup-extra-light-520", "remove-extra-dark-520",
    "installed-three-dark-520", "installed-three-dark-680", "installed-three-light-520",
    "installed-device-dark-680", "installed-device-light-520",
    "manual-live-light-520", "turbo-active-dark-520", "direct-comparison-dark-520",
    "cleanup-current-dark-520", "remove-current-dark-520",
    "cleanup-all-light-520", "remove-shared-light-520", "speaker-light-520",
    "speaker-custom-dark-520", "speaker-space-dark-520", "speaker-added-light-520",
    "speaker-protected-light-520",
  ]
  for width in [520, 680, 860, 980, 1180, 1560] {
    let height = width == 520 ? 560 : (width < 980 ? 740 : 900)
    view.setFrameSize(NSSize(width: width, height: height))
    for theme in ["dark", "light"] {
      _ = try await evaluate(
        """
            if (!window.baseline) window.baseline = JSON.stringify(model);
            window.model=JSON.parse(window.baseline);
            el('theme').value='\(theme)'; el('theme').dispatchEvent(new Event('change'));
            'ok'
        """)
      for (screen, update, selectors) in screens {
        currentCase = "\(screen)-\(theme)-\(width)"
        let name = "\(screen)-\(theme)-\(width)"
        let result = try await evaluate(
          """
          (() => {
            \(update);
            if (innerWidth!==\(width) || innerHeight!==\(height)) return 'unexpected viewport '+innerWidth+'x'+innerHeight;
            if (document.documentElement.dataset.theme!=='\(theme)') return 'theme';
            if (window.sent.some(v=>!['set_theme','ready','preview_model_removal'].includes(v.type))) return 'unexpected command';
            const dialog=el('models-dialog').open ? el('models-dialog') : el('settings-dialog');
            const screen='\(screen)';
            if (screen==='pressure' && (picker('.model-option.recommended')?.dataset.id!=='advanced' ||
                optionIds().join()!=='light,accurate,advanced,maximum' ||
                !picker('.model-picker .model-load-warning').innerText.includes('메모리 여유') ||
                !picker('.model-picker .model-load-warning').innerText.includes('4 GiB') ||
                !picker('.model-picker .model-load-warning').innerText.includes('다시 분석') ||
                picker('.model-picker .model-reason').textContent || el('setup-models').innerText.includes(model.resource_warning) ||
                !selected('accurate') || el('analyze-device').disabled || !el('install-models').disabled ||
                picker('.download-only').disabled))
              return 'temporary pressure changed the system pick, order or browsing';
            if (['setup','models','alternative','high-recommended','high-alternative','direct-comparison','steady'].includes(screen)) {
              const choice=picker('.model-picker').dataset.id;
              const parts=el('preset-models').getBoundingClientRect();
              if (!presetMatches(choice) || parts.top<0 || parts.bottom>innerHeight)
                return 'missing or clipped preset models '+choice;
              if (screen==='setup' && dialog.scrollHeight>dialog.clientHeight+1)
                return 'first-run height '+dialog.scrollHeight+' exceeds '+dialog.clientHeight;
              if (screen==='setup' && el('install-models').innerText!=='설치 후 속도 확인') return 'first-run install label';
              const header=el('setup-device');
              if (!header.textContent.startsWith(model.device_overview) ||
                  !header.textContent.includes('디스크 여유') ||
                  header.offsetHeight>Math.ceil(2 * parseFloat(getComputedStyle(header).lineHeight)))
                return 'device header overflow';
              if (screen.startsWith('high-')) {
                const id=screen==='high-recommended' ? 'advanced' : 'accurate';
                if (optionIds().join()!=='light,accurate,advanced,maximum' || !selected(id) ||
                    picker('.model-picker strong').innerText!==model.profiles.find(p=>p.id===id).name)
                  return 'wrong 7B model';
              } else if (screen==='steady') {
                if (!steadyMatches()) return 'measured recommendation or load warning lost';
              } else if (screen==='direct-comparison') {
                if (!selected(model.active) || picker('.model-picker .model-tag').innerText.includes('사용 중') ||
                    picker('.model-option[aria-current=true] .model-installed-state')?.innerText!=='사용 중')
                  return 'custom comparison identity';
              } else if (screen!=='alternative') {
                const result=browse();
                if (result!=='ok') return result;
              } else if (!selected('light')) return 'alternative';
              const card=picker('.model-picker').getBoundingClientRect();
              if (!card.width || !card.height || card.left<0 || card.right>innerWidth || card.top<0 || card.bottom>innerHeight)
                return 'selected models '+JSON.stringify(card);
              const options=[...el('model-options').children];
              if (!options.length || !options.every(o=>o.offsetHeight>0)) return 'comparison should be visible';
              const current=options.filter(o=>o.getAttribute('aria-current')==='true');
              if (current.length>1 || options.length>4 || options.filter(o=>o.getAttribute('aria-pressed')==='true').length!==1)
                return 'wrong number of alternatives or selected rows';
              for (const option of options) {
                const rect=option.getBoundingClientRect();
                const profile=model.profiles.find(p=>p.id===option.dataset.id);
                const detail=option.getAttribute('aria-label');
                if (!option.querySelector('strong').innerText || !detail.includes(profile.name) || !detail.includes(profile.asr) ||
                    !detail.includes(profile.translation) || !option.querySelector('.model-cost').innerText)
                  return 'missing model information '+profile.id;
                if (rect.left<card.left-1 || rect.right>card.right+1 || rect.height<36 || option.scrollWidth>option.clientWidth+1 ||
                    option.scrollHeight>option.clientHeight+1) return 'comparison clipped '+profile.id;
              }
              if (picker('.model-option[aria-pressed=true]').dataset.id!==picker('.model-picker').dataset.id) return 'selection mismatch';
            }
            const actions=el('header-actions').getBoundingClientRect();
            if (actions.right > innerWidth || actions.left <= document.querySelector('.brand').getBoundingClientRect().right)
              return 'header overlap';
            if (screen==='language' && (!el('settings-title').innerText.includes('버전 1.2.3') ||
                el('theme').labels[0].innerText!=='앱 테마' || el('theme').options[0].text!=='시스템 설정 따르기' ||
                !el('settings-intro').innerText.includes('외부로 보내지 않습니다.'))) return 'settings text';
            if (screen==='missing' && (dialog.open || el('record-label').innerText!=='모델 설치')) return 'missing setup';
            if (screen==='ready' && dialog.open) return 'did not return to translation';
            if (screen==='models' && !el('install-models').hidden) return 'unexpected action for current model';
            if (screen==='speaker-added' && el('speaker-notice').offsetHeight)
              return 'removal warning outside installation management';
            if (screen==='manual-download' && (el('model-mt').value!=='turbo_hy18q8' ||
                Number(el('model-asr').querySelector('small').innerText)!==speechOrder.length || Number(el('model-mt').querySelector('small').innerText)!==5))
              return 'incomplete catalog or unexpected pair';
            if (screen==='remove-extra' && !sharedRemoval()) return 'extra translator confirmation';
            if (screen==='remove-current' && (removalNames().length!==2 ||
                !el('remove-impact').innerText.includes('다시 설치') || !el('remove-impact').innerText.includes('화자 구분')))
              return 'current setup confirmation';
            if (screen==='remove-shared' && (el('remove-affected').open || el('remove-affected').hidden ||
                el('remove-affected').querySelectorAll('li').length!==5)) return 'collapsed list of all affected setups';
            if (screen==='speaker-protected' && (!fileCheck('speaker').disabled ||
                !fileCheck('speaker').labels[0].innerText.includes('삭제할 수 없습니다.'))) return 'missing protection reason';
            if (!el('model-cleanup').hidden) {
              const review=el('review-removal');
              if (el('model-library').offsetHeight || !el('cancel-cleanup').offsetHeight ||
                  review.disabled!==(screen==='speaker-protected')) return 'cleanup navigation or preview';
              if (screen.startsWith('cleanup-')) {
                // Check the first enabled frame, before any CSS transitions finish.
                const swatch=document.createElement('span');
                swatch.style.color='var(--action-text)';
                swatch.style.backgroundColor=review.matches(':hover')?'var(--action-hover)':'var(--action-fill)';
                document.body.append(swatch);
                const expected=getComputedStyle(swatch), actual=getComputedStyle(review);
                const readable=actual.color===expected.color && actual.backgroundColor===expected.backgroundColor;
                swatch.remove();
                if (!readable) return 'removal action must show its enabled colors together';
              }
              for (const field of document.querySelectorAll('#cleanup-items label, #cleanup-footer, #remove-components, #remove-affected')) {
                if (field.clientWidth && field.scrollWidth>field.clientWidth+1) return 'clipped cleanup field '+field.innerText;
              }
            }
            if (screen==='installed-more' || screen==='installed') {
              const other=manage('light').parentElement, expanded=screen==='installed';
              if (installedRows().length!==2 || !primaryPair('balanced') || components().length!==3 ||
                  !el('installed-components').contains(component('mt','hy18q4')) || !el('additional-models').offsetHeight ||
                  !el('installed-profiles').contains(other) ||
                  el('other-setups').open!==expanded || el('storage-management').open ||
                  manage('light').getAttribute('aria-expanded')!==String(expanded))
                return 'current pair and additional translator';
              if (expanded && (other.querySelectorAll('.profile-part').length!==2 ||
                  !showsPart(other.querySelector('.profile-part[data-role=asr]'),'음성 인식','Qwen3-ASR 0.6B 8-bit','1.01 GB') ||
                  !showsPart(other.querySelector('.profile-part[data-role=mt]'),'한국어 번역','Hy-MT3 1.8B Q4_K_M','1.35 GB') ||
                  !command('activate_profile') || !command('benchmark_models') || !command('verify_models')))
                return 'expanded alternative must identify both models and expose its actions';
            }
            if (screen==='installed-three' || screen==='installed-device') {
              const result=checkThreeInstalled();
              if (result!=='ok') return result;
            }
            if (screen==='installed-all') {
              if (installedRows().length!==36 || components().length!==14 ||
                  components(el('installed-components')).length!==12 || !primaryPair('balanced') ||
                  el('installed-total').innerText!=='설치된 모델 14개 · 29.24 GB' ||
                  !speechOrder.flatMap(expectedPairs).every(id=>manage(id)) ||
                  !catalog.profiles.every(p=>component('asr',p.qwen) && component('mt',p.hy)))
                return 'expected 14 models shared across 36 configurations';
            }
            if (screen==='installed-long') {
              const pair=model.profiles.find(p=>p.qwen==='turbo' && p.hy==='hy7q8');
              if (component('asr','turbo').querySelector('.component-name').innerText!==pair.asr ||
                  component('mt','hy7q8').querySelector('.component-name').innerText!==pair.translation)
                return 'long model names lost on refresh';
            }
            if (dialog.open && dialog===el('models-dialog') && el('model-cleanup').hidden) {
              const library=el('model-installed').getAttribute('aria-pressed')==='true';
              const container=el(library?'installed-models':'speaker-model');
              if (el('model-modes').hidden || (library && !model.speaker)) {
                if (!speakerHidden()) return 'unexpected speaker row or active control';
              } else if (library) {
                if (!container.contains(el('speaker-model')) || !speakerIdentity() ||
                    !el('speaker-installed').offsetHeight || !el('install-speaker').hidden)
                  return 'missing installed speaker or unexpected install action';
              } else if (!speakerSetup(model.speaker)) return 'speaker setup placement, fields or actions';
              for (const field of container.querySelectorAll(
                  '.installed-row, .installed-grid, .installed-component, .profile-performance, .component-role, .component-name, .component-size, .component-state, #speaker-model, .speaker-choice, #speaker-notice, #install-speaker')) {
                if (field.clientWidth && (field.scrollWidth>field.clientWidth+1 || field.scrollHeight>field.clientHeight+1))
                  return 'clipped model field '+(field.id||field.className)+' '+field.scrollWidth+'x'+field.scrollHeight+
                    ' in '+field.clientWidth+'x'+field.clientHeight+' '+field.innerText;
              }
            }
            if (screen==='manual-live' && (!el('install-models').hidden || picker('.download-only').disabled))
              return 'unsafe or inaccessible action during live translation';
            if (screen==='turbo-active') {
              for (const id of ['model-asr','model-mt']) {
                const control=el(id);
                control.click();
                const panel=el('model-catalog');
                if (!panel.offsetHeight || control.getAttribute('aria-expanded')!=='true' ||
                    !panel.querySelector('button[aria-pressed=true]') || el('setup-models').offsetHeight)
                  return 'catalog state '+id;
                for (const field of [control, ...panel.querySelectorAll('.catalog-item, .catalog-item span')]) {
                  if (field.scrollWidth>field.clientWidth+1 || field.scrollHeight>field.clientHeight+1)
                    return 'clipped choice '+field.innerText;
                }
                control.click();
                if (!panel.hidden || document.activeElement!==control) return 'catalog dismissal '+id;
              }
            }
            if (screen==='details' && (!dialog.open || !selected('light') || !presetMatches('light') || !el('model-details').open))
              return 'details did not follow selection';
            if (['manual','installed','download','paused','error'].includes(screen) && el('preset-models').offsetHeight)
              return 'stale preset model pair';
            if (screen==='error') {
              const [cost,space]=[...el('setup-space').children].map(s=>s.getBoundingClientRect());
              if (!space || (space.top<cost.bottom && space.left<cost.right+8)) return 'installation sizes run together';
            }
            if (dialog.open && dialog.scrollWidth>dialog.clientWidth) return 'dialog overflow';
            for(const selector of '\(selectors)'.split(', ')){
              const rect=document.querySelector(selector).getBoundingClientRect();
              if(!rect.width || !rect.height || rect.left<0 || rect.right>innerWidth || rect.top<0 || rect.bottom>innerHeight)
                return selector+' outside viewport '+JSON.stringify(rect);
            }
            return 'ok';
          })()
          """)
        guard result == "ok" else {
          print(name, result ?? "Unexpected JS error")
          exit(1)
        }
        if let output, selections.contains(name) {
          let bitmap = try await snapshot()
          try bitmap.representation(using: .png, properties: [:])!.write(
            to: output.appendingPathComponent(name + ".png"))
        }
      }
    }
  }
  let panels = [
    ("preset", "el('model-presets').click()"),
    ("info", "el('model-details').open=true; el('model-summary').scrollIntoView({block:'start'})"),
    ("results", "el('models-dialog').scrollTop=el('models-dialog').scrollHeight"),
    ("catalog", "el('model-custom').click();el('model-asr').click()"),
    ("preview", "el('model-catalog').querySelector('button[value=qwen06]').click();el('model-asr').click()"),
    ("translation", "el('model-mt').click()"),
    ("experimental-list", """
      for (const p of model.profiles) if (p.access==='experimental') {
        p.test_deferred=true;p.load_warning='CPU 부하가 높습니다. 다른 작업을 마친 뒤 다시 분석하세요.';
      }
      cueReceive({phase:'idle',models:model,language:{locale:document.documentElement.lang,target:'ko',recognition:'auto'}});
      el('model-asr').click();el('model-catalog').querySelector('button[value=turboq5]').scrollIntoView({block:'end'})
    """),
    ("experimental-preview", """
      for (const p of model.profiles) if (p.access==='experimental') {
        p.test_deferred=false;p.load_warning='';
      }
      cueReceive({phase:'idle',models:model,language:{locale:document.documentElement.lang,target:'ko',recognition:'auto'}});
      el('model-catalog').querySelector('button[value=turboq5]').click();
      el('install-models').scrollIntoView({block:'nearest'})
    """),
    ("library", "el('model-installed').click()"),
    ("orphan", """
      model.job=orphan('a'.repeat(64));
      cueReceive({phase:'idle',models:model,language:{locale:document.documentElement.lang,target:'ko',recognition:'auto'}});
      el('install-models').click()
    """),
  ]
  let sizes = [(390, 660), (520, 560), (660, 720)]
  for (width, height) in sizes {
    view.setFrameSize(NSSize(width: width, height: height))
    for locale in ["ko", "en"] {
      for theme in ["light", "dark"] {
        _ = try await evaluate("""
          el('models-dialog').close();
          window.model=JSON.parse(baseline);
          threeInstalled();
          model.recommended='accurate';
          model.reason='큰 음성 인식 모델과 8비트 번역 모델을 사용합니다.';
          for (const pair of model.profiles) pair.memory_bytes=pair.installed_bytes+2*2**30;
          Object.assign(model.profiles.find(p=>p.id==='wsmall_hy18q8'),{test_first:true,test_blocked:true});
          model.profiles.find(p=>p.id==='wsmall_hy18q4').test_deferred=true;
          cueReceive({phase:'idle',models:model,language:{locale:'\(locale)',target:'ko',recognition:'auto'}});
          el('theme').value='\(theme)';el('theme').dispatchEvent(new Event('change'));
          el('models-button').click();
          'ok'
        """)
        for (panel, update) in panels {
          currentCase = "\(panel)-\(locale)-\(theme)-\(width)"
          let result = try await evaluate("""
            (() => {
              \(update);
              const dialog=el('models-dialog'), panel='\(panel)';
              if (!dialog.open || document.documentElement.lang!=='\(locale)' ||
                  document.documentElement.dataset.theme!=='\(theme)' || innerWidth!==\(width) || innerHeight!==\(height))
                return 'viewport or locale';
              if ('\(locale)'==='en' && /[가-힣]/.test(dialog.innerText)) return 'untranslated text '+dialog.innerText;
              if (dialog.scrollWidth>dialog.clientWidth+1) return 'horizontal scrolling';
              for(const field of dialog.querySelectorAll('button, summary, .component-details, #profile-list dd, .profile-performance, .catalog-item span')) {
                if (field.clientWidth && field.scrollWidth>field.clientWidth+1) return 'clipped '+field.innerText;
              }
              if (panel==='info' && !infoMatches('accurate')) return 'component details';
              const english=document.documentElement.lang==='en';
              const errors=english?['English word error rate','Korean character error rate']:['영어 단어 오류율','한국어 글자 오류율'];
              const outputs=english?['Korean output','English output']:['한국어 출력','영어 출력'];
              if (panel==='results') {
                const info=el('profile-list'), local=info.querySelector('.local-performance');
                const labels=english?['First translation','Recognition speed','Translation delay']:['첫 번역','인식 속도','번역 지연'];
                if ([...local.querySelectorAll('dt')].map(term=>term.textContent).join()!==labels.join() ||
                    [...local.querySelectorAll('dd')].map(value=>value.textContent).join()!==['1194 ms',english?'3.20×':'3.20배','552 ms'].join())
                  return 'local timing';
                if ([...errors,...outputs,english?'Reference samples':'고정 샘플 비교','Apple M4 Pro'].some(label=>info.textContent.includes(label)))
                  return 'catalog comparison duplicated in model info';
              }
              if (panel==='preview') {
                const catalog=el('model-catalog');
                const active=catalog.querySelector('button[aria-current=true]');
                const preview=catalog.querySelector('button[aria-pressed=true]');
                if (active?.value!=='qwen17'||preview?.value!=='qwen06' ||
                    active.querySelector('small').innerText!==(english?'Current':'사용 중') ||
                    !preview.getAttribute('aria-label').includes(english?'Preview':'미리 보기') ||
                    !errors.every((label,i)=>preview.getAttribute('aria-label').includes(label) &&
                      catalog.querySelector('.catalog-head').children[i+2].getAttribute('aria-label')===label))
                  return 'preview and current status or accessible metrics';
              }
              if (['catalog','translation'].includes(panel) && (!el('model-catalog').offsetHeight ||
                  !el('model-catalog').innerText.includes('Apple M4 Pro'))) return 'catalog';
              if (panel==='translation') {
                const catalog=el('model-catalog'), columns=catalog.querySelector('.catalog-head').children;
                const targets=english?['To Korean','To English']:['한국어로','영어로'];
                const preview=catalog.querySelector('button[aria-pressed=true]').getAttribute('aria-label');
                if (!outputs.every((label,i)=>columns[i+2].textContent===targets[i] &&
                    columns[i+2].getAttribute('aria-label')===label && preview.includes(label)) ||
                    !catalog.innerText.includes(english?'Passed / total':'통과 / 전체') ||
                    !catalog.innerText.includes(english?'must stay unchanged':'원문 그대로') ||
                    !catalog.innerText.includes(english?'don’t measure overall translation accuracy':'정확도나 자연스러움은 평가하지 않습니다'))
                  return 'translation checks';
              }
              if (panel==='experimental-list') {
                const catalog=el('model-catalog');
                if (catalog.querySelectorAll('.component-access').length!==3 ||
                    !catalog.querySelector('.catalog-hold')?.innerText.includes(english?'Test on hold':'검사 보류') ||
                    !catalog.querySelector('button[value=turboq5]').innerText.includes(english?'Experimental':'시험용'))
                  return 'shared hold or experimental label';
              }
              if (panel==='experimental-preview' && (el('model-mt').value!=='turboq5_hy18q8' ||
                  el('custom-access').innerText!==(english?'Experimental':'시험용') || !el('custom-access').offsetWidth ||
                  el('install-models').dataset.command!=='trial_models' || el('install-models').disabled))
                return 'experimental setup';
              if (panel==='library' && (!command('benchmark_models')?.offsetHeight || !command('verify_models')?.offsetHeight ||
                  !el('manage-storage').offsetHeight)) return 'hidden library controls';
              if (panel==='orphan' && (!picker('.setup-cancel').offsetHeight || !el('install-models').offsetHeight ||
                  !picker('.setup-message').innerText || el('install-models').disabled)) return 'orphan recovery';
              if (uiErrors.length) return uiErrors.join(' ');
              return 'ok';
            })()
          """)
          guard result == "ok" else {
            print(currentCase, result ?? "Unexpected JS error")
            exit(1)
          }
          if let output {
            let bitmap = try await snapshot()
            try bitmap.representation(using: .png, properties: [:])!.write(
              to: output.appendingPathComponent(currentCase + ".png"))
          }
        }
      }
    }
  }
  print("Passed \(screens.count * 12 + panels.count * sizes.count * 4) layout checks in \(type(of:view))")
  exit(0)
}

let pressureChecks = """
  const dialog=el('models-dialog'), scan=el('analyze-device'), go=el('install-models');
  const download=picker('.download-only'), cancel=picker('.setup-cancel'), note=picker('.setup-message');
  const gib=2**30, cpu='CPU 부하가 높습니다. 다른 작업을 마친 뒤 다시 분석하세요.';
  const p=id=>model.profiles.find(pair=>pair.id===id);
  const send=async (button,type,id)=>{
    const before=sent.length;
    if (button?.disabled || !button?.offsetHeight) return false;
    button.click();
    // Desktop sends commands on a promise queue.
    await new Promise(resolve=>setTimeout(resolve,0));
    return sent.length===before+1 && last(type,id);
  };
  const update=(locale='ko',extra={})=>cueReceive({phase:'idle',models:model,
    language:{locale,target:'ko',recognition:'auto'},...extra});
  if ((document.documentElement.dataset.desktop || 'macos')!==platform) return 'wrong host';
  if (platform==='windows') {
    model.device='Intel CPU · CPU 4코어 · 메모리 16 GiB';
    model.device_overview='Intel CPU · 메모리 16 GiB';
  }
  Object.assign(model,{available_memory:10*gib,speaker_offer:true,speaker_default:true});
  fullCatalog([]);update();el('models-button').click();compare('light');
  const languages=role=>{
    const entry=el('model-details').querySelector('article[data-role='+role+']');
    return [...entry.querySelectorAll('dt')].find(x=>x.textContent==='지원 언어')?.nextElementSibling.textContent;
  };
  if (platform==='macos' ? !languages('asr')?.includes('한국어') || !languages('asr')?.includes('영어')
                         : languages('asr')!=='영어' || languages('mt')!=='영어 → 한국어') return 'wrong platform languages';
  const old={...p('light'),installed:true,asr_ratio:0.25,first_ms:2222,final_ms:111,expired:true};
  const fresh={...p('balanced'),installed:true,final_ms:330};
  const previous=captionModels.library({profiles:[old,fresh]});
  if (previous.others[0]!==fresh || captionModels.measurement(old,'asr_ratio')!==null ||
      captionModels.measurement(fresh,'final_ms')!==330) return 'retired timings affected comparison';
  Object.assign(p('light'),{asr_ratio:0.25,first_ms:2222,final_ms:111,expired:true});update();
  const timing=el('model-details').querySelector('.local-performance');
  if (!timing.textContent.includes('미측정') || timing.querySelector('dd')) return 'old measurement presented as current';
  for (const key of ['asr_ratio','first_ms','final_ms','expired']) delete p('light')[key];
  update();
  const advice=el('cpu-feature-advice');
  if (!advice.hidden) return 'CPU advice without a feature report';
  if (platform!=='macos') {
    const supported={avx:true,avx2:true,f16c:true,fma:true,bmi2:true,sse42:true};
    const action=go.dataset.command;
    for (const [locale,phrase] of [['ko','내장 음성'],['en','built-in test']]) {
      model.x64={...supported,avx2:false,sse42:false,extra:false};update(locale);
      if (!advice.offsetHeight || !advice.innerText.includes('AVX2, SSE4.2') || !advice.innerText.includes(phrase) ||
          advice.innerText.includes('extra') || !selected('light') || go.disabled || go.dataset.command!==action)
        return 'CPU advice changed the selected install or used the wrong language';
    }
    for (const flags of [supported,{avx:'false',bmi2:0,fma:null,extra:false},[false],null]) {
      model.x64=flags;update();
      if (!advice.hidden || advice.textContent) return 'stale or malformed CPU advice';
    }
    // Keep the advisory visible through resource warnings and cached activation.
    model.x64={...supported,fma:false};update();
    const panel=el('model-catalog');
    el('model-custom').click();el('model-asr').click();
    const rows=[...panel.querySelectorAll('button')];
    if (rows.map(row=>row.value).join()!==speechOrder.join() || !rows.every(row=>speechScoresMatch(row,componentInfo)) ||
        panel.innerText.includes('자동 감지') || panel.innerText.includes('한국어 글자') ||
        panel.querySelector('.catalog-head').children.length!==3) return 'wrong CPU speech references';
    el('model-asr').click();el('model-mt').click();
    if (panel.querySelector('.catalog-head').children.length!==3 || panel.innerText.includes('영어로') ||
        !panel.innerText.includes('한국어로') || !panel.innerText.includes('/74')) return 'wrong CPU translation direction';
    el('model-mt').click();el('model-presets').click();compare('light');
  }
  if (!el('include-speaker').checked || !await send(scan,'analyze_device') || !scan.disabled || !selected('light'))
    return 'analyze reset preview before the reply';
  model.scanning=true;update();
  Object.assign(model,{scanning:false,tiers:['accurate','light','balanced'],recommended:'accurate',resource_warning:cpu});
  const light=p('light');
  Object.assign(light,{memory_bytes:7*gib,test_deferred:true});update();
  const card=picker('.model-option[aria-pressed=true]');
  const size=(light.download_bytes/1e9).toFixed(2)+' GB';
  const before=sent.length;
  go.click();
  if (!selected('light') || optionIds().join()!==model.tiers.join() ||
      picker('.model-option.recommended')?.dataset.id!=='accurate' || !go.disabled || sent.length!==before ||
      picker('.model-load-warning').innerText!==cpu || !el('speaker-offer').hidden || el('include-speaker').checked ||
      card.title.includes('WeSpeaker') || !card.innerText.includes(size) || !el('setup-space').innerText.includes(size) ||
      !await send(download,'download_models','light') || 'include_speaker' in sent.at(-1)) return 'incorrect download-only plan';
  if (!selected('light') || go.dataset.id!=='light') return 'download reset preview before the reply';
  const transfer={id:'light',action:'download'};
  update('ko',{models:{...model,job:{...transfer,stage:'paused'}}});
  if (!await send(go,'resume_install','light')) return 'cannot resume download only';
  const downloaded={...light,installed:true,asr_installed:true,mt_installed:true,
    download_bytes:0,required_bytes:0,stage_required_bytes:0};
  const ready={...model,job:{...transfer,stage:'ready'},profiles:model.profiles.map(pair=>pair===light?downloaded:pair)};
  for (const [locale,check,usable] of [
    ['ko','설치한 모델을 확인하세요.','설치된 구성으로 바로 시작할 수 있습니다.'],
    ['en','Check your installed models.','Start now with an installed preset.']
  ]) {
    update(locale,{models:ready});
    if (!selected('light') || go.dataset.id!=='light' || !go.disabled ||
        picker('.model-option.recommended')?.dataset.id!=='accurate' || el('empty-instruction').textContent!==check)
      return 'downloaded preview or deferred test guidance';
    downloaded.slow=false;
    update(locale,{models:ready});
    if (go.disabled || el('empty-instruction').textContent!==usable) return 'verified setup unavailable';
    delete downloaded.slow;
  }
  update();
  if (!await send(scan,'analyze_device')) return 'cannot retry analysis';
  light.test_deferred=false;model.resource_warning='';update();
  if (!selected('light') || go.disabled || !download.hidden || !el('include-speaker').checked)
    return 'normal install did not return';
  const large=p('accurate');
  large.manual_test=true;large.memory_bytes=7*gib;
  for (const [locale, phrase] of [['ko','샘플로 번역 속도'],['en','Test translation speed']]) {
    update(locale);compare('accurate');
    const bilingual=platform==='macos';
    const sample=locale==='ko' ? (bilingual ? '한국어와 영어 음성' : '영어 음성')
      : (bilingual ? 'Korean and English audio' : 'English audio');
    if (!note.innerText.includes(sample) || (!bilingual && /한국어|Korean/.test(note.innerText)))
      return 'wrong sample language for '+platform+' '+locale+' '+note.innerText;
    if (!picker('.model-reason').innerText.includes(phrase) || go.dataset.command!=='trial_models' ||
        go.disabled || !el('speaker-offer').hidden || el('include-speaker').checked)
      return 'a manual test was shown as a ready setup';
  }
  large.manual_test=false;update();compare('light');
  if (!await send(scan,'analyze_device')) return 'cannot recheck availability';
  model.tiers=['accurate','balanced'];update();
  if (!selected('accurate')) return 'kept an unavailable preview';
  el('model-custom').click();change('model-asr','wsmall');change('model-mt','wsmall_hy18q4');
  if (!await send(scan,'analyze_device')) return 'cannot analyze manual preview';
  const small=p('wsmall_hy18q4');
  Object.assign(small,{test_first:true,test_deferred:true,memory_bytes:small.installed_bytes+2*gib});
  Object.assign(model,{recommended:'balanced',available_memory:3*gib});
  model.profiles.reverse();update();
  if (el('model-mt').value!==small.id || go.dataset.command!=='trial_models' || !go.disabled || download.disabled ||
      !el('custom-reason').innerText.includes('0.5 GiB')) return 'manual preview or first test gate';

  // Each number describes a full pair. Browsing and receiving a rescan never apply it.
  const browseStart=sent.length, q8=p('wsmall_hy18q8'), turbo=p('turbo_hy18q4');
  const row=id=>el('model-catalog').querySelector('button[value="'+id+'"]');
  const ram=id=>row(id).querySelector('.component-memory')?.textContent;
  const hold=id=>row(id).querySelector('.component-test')?.textContent;
  for (const pair of [q8,turbo]) Object.assign(pair,{test_first:true,test_deferred:true,memory_bytes:pair.installed_bytes+2*gib});
  small.test_deferred=false;model.available_memory=3.6*gib;
  model.profiles=model.profiles.filter(p=>p.qwen!=='turbo' || p.id===turbo.id);
  update();el('model-asr').click();
  if (el('model-catalog').querySelector('.catalog-head .component-memory')?.textContent!=='필요 메모리' ||
      ram('wsmall')!=='3.43 GiB' || hold('wsmall') || ram('turbo')!=='4.07 GiB' ||
      !row('turbo').querySelector('.component-test')?.title.includes('0.5 GiB') ||
      hold('turbo')!=='검사 보류' || row('turbo').querySelector('.component-companion')) return 'pair test budget';
  el('model-mt').click();
  if (ram(q8.id)!=='3.95 GiB' || hold(q8.id)!=='검사 보류' || hold(small.id)) return 'translator test budget';
  row(q8.id).click();el('model-asr').click();
  const preview=()=>row('wsmall').getAttribute('aria-pressed')==='true' && el('model-mt').value===q8.id;
  if (!preview() || !row('turbo').querySelector('.component-companion')?.textContent.includes(turbo.translation) ||
      row('wsmall').querySelector('.component-companion')) return 'missing translator switch';
  // The blocked preview must keep its own warning even though a different translator would fit.
  Object.assign(q8,{test_deferred:false,test_blocked:true,memory_bytes:9*gib});
  model.available_memory=5*gib;turbo.test_deferred=false;update('en');
  if (!preview() || document.activeElement!==row('wsmall') || ram('wsmall')!=='9 GiB' ||
      hold('wsmall')!=='Cannot test' || hold('turbo') ||
      !row('wsmall').getAttribute('aria-label').includes('Free RAM needed to test this pair 9 GiB'))
    return 'highlighted row lost its exact pair on rescan';
  model.available_memory=null;turbo.test_deferred=true;update('en');
  if (hold('turbo')!=='Test on hold' || /GiB/.test(row('turbo').querySelector('.component-test').title) ||
      !preview() || sent.length!==browseStart) return 'missing RAM or unexpected action';

  // A completed first download is the user's choice. It must not reorder the hardware picks.
  dialog.close();
  const firstPicks=[small.id,q8.id,turbo.id], readyNote='모델 다운로드와 파일 확인을 마쳤습니다.';
  Object.assign(model,{active:'',hy:false,qwen:false,recommended:'',trial:'',memory_saver:small.id,
    tiers:firstPicks,available_memory:3.6*gib,job:{id:q8.id,stage:'ready',action:'download',message:readyNote}});
  fullCatalog(['wsmall','hy18q8']);
  for (const id of firstPicks) Object.assign(p(id),{test_first:true,test_deferred:id!==small.id,
    memory_bytes:p(id).installed_bytes+2*gib});
  const reopen=()=>{
    if (dialog.open) dialog.close();
    update();
    if (!dialog.open) el('models-button').click();
  };
  const order=()=>[...document.querySelectorAll('.model-option')].map(card=>card.dataset.id).join();
  for (const action of ['download','trial']) {
    Object.assign(model.job,{action,test_deferred:action==='trial'});
    reopen();
    if (!selected(q8.id) || order()!==firstPicks.join() || !go.disabled || go.dataset.id!==q8.id ||
        go.dataset.command!=='benchmark_models' || !note.innerText.includes(readyNote))
      return action+' and deferred test point to different pairs';
  }
  model.available_memory=5*gib;p(q8.id).test_deferred=false;update();
  if (!selected(q8.id) || go.disabled || go.dataset.id!==q8.id || order()!==firstPicks.join())
    return 'test recovery did not preserve the downloaded pair';
  p(q8.id).test_blocked=true;reopen();
  if (!selected(small.id) || note.innerText.includes(readyNote)) return 'stale download hid the next action';
  p(q8.id).test_blocked=false;model.job={};reopen();
  if (!selected(small.id) || order()!==firstPicks.join() || sent.length!==browseStart)
    return 'a completed download changed the default for an unrelated visit';
  model.memory_saver='';model.recommended='balanced';

  // A recent sample may be reused. A new benchmark still needs resources.
  dialog.close();
  Object.assign(model,{active:'balanced',hy:true,qwen:true,tiers:['light','balanced','accurate'],
    available_memory:10*gib,resource_warning:cpu,speaker_offer:false});
  fullCatalog([p('light').qwen,'hy18q4','hy18q8']);
  for (const id of ['light','balanced']) Object.assign(p(id),{test_deferred:true,slow:false});
  update();el('models-button').click();compare('light');
  if (!await send(scan,'analyze_device')) return 'cannot recheck with a saved choice';
  model.tiers.reverse();update();
  if (!selected('light') || go.disabled || go.dataset.command!=='activate_profile' ||
      picker('.model-option[aria-current=true]')?.dataset.id!=='balanced') return 'saved choice or cached activation';
  el('model-installed').click();
  if (!command('benchmark_models').disabled || command('verify_models').disabled) return 'benchmark gate';
  dialog.close();
  update('ko',{phase:'live',translations:{selected:'local:hy18q8',local:'local:hy18q8',local_profile:'balanced',
    items:['hy18q4','hy18q8'].map(key=>({provider:'local',id:'local:'+key,name:key}))}});
  el('models-button').click();el('view-mt').click();
  el('translation-items').querySelector('.translation-choice[data-id="local:hy18q4"]')?.click();
  if (!el('local-warning').innerText.includes(cpu) || !await send(el('confirm-local'),'select_translation','local:hy18q4') ||
      !sent.at(-1).confirmed) return 'cached quick switch lost warning or confirmation';

  // The pair is verified and the user previously consented to speaker installation.
  const message='모델 파일을 확인했습니다. 성능 검사 후 화자 구분을 설치합니다.';
  Object.assign(model,{active:'',hy:false,qwen:false,
    job:{id:'balanced',action:'install',stage:'paused',include_speaker:true,awaiting_test:true,message,total:200,received:200}});
  const pair=p('balanced');
  delete pair.slow;pair.memory_bytes=7*gib;
  update();el('models-button').click();
  const paused=sent.length;
  go.click();
  if (sent.length!==paused || !go.disabled || go.innerText!=='검사 계속' || cancel.disabled || scan.disabled ||
      picker('.setup-progress').offsetHeight || !note.innerText.includes(message) || !note.innerText.includes(cpu) ||
      el('models-label').innerText!=='검사 계속' || el('empty-instruction').textContent!==message ||
      !picker('.setup-title').innerText.includes('성능 검사 대기')) return 'verified pair shown as a download';
  for (const warning of ['메모리 압력이 높습니다. 메모리를 많이 쓰는 앱을 닫고 다시 분석하세요.',
                         '기기 온도가 높습니다. 기기가 식은 뒤 다시 분석하세요.']) {
    model.resource_warning=warning;update();
    if (!go.disabled || !note.innerText.includes('다시 분석') || scan.disabled || cancel.disabled)
      return 'missing pressure warning or recovery action';
  }
  if (!await send(scan,'analyze_device')) return 'paused test cannot recheck';
  model.resource_warning='';pair.test_deferred=false;pair.test_blocked=true;update();
  if (!go.disabled || !note.innerText.includes('전체 메모리') || !await send(cancel,'cancel_install','balanced'))
    return 'blocked test must still allow cancellation';
  pair.test_blocked=false;pair.manual_test=true;
  model.resource_warning='CPU 상태를 확인할 수 없습니다. 다른 작업을 마친 뒤 직접 검사하세요.';
  model.available_memory=null;update('en');
  if (!go.disabled || !await send(scan,'analyze_device')) return 'missing RAM allowed manual resume';
  const rechecked=sent.length;
  model.available_memory=8*gib;update('en');
  if (sent.length!==rechecked || go.innerText!=='Resume test' || !note.innerText.includes('Speaker labels') ||
      !note.innerText.includes('manually') || /[가-힣]/.test(dialog.innerText) ||
      !await send(go,'resume_test','balanced') || 'include_speaker' in sent.at(-1))
    return 'explicit manual test resume';
  // With the same CPU uncertainty and saved label choice, a partial pair can only resume transfer.
  Object.assign(pair,{installed:false,mt_installed:false,download_bytes:100,required_bytes:100});
  Object.assign(model.job,{awaiting_test:false,received:100,message:''});
  update('en');
  if (go.innerText!=='Resume download' || !await send(go,'resume_install','balanced') ||
      'include_speaker' in sent.at(-1)) return 'download resume granted manual test permission';
  if (platform==='windows') {
    const failure='내장 음성을 인식하지 못했습니다. 모델을 재검사하세요.';
    model.job={stage:'error',action:'benchmark',id:'balanced',message:failure};update();
    if (!note.innerText.includes(failure) || !advice.innerText.includes('FMA')) return 'CPU advice obscured the error';
  }

  // The bundled catalog has two translators for each experimental recognizer.
  // Start on 7B so the switch to a compatible 1.8B translator is visible.
  dialog.close();
  const previousId='advanced', target='wmediumq5_hy18q8', baseSpeech=p(previousId).qwen;
  Object.assign(model,{active:previousId,hy:true,qwen:true,job:{},resource_warning:'',available_memory:10*gib,
    recommended:target,trial:target,alternative:target,memory_saver:target,tiers:['light','balanced',previousId,target]});
  fullCatalog([baseSpeech,'hy7q4','hy18q8']);update();el('models-button').click();
  if (optionIds().includes(target) || !selected(previousId) || picker('.model-option.recommended'))
    return 'experimental model offered as a hardware pick';
  const catalogStart=sent.length, panel=el('model-catalog');
  el('model-custom').click();el('model-asr').click();
  const speechRows=()=>[...panel.querySelectorAll('button')].map(button=>button.value);
  if (speechRows().join()!==speechOrder.join() || model.profiles.length!==(platform==='macos'?36:26) ||
      row(baseSpeech)?.getAttribute('aria-current')!=='true') return 'platform model list or current model';
  for (const [key,[name,bytes]] of Object.entries(experimentalSpeech)) {
    const item=row(key);
    if (item.querySelector('.component-access')?.innerText!=='시험용' || !item.innerText.includes(name) ||
        item.children[1].innerText!==bytes || !speechScoresMatch(item,componentInfo) ||
        !item.getAttribute('aria-label').includes('시험용') || !item.querySelector('.component-companion'))
      return 'incorrect tag, size, score or companion for '+key;
  }
  model.component_info={...componentInfo,wmediumq5:{...componentInfo.wmediumq5,benchmark:undefined}};
  update();
  if (!speechScoresMatch(row('wmediumq5'),model.component_info) ||
      !row('wmediumq5').getAttribute('aria-label').includes('비교 자료 없음')) return 'missing sample shown as a score';
  model.component_info=componentInfo;update();
  el('model-asr').click();
  for (const key of speechOrder) {
    change('model-asr',key);
    const pairs=menuItems('model-mt').map(item=>item.value);
    if (pairs.join()!==expectedPairs(key).join() || pairs.some(id=>p(id).qwen!==key ||
        Boolean(experimentalSpeech[key])!==(p(id).access==='experimental'))) return 'wrong pairs for '+key+' '+pairs;
  }
  const search=term=>{
    el('model-search').value=term;el('model-search').dispatchEvent(new Event('input'));
  };
  for (const [term,id] of [['whisper small q8','wsmallq8'],['Whisper turbo Q5','turboq5'],
      ['Whisper Medium Q5_0','wmediumq5'],['small Q8 1.8B Q4','wsmallq8']]) {
    search(term);
    if (menuItems('model-asr').map(item=>item.value).join()!==id || !go.dataset.id.startsWith(id+'_'))
      return 'speech precision matched a translator instead: '+term+' '+go.dataset.id;
  }
  fullCatalog([baseSpeech,'hy7q4','hy18q8','wsmall']);update();
  el('model-installed-filter').click();search('Whisper Small Q8');
  if (!el('model-asr').disabled || !go.hidden) return 'substituted installed Small Q5 with Q8 translation';
  el('model-installed-filter').click();
  fullCatalog([baseSpeech,'hy7q4','hy18q8']);update();
  search('시험용');
  if (menuItems('model-asr').map(item=>item.value).join()!==Object.keys(experimentalSpeech).join())
    return 'experimental model filter';
  for (const term of ['Whisper Medium 7B','Whisper Medium Q8','Whisper Small Q8 7B','Small 1.8B Q5']) {
    search(term);
    if (!el('model-asr').disabled || !go.hidden) return 'invented a matching model for '+term;
  }
  search('Small 7B Q8');
  if (go.dataset.id!=='wsmall_hy7q8' || menuItems('model-mt').length!==1)
    return 'applied translation precision to the speech model';
  search('Whisper Medium Q5_0');
  if (menuItems('model-asr').map(item=>item.value).join()!=='wmediumq5' ||
      menuItems('model-mt').map(item=>item.value).join()!==expectedPairs('wmediumq5').join())
    return 'medium filter';
  change('model-mt',target);search('');el('model-asr').click();
  for (const item of model.profiles) {
    if (item.access==='experimental') Object.assign(item,{memory_bytes:4*gib,test_deferred:true});
    if (item.qwen==='wsmall') Object.assign(item,{test_first:true,test_blocked:true,memory_bytes:11*gib});
    if (item.qwen==='turbo') Object.assign(item,{test_first:true,test_deferred:true,memory_bytes:10.5*gib});
  }
  model.resource_warning=cpu;
  for (const [lang,tag,pause,stop] of [['ko','시험용','검사 보류','검사 불가'],['en','Experimental','Test on hold','Cannot test']]) {
    update(lang);
    const shared=panel.querySelectorAll('.catalog-hold');
    if (shared.length!==1 || !shared[0].textContent.includes(pause) || !shared[0].textContent.includes('CPU') ||
        hold('wsmall')!==stop || hold('turbo')!==pause || !row('turbo').querySelector('.component-test').title.includes('0.5 GiB') ||
        speechRows().join()!==speechOrder.join() || row(baseSpeech).querySelector('.component-hold') ||
        document.activeElement!==row('wmediumq5')) return 'shared and individual test limits '+lang;
    for (const key of Object.keys(experimentalSpeech)) {
      const item=row(key);
      if (!item.querySelector('.component-hold') || hold(key) || !item.title.includes('CPU') ||
          ![tag,pause,'CPU','4 GiB'].every(label=>item.getAttribute('aria-label').includes(label)))
        return 'missing accessible limits for '+key;
    }
  }
  search('Experimental');
  if (speechRows().join()!==Object.keys(experimentalSpeech).join() || panel.querySelectorAll('.catalog-hold').length!==1 ||
      panel.querySelector('.component-hold, .component-test') || !row('wmediumq5').title.includes('CPU'))
    return 'a common hold should appear only once when all matches are affected';
  search('');model.resource_warning='';
  for (const item of model.profiles) if (item.access==='experimental') item.test_deferred=false;
  update('en');
  if (panel.querySelector('.catalog-hold') || hold('wmediumq5')) return 'stale temporary warning';
  row('wmediumq5').click();el('model-details').open=true;
  if (el('custom-access').innerText!=='Experimental' || el('custom-fit').innerText!=='Test before use' ||
      !el('model-pair').innerText.includes(p(target).translation) || !note.innerText.includes('then decide') ||
      !infoMatches(target) || !el('model-details').innerText.includes('Experimental') ||
      /Apple M4 Pro|Reference samples|%|[가-힣]/.test(el('model-details').innerText) ||
      go.dataset.command!=='trial_models' || sent.length!==catalogStart || !await send(go,'trial_models',target))
    return 'experimental selection missing explicit trial or translator guidance';
  el('model-details').open=false;
  const closeDuring=async (action,stage='testing')=>{
    model.job={id:target,action,stage};
    update();
    dialog.close();
    await new Promise(resolve=>setTimeout(resolve,30));
  };
  await closeDuring('trial');
  Object.assign(model,{job:{id:target,action:'trial',stage:'ready',test_deferred:true}});
  fullCatalog([baseSpeech,'hy7q4','hy18q8','wmediumq5']);
  // A downloaded file and an explicitly successful local test are distinct.
  const trialPair=p(target);
  delete trialPair.test_first;update();
  el('models-button').click();
  if (!dialog.open || go.dataset.id!==target) return 'lost deferred experimental test on reopen';
  if (go.dataset.command!=='benchmark_models' || !await send(go,'benchmark_models',target))
    return 'downloaded experimental pair skipped the local test';
  await closeDuring('benchmark',platform==='macos' ? 'verifying' : 'testing');
  Object.assign(trialPair,{test_first:false,slow:false,first_ms:1100,final_ms:500,asr_ratio:0.4,suitability:'measured_good'});
  model.job={id:target,action:'benchmark',stage:'ready',measurement:{slow:false,limited:false}};update();
  el('models-button').click();
  if (sent.length!==catalogStart+2 || go.dataset.command!=='activate_profile' || go.dataset.id!==target ||
      el('custom-access').innerText!=='시험용' || model.active!==previousId || !dialog.open)
    return 'test completion changed the active pair';
  trialPair.expired=true;update();
  if (go.dataset.command!=='benchmark_models') return 'expired experimental test allowed activation';
  trialPair.expired=false;update();
  if (!await send(go,'activate_profile',target)) return 'tested experimental pair could not be selected';
  model.active=target;model.job={id:target,action:'activate',stage:'ready'};update();
  if (dialog.open || !el('models-button').getAttribute('aria-label').includes('시험용') ||
      !el('use-asr-terms').disabled || !el('asr-terms-help').textContent.includes('Whisper'))
    return 'active model lost access label or Whisper term restrictions';
  el('models-button').click();el('model-installed').click();
  if (!primaryPair(target) || !manage(target).innerText.includes('시험용') ||
      command('activate_profile') || sent.length!==catalogStart+3) return 'installed experimental pair';
  if (!command('benchmark_models')?.offsetHeight) manage(target).click();
  if (!await send(command('benchmark_models'),'benchmark_models',target)) return 'installed pair benchmark unavailable';
  await closeDuring('benchmark','verifying');
  model.job={id:target,action:'benchmark',stage:'ready',measurement:{slow:false,limited:false}};update();
  el('models-button').click();
  if (!dialog.open || el('model-custom').getAttribute('aria-pressed')!=='true' ||
      el('model-mt').value!==target || sent.length!==catalogStart+4) return 'lost installed pair benchmark during verification';
  return uiErrors.join(' ') || 'ok';
  """

// Feed the native payload straight to the Mac bridge. Do not use fullCatalog(),
// scanFiles() or presetParts() here, even to fill in missing report fields.
let reportChecks = """
  const dialog=el('models-dialog'), panel=el('model-catalog'), go=el('install-models');
  const download=picker('.download-only'), search=el('model-search');
  const original=JSON.stringify(report);
  if (dialog.open) dialog.close();
  document.documentElement.dataset.theme=theme;
  window.model=report;
  const update=()=>cueReceive({phase:'idle',models:report,language:{locale:'ko',...report.context}});
  update();
  if (!dialog.open) el('models-button').click();
  if (!dialog.open || !el('model-custom').offsetHeight || el('model-custom').innerText!=='전체 모델' || report.active)
    return 'expected initial setup with no active model';
  if (optionIds().some(id=>report.profiles.find(p=>p.id===id)?.access==='experimental'))
    return 'experimental pair appeared in recommendations';
  el('model-custom').click();
  const asr=el('model-asr'), mt=el('model-mt');
  if (!asr.innerText.includes('음성 인식') || menuItems(asr.id).map(row=>row.value).join()!==speechOrder.join())
    return 'incorrect unfiltered recognition catalog';
  search.value='Whisper Small Q8';search.dispatchEvent(new Event('input'));
  if (asr.value!=='wsmallq8' || menuItems(asr.id).length!==1 ||
      menuItems(mt.id).map(row=>row.value).join()!==expectedPairs('wsmallq8').join())
    return 'search did not isolate the speech model';
  search.value='';search.dispatchEvent(new Event('input'));
  // A 7B translator cannot follow the switch to an experimental recognizer.
  change(asr.id,'wsmall');change(mt.id,'wsmall_hy7q4');change(asr.id,'wsmallq8');
  if (!expectedPairs('wsmallq8').includes(mt.value)) return 'incompatible translator carried over';
  for (const key of whisperOrder) {
    change(asr.id,key);
    const ids=menuItems(mt.id).map(item=>item.value);
    if (ids.join()!==expectedPairs(key).join()) return 'wrong translators for '+key+': '+ids;
    for (const id of ids.slice(0,2)) {
      change(mt.id,id);
      update();
      const p=report.profiles.find(pair=>pair.id===id);
      const trial=!!experimentalSpeech[key], staged=installed && trial && p.hy==='hy18q4';
      if (asr.value!==key || mt.value!==id || p.qwen!==key || id!==key+'_'+p.hy ||
          asr.querySelector('strong').innerText!==p.asr || mt.querySelector('strong').innerText!==p.translation ||
          (p.access==='experimental')!==trial || (el('custom-access').innerText==='시험용')!==trial ||
          p.installed!==staged || !p.test_first) return 'incorrect preview or inventory for '+id;
      if (!go.offsetHeight || go.dataset.id!==id || go.dataset.command!==(staged?'benchmark_models':'trial_models') ||
          go.innerText!==(staged?'성능 측정':'다운로드 후 검사') || go.disabled!==p.test_deferred ||
          download.hidden!==staged || (!staged && (download.disabled || download.dataset.id!==id)) ||
          (p.test_deferred && !el('custom-reason').innerText)) return 'incorrect test or download action for '+id;
      if (go.disabled) go.click();
    }
  }
  if (report.profiles.filter(p=>p.access==='experimental').length!==6) return 'expected six trial pairs';
  // Narrow the view with the real search field to show all five rows together.
  search.value='Whisper';search.dispatchEvent(new Event('input'));
  change(asr.id,'wmediumq5');change(mt.id,'wmediumq5_hy18q4');asr.click();
  const rows=[...panel.querySelectorAll('button')];
  if (rows.map(row=>row.value).join()!==whisperOrder.join()) return 'incorrect Whisper search order';
  for (const row of rows) {
    const info=report.component_info[row.value];
    if (!row.innerText.includes(info.variant) || !speechScoresMatch(row,report.component_info) ||
        !!row.querySelector('.component-access')!==!!experimentalSpeech[row.value] ||
        !!row.querySelector('small')!==(installed && !!experimentalSpeech[row.value]))
      return 'wrong name, score, badge or installation status for '+row.value;
  }
  if (report.resource_warning?.includes('CPU') && !panel.innerText.includes('CPU')) return 'missing CPU warning';
  if (rows.some(row=>row.getBoundingClientRect().bottom>dialog.getBoundingClientRect().bottom))
    return 'Whisper search results extend below the initial Mac window';
  if (JSON.stringify(report)!==original) return 'browsing changed the host report';
  return 'ok';
  """

@MainActor
func inspectReports(_ view: WKWebView, in folder: URL) async throws {
  let freshOnly = CommandLine.arguments.contains("--fresh-only")
  for (name, theme) in [("fresh", "light"), ("installed", "dark")] where name == "fresh" || !freshOnly {
    view.setFrameSize(NSSize(width: 720, height: 840))
    currentCase = "Mac model report " + name
    let data = try Data(contentsOf: folder.appendingPathComponent(name + ".json"))
    let report = try JSONSerialization.jsonObject(with: data)
    let result = try await view.callAsyncJavaScript(
      reportChecks, arguments: ["report": report, "installed": name == "installed", "theme": theme],
      in: nil, contentWorld: .page) as? String
    guard result == "ok" else {
      print(currentCase, result ?? "Unexpected JS error")
      exit(1)
    }
    // Allow extra room for the comparison legend and CPU warning on the longer menus.
    for (screen, height, action) in [
      ("speech", 920, "el('models-dialog').scrollTop=0"),
      ("translation", 840, "el('model-mt').click()"),
      ("q4", 840, "el('model-catalog').querySelector('button[value=wmediumq5_hy18q4]').click()"),
      ("q8", 840, "change('model-mt','wmediumq5_hy18q8')"),
      ("catalog", 1060, """
        el('model-search').value='';el('model-search').dispatchEvent(new Event('input'));
        el('model-asr').click();el('model-asr').scrollIntoView({block:'start'})
        """),
    ] {
      view.setFrameSize(NSSize(width: 720, height: height))
      currentCase = "\(name)-\(theme)-\(screen)"
      let check = try await view.evaluateJavaScript("""
        (() => {
          \(action);
          const dialog=el('models-dialog'), panel=el('model-catalog');
          const buttons=panel.hidden ? [el('install-models')] : [...panel.querySelectorAll('button')];
          if (buttons.length!==({speech:5,translation:2,q4:1,q8:1,catalog:speechOrder.length})['\(screen)'])
            return 'unexpected number of options';
          for (const button of buttons) {
            const rect=button.getBoundingClientRect();
            if (!rect.height || rect.top<dialog.querySelector('.dialog-heading').getBoundingClientRect().bottom ||
                rect.bottom>dialog.getBoundingClientRect().bottom || button.scrollWidth>button.clientWidth+1)
              return 'clipped '+button.innerText;
          }
          if (sent[0]?.type!=='ready' || sent.slice(1).some(message=>
              message.type!=='refresh_model_catalog' || !model.can_refresh_catalog))
            return 'unexpected command '+sent.map(message=>message.type);
          return uiErrors.join(' ') || 'ok';
        })()
        """) as? String
      guard check == "ok" else {
        print(currentCase, check ?? "Unexpected JS error")
        exit(1)
      }
      if let output {
        let image = try await view.takeSnapshot(configuration: nil)
        let bitmap = NSBitmapImageRep(data: image.tiffRepresentation!)!
        try bitmap.representation(using: .png, properties: [:])!.write(
          to: output.appendingPathComponent(currentCase + ".png"))
      }
    }
    print("Passed Mac model report", name, "— 5 Whisper recognizers, 10 previews and no model commands")
  }
}

@MainActor
final class DesktopTest: NSObject, WKNavigationDelegate {
  let view: WKWebView = {
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    // The layout matrix runs offscreen. Keep JavaScript and layout active between evaluations.
    if #available(macOS 14.0, *) { config.preferences.inactiveSchedulingPolicy = .none }
    return WKWebView(frame: NSRect(x: 0, y: 0, width: 520, height: 560), configuration: config)
  }()
  private var pressurePlatforms = reports == nil ? ["windows", "linux", "macos"] : []
  func load() {
    let platform = pressurePlatforms.first ?? "macos"
    let page = platform == "macos" ? html
      : html.replacingOccurrences(of: "data-theme=\"system\"", with: "data-theme=\"system\" data-desktop=\"\(platform)\"")
    view.loadHTMLString(page, baseURL: nil)
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    Task {
      do {
        if let reports {
          try await inspectReports(webView, in: reports)
          exit(0)
        }
        if !pressurePlatforms.isEmpty {
          let platform = pressurePlatforms.removeFirst()
          currentCase = "Reanalysis and test resume on " + platform
          let result = try await webView.callAsyncJavaScript(
            pressureChecks, arguments: ["platform": platform], in: nil, contentWorld: .page) as? String
          guard result == "ok" else {
            print(currentCase, result ?? "Unexpected JS error")
            exit(1)
          }
          print("Passed", currentCase)
          if pressurePlatforms.isEmpty && CommandLine.arguments.contains("--pressure") { exit(0) }
          load()
          return
        }
        try await inspectLayout(
          webView, evaluate: { try await webView.evaluateJavaScript($0) as? String },
          snapshot: {
            let image = try await webView.takeSnapshot(configuration: nil)
            return NSBitmapImageRep(data: image.tiffRepresentation!)!
          })
      } catch {
        print(currentCase, error)
        exit(1)
      }
    }
  }
  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    print("WKWebView content process terminated")
    exit(1)
  }
}

@MainActor
class SetupTest: NSObject, WebFrameLoadDelegate {
  let view = WebView(frame: NSRect(x: 0, y: 0, width: 520, height: 560))
  func check(_ script: String, _ name: String? = nil) {
    let result = view.stringByEvaluatingJavaScript(from: script)
    guard result == "true" else {
      print("Failed", script, result ?? "JS exception")
      exit(1)
    }
    if let name, let output {
      let root = view.mainFrame.frameView.documentView!
      root.layoutSubtreeIfNeeded()
      let image = root.bitmapImageRepForCachingDisplay(in: view.bounds)!
      root.cacheDisplay(in: view.bounds, to: image)
      try! image.representation(using: .png, properties: [:])!.write(
        to: output.appendingPathComponent(name + ".png"))
    }
  }

  func webView(_ sender: WebView!, didFinishLoadFor frame: WebFrame!) {
    guard frame == view.mainFrame else { return }
    if CommandLine.arguments.contains("--layout") {
      Task {
        try await inspectLayout(
          view, evaluate: { self.view.stringByEvaluatingJavaScript(from: $0) },
          snapshot: {
            let root = self.view.mainFrame.frameView.documentView!
            root.layoutSubtreeIfNeeded()
            let image = root.bitmapImageRepForCachingDisplay(in: self.view.bounds)!
            root.cacheDisplay(in: self.view.bounds, to: image)
            return image
          })
      }
      return
    }
    check(
      """
      cueReceive({phase:'idle',library:{show:true},models:{scanning:true}});
      cueReceive({phase:'idle',models:{scanning:true}});
      !el('models-dialog').open && el('record-button').disabled && el('models-label').textContent==='확인 중'
      """)
    check(
      """
      model.can_refresh_catalog=true;refresh();delete model.can_refresh_catalog;
      el('models-dialog').open && !el('model-details').open && !el('settings-dialog').open &&
      !el('settings-dialog').querySelector('.model-picker') && sent.length===1
      """)
    check(
      """
      el('close-models').click(); refresh();
      !el('models-dialog').open && el('record-label').textContent==='모델 설치' && el('models-label').textContent==='모델 설치'
      """)
    check(
      """
      el('record-button').click();
      el('models-dialog').open && sent.length===1
      """)
    check(
      """
      el('close-models').click();
      document.dispatchEvent(new KeyboardEvent('keydown', {key:'Enter',metaKey:true}));
      sent.length === 1 && last('ready') && !el('session-controls').hidden && el('models-dialog').open &&
      el('setup-models').innerText.includes('2.92 GB') && el('setup-models').innerText.includes('2.99 GB') &&
      browse()==='ok'
      """, "initial")
    check(
      """
      const summary=picker('.model-picker');
      summary.dispatchEvent(new WheelEvent('wheel',{deltaX:100,cancelable:true}));
      summary.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight',bubbles:true}));
      selected('balanced') && sent.length===1 && !el('model-options').hidden &&
      el('install-models').innerText==='설치 후 속도 확인' && picker('.setup-message').innerText.includes('영어')
      """)
    check(
      """
      el('model-custom').click(); change('model-asr','qwen17'); change('model-mt','accurate');
      el('install-models').click();
      sent.length===1 && el('model-mt').value==='accurate' && !!picker('.setup-message.warning')?.innerText
      """, "lag-warning")
    check("el('install-models').click(); sent.length===2 && last('install_models','accurate')")
    check(
      "refresh(); el('model-presets').click(); selected('balanced')"
    )
    check(
      """
      el('install-models').click(); el('install-models').click(); el('install-speaker').click();
      el('install-speaker').disabled && sent.length===3 && last('install_models','balanced')
      """)
    check(
      """
      model.job = {id:'balanced', stage:'downloading', received:1340000000, total:2919299682, speed:25000000, eta:63};
      refresh(); el('close-models').click();
      const background = !el('models-dialog').open && el('models-label').textContent==='45%';
      el('models-button').click();
      background && el('models-dialog').open && document.querySelector('#setup-models progress').value === 1340000000
      """, "download")
    check("el('install-models').click(); last('pause_install','balanced')")
    check(
      "model.job.stage='paused'; refresh(); el('install-models').click(); last('resume_install','balanced')"
    )
    check(
      "model.job.stage='downloading'; refresh(); document.querySelector('#setup-models .setup-cancel').click(); last('cancel_install','balanced')"
    )
    check(
      "model.job.stage='verifying'; refresh(); el('install-models').hidden && document.querySelector('#setup-models .setup-cancel').hidden"
    )
    check(
      "model.job.stage='error'; model.job.message='연결 오류'; refresh(); el('setup-models').innerText.includes('연결 오류')"
    )
    check(
      """
      const retry = (action, installed, type) => {
        model.job.action = action;
        model.profiles[1].installed = installed;
        refresh();
        const button = el('install-models');
        if (!type) return !button.hidden && button.dataset.command==='activate_profile' &&
          button.dataset.id==='balanced' && !el('setup-models').innerText.includes('연결 오류');
        button.click();
        return !button.hidden && last(type,'balanced');
      };
      retry('verify',true,'verify_models') && retry('verify',false,'install_models') &&
      retry('install',true,'activate_profile') && retry('activate',true,'activate_profile') &&
      retry('benchmark',true,'benchmark_models') && retry('cancel',false,'cancel_install') &&
      retry('remove_components',true,'')
      """)
    check(
      """
      const speakerAction=el('install-speaker'), speakerStatus=el('speaker-installed');
      const speakerRow=el('speaker-model'), storageButton=el('manage-storage');
      const speakerJob = (stage, command, button=el('install-models')) => {
        model.job={id:'speaker',action:'install',stage,received:10000000,total:speakerBytes};
        refresh();
        const before=sent.length;
        speakerAction.click();
        if (!speakerHidden() || el('remove-dialog').open || sent.length!==before ||
            !picker('.setup-title').innerText.includes('화자 구분') || !button.offsetHeight) return false;
        button.click();
        return sent.length===before+1 && last(command,'speaker');
      };
      model.profiles[1].installed=false;
      speakerJob('downloading','cancel_install',picker('.setup-cancel'))
      """)
    check(
      """
      model.job={}; refresh();
      compare('efficient');
      model.free_bytes=model.speaker_profile.required_bytes; refresh();
      speakerSetup(false) && !speakerAction.disabled && el('install-models').disabled
      """)
    check(
      """
      model.free_bytes=48300000000; refresh();
      const firstPairSpace=picker('.setup-space').innerText, firstInstall=sent.length;
      speakerAction.click(); el('install-models').click(); speakerAction.click();
      firstPairSpace.includes('3.82 GB') && firstPairSpace.includes('3.88 GB') &&
      !model.active && speakerSetup(false) && speakerAction.disabled && selected('efficient') &&
      sent.length===firstInstall+1 && last('install_models','speaker') &&
      speakerJob('downloading','pause_install') && speakerJob('paused','resume_install') &&
      speakerJob('error','install_models')
      """)
    check(
      """
      setSpeaker(true);
      model.job={id:'speaker',action:'install',stage:'testing'};
      refresh();
      const speakerTesting=speakerHidden() && picker('.setup-title').innerText.includes('실행 확인 중')
        && el('install-models').hidden;
      speakerTesting && speakerJob('error','verify_models')
      """)
    check(
      """
      const speakerReady = () => {
        setSpeaker(true);
        model.job={id:'speaker',action:'install',stage:'ready',message:'화자 구분 준비를 마쳤습니다.'};
        refresh();
      };
      speakerReady();
      const captionInstall=el('install-models'), afterSpeakerChecks=sent.length;
      speakerAction.click();
      el('models-dialog').open && speakerSetup(true) && !el('remove-dialog').open &&
      el('record-label').innerText==='모델 설치' && selected('efficient') && presetMatches('efficient') &&
      !captionInstall.hidden && !captionInstall.disabled && captionInstall.dataset.id==='efficient' &&
      captionInstall.dataset.command==='install_models' && picker('.setup-space').innerText===firstPairSpace &&
      !picker('.setup-message').innerText.includes('인식 강화') && sent.length===afterSpeakerChecks
      """)
    check(
      "captionInstall.click(); last('install_models','efficient') && sent.length===afterSpeakerChecks+1"
    )
    check(
      """
      model.job={}; setSpeaker(false); refresh();
      compare('efficient');
      const beforeSwitch=sent.length;
      speakerAction.click();
      model.job={id:'speaker',stage:'error',action:'install',message:'저장 오류'};
      refresh(); picker('.model-other').click();
      const canInstallPair=selected('efficient') && !captionInstall.hidden && !captionInstall.disabled;
      captionInstall.click();
      canInstallPair && sent[beforeSwitch].id==='speaker' && last('install_models','efficient') &&
      sent.length===beforeSwitch+2
      """)
    check(
      """
      model.job={id:'efficient',stage:'error',action:'trial',message:'저장 오류'};
      model.trial='efficient'; model.trial_reason='memory'; refresh();
      const trialRetry=captionInstall.dataset.command==='trial_models';
      picker('.model-other').click();
      trialRetry && selected('balanced') && picker('.model-option.trial').dataset.id==='efficient'
      """)
    check(
      """
      model.job={}; model.recommended=''; refresh();
      const trialStart=sent.length;
      compare('efficient');
      const candidate=selected('efficient') && picker('.model-picker .model-tag').innerText==='검사 후 선택' &&
        picker('.model-picker .model-reason').innerText.includes('메모리') &&
        !captionInstall.hidden && captionInstall.innerText==='다운로드 후 검사';
      captionInstall.click();
      candidate && sent.length===trialStart+1 && last('trial_models','efficient')
      """)
    check(
      """
      profiles[3].installed=true; profiles[3].preset=false;
      model.trial=''; profiles[3].suitability='measured_good';
      const preTrialTiers=model.tiers;
      model.tiers=['light','balanced','accurate'];
      model.job={id:'efficient',stage:'ready',action:'trial',measurement:{slow:false,limited:false}}; refresh();
      !el('model-customize').hidden && captionInstall.dataset.id==='efficient' &&
        captionInstall.dataset.command==='activate_profile' && !captionInstall.hidden &&
        !captionInstall.disabled && sent.length===trialStart+1
      """)
    check(
      """
      model.tiers=preTrialTiers; model.trial='efficient'; profiles[3].suitability='unknown';
      model.job={}; refresh(); el('model-presets').click(); compare('efficient');
      const installedTrial=captionInstall.dataset.command==='benchmark_models' && selected('efficient');
      delete profiles[3].preset;
      model.job={id:'efficient',stage:'error',action:'trial',message:'검사 오류'}; refresh();
      captionInstall.click();
      installedTrial && last('benchmark_models','efficient') && sent.length===trialStart+2
      """)
    check(
      """
      model.trial=''; profiles[3].suitability='measured_good';
      model.job={id:'efficient',stage:'ready',action:'benchmark',measurement:{slow:false,limited:false}}; refresh();
      selected('efficient') && captionInstall.dataset.command==='activate_profile' &&
        !captionInstall.hidden && sent.length===trialStart+2
      """)
    check(
      """
      model.trial=''; profiles[3].suitability='unknown'; profiles[3].needs_review=true;
      model.job={id:'efficient',stage:'ready',action:'benchmark',measurement:{needs_review:true,limited:true}};refresh();
      const requiresRetest=captionInstall.dataset.command==='benchmark_models' &&
        !captionInstall.disabled && !captionInstall.hidden;
      delete profiles[3].needs_review;
      requiresRetest && sent.length===trialStart+2
      """)
    check(
      """
      profiles[3].suitability='content_warning'; profiles[3].content_warning=true;
      profiles[3].suitability_reason='샘플의 숫자나 핵심 표현을 확인하지 못했습니다. 다른 구성과 비교해 보세요.';
      model.job={id:'efficient',stage:'ready',action:'benchmark',measurement:{content_warning:true,limited:false}};refresh();
      const contentReview=captionInstall.dataset.command==='activate_profile' &&
        !captionInstall.disabled && !captionInstall.hidden &&
        picker('.model-reason').innerText.includes('핵심 표현');
      delete profiles[3].content_warning; delete profiles[3].suitability_reason;
      contentReview && sent.length===trialStart+2
      """)
    check(
      """
      profiles[3].suitability='unknown'; model.trial='efficient';
      model.job={id:'efficient',stage:'error',action:'activate'}; refresh();
      const safeRetry=captionInstall.dataset.command==='benchmark_models';
      profiles[3].installed=false; model.job.action='install'; refresh();
      const safeInstall=captionInstall.dataset.command==='trial_models';
      model.job.action='verify'; refresh();
      safeRetry && safeInstall && captionInstall.dataset.command==='trial_models'
      """)
    check(
      """
      model.stale_selection=true; model.trial=''; profiles[3].test_first=true;
      model.free_bytes=profiles[3].stage_required_bytes-1; refresh();
      const repairSpace=captionInstall.dataset.command==='download_models' && captionInstall.disabled &&
        picker('.setup-space').innerText.includes('다운로드만 할 때 필요한 공간');
      model.free_bytes++; refresh();
      const repairStart=sent.length;
      captionInstall.click();
      repairSpace && repairStart===trialStart+2 && sent.length===repairStart+1 && last('download_models','efficient')
      """)
    check(
      """
      model.job={}; refresh(); compare('efficient');
      const repairOnly=captionInstall.dataset.command==='download_models' && !captionInstall.hidden &&
        !captionInstall.disabled && picker('.download-only').hidden && picker('.setup-message').innerText.includes('먼저 파일');
      delete model.stale_selection; profiles[3].installed=true;
      model.job={id:'efficient',stage:'ready',action:'download'}; refresh();
      const repairTest=captionInstall.dataset.command==='benchmark_models' && !captionInstall.disabled;
      profiles[3].installed=false; delete profiles[3].test_first;
      repairOnly && repairTest && last('download_models','efficient')
      """)
    check(
      """
      model.selection_unreadable=true;
      model.job={stage:'error',message:'기존 모델 선택 정보를 읽을 수 없습니다. 모델 폴더를 확인하세요.'};
      refresh(); picker('.model-other').click(); compare('efficient');
      const readOnlyPick=selected('efficient') && captionInstall.disabled &&
        picker('.setup-message').innerText.includes('모델 폴더') && !el('analyze-device').disabled;
      captionInstall.click();
      delete model.selection_unreadable;
      readOnlyPick && last('download_models','efficient')
      """)
    check(
      """
      model.trial=''; model.free_bytes=1000000000;
      model.job={id:'efficient',stage:'paused',action:'trial',received:100,total:500}; refresh();
      const scanTrial=el('analyze-device');
      const needsRoom=captionInstall.disabled && !scanTrial.disabled &&
        picker('.setup-space').innerText.includes('3.88 GB') && el('setup-device').innerText.includes('1 GB');
      scanTrial.click();
      needsRoom && last('analyze_device') && scanTrial.disabled
      """)
    check(
      """
      model.free_bytes=48300000000; refresh();
      captionInstall.click();
      last('resume_install','efficient') && sent.length===repairStart+3
      """)
    check(
      """
      const pausedSpace = (id, action, required, amount) => {
        model.free_bytes=required-1;
        model.job={id,stage:'paused',action,received:100,total:500}; refresh();
        if (!captionInstall.disabled || scanTrial.disabled || !picker('.setup-space').innerText.includes(amount)) return false;
        scanTrial.click();
        if (!last('analyze_device') || !scanTrial.disabled) return false;
        model.free_bytes=required; refresh();
        const count=sent.length;
        captionInstall.click();
        return sent.length===count+1 && last('resume_install',id);
      };
      pausedSpace('speaker','install',model.speaker_profile.required_bytes,'93.64 MB') &&
        pausedSpace('efficient','install',profiles[3].required_bytes,'3.88 GB') &&
        pausedSpace('efficient','download',profiles[3].stage_required_bytes,'4.35 GB')
      """)
    check(
      """
      model.free_bytes=48300000000;
      model.job={id:'efficient',stage:'error',action:'trial'}; refresh();
      picker('.model-other').click();
      const noDefault=captionInstall.hidden && captionInstall.disabled;
      compare('light');
      noDefault && !captionInstall.hidden && captionInstall.dataset.command==='install_models'
      """)
    check(
      """
      setSpeaker(false); model.job={}; model.recommended=''; model.reason='Metal 장치 없음';
      model.profiles=profiles.map(p=>({...p,suitability:'unsupported',available:false}));
      refresh();
      el('install-models').disabled && el('setup-models').innerText.includes('Metal 장치 없음')
      """)
    check(
      "model.profiles=[]; refresh(); el('analyze-device').click(); speakerHidden() && last('analyze_device')"
    )
    check(
      "model.profiles=profiles; model.free_bytes=1; refresh(); el('install-models').disabled && el('setup-models').innerText.includes('디스크 공간이 부족') && el('setup-device').innerText.includes('1 B')"
    )
    check(
      """
      model.free_bytes=48300000000; model.recommended='balanced'; model.active='balanced'; model.hy=model.qwen=model.profiles[1].installed=true;
      model.previous='light'; model.profiles[0].installed=true; refresh();
      !el('models-dialog').open && !el('session-controls').hidden && !sent.some(p=>p.type==='start')
      """)
    check(
      """
      model.job={id:'balanced',stage:'ready',measurement:{slow:true}};
      model.recommended='light'; refresh();
      !el('suggest-model').hidden && el('suggest-model').innerText.includes('가볍게') && !sent.some(p=>p.type==='start')
      """)
    check(
      """
      model.job.measurement={content_warning:true,limited:false,slow:false}; refresh();
      !el('suggest-model').hidden && el('empty-title').textContent==='샘플 내용 확인 필요' &&
        el('empty-instruction').textContent.includes('핵심 표현')
      """)
    check("model.job={}; model.recommended='balanced';refresh();el('suggest-model').hidden")
    check(
      """
      model.retest_required=true;refresh();
      const rejected=el('empty-title').textContent==='샘플 번역 확인 필요' &&
        el('empty-instruction').textContent.includes('다시 검사');
      model.retest_required=false;refresh();
      rejected && !sent.some(p=>p.type==='start')
      """)
    check(
      """
      el('settings-button').click(); el('theme').value='light'; el('theme').dispatchEvent(new Event('change'));
      document.documentElement.dataset.theme==='light' && last('set_theme') &&
      el('settings-dialog').scrollWidth <= el('settings-dialog').clientWidth
      """, "settings")
    check(
      """
      el('settings-dialog').close(); el('models-button').click();
      model.job={stage:'ready', id:'accurate', message:'기존 구성을 유지했습니다.'};
      refresh();
      selected('balanced') && picker('.setup-message').innerText.includes('기존 구성을 유지했습니다.')
      """)
    check(
      """
      model.job={stage:'ready',id:'balanced',message:'샘플 번역을 마쳤습니다.',measurement:{slow:false,limited:false}};
      refresh();
      const currentSummary=picker('.setup-message').innerText;
      compare('light');
      const otherSummary=picker('.setup-message').innerText;
      compare('balanced');
      el('model-installed').click();
      const librarySummary=el('installed-message').innerText;
      model.job={stage:'ready',id:'balanced',message:'자막이 밀릴 수 있습니다.',measurement:{limited:true}};
      refresh();
      const libraryWarning=el('installed-message').innerText;
      el('model-presets').click();
      !currentSummary && !otherSummary && !librarySummary && libraryWarning.includes('자막이 밀릴') &&
      picker('.setup-message').innerText.includes('자막이 밀릴')
      """)
    check(
      """
      model.job={}; model.recommended='light'; refresh();
      selected('balanced') && el('install-models').hidden &&
      picker('.model-option.recommended').dataset.id==='light'
      """)
    check(
      """
      model.recommended='accurate'; profiles[2].usage_warning='recognition'; refresh();
      !picker('.model-option.recommended') && optionIds().includes('accurate') && selected('balanced')
      """)
    check(
      """
      compare('light');
      model.job={stage:'error',id:'balanced',action:'verify',message:'검증 오류'}; refresh();
      picker('.setup-message').innerText.includes('검증 오류') && picker('.model-picker').hidden
      """)
    check(
      """
      picker('.model-other').click();
      selected('balanced') && !picker('.model-option.recommended') && !picker('.model-picker').hidden
      """)
    check(
      """
      delete profiles[2].usage_warning; model.job={}; model.recommended='balanced'; refresh();
      const beforeSpeaker=sent.length;
      delete model.speaker_profile;
      refresh(); speakerAction.click();
      const absentSpeaker=speakerHidden() && !el('remove-dialog').open;
      setSpeaker(false); refresh();
      el('model-installed').click();
      speakerAction.click();
      absentSpeaker && speakerHidden() && !el('remove-dialog').open && sent.length===beforeSpeaker
      """)
    check(
      """
      el('model-presets').click();
      model.free_bytes=1; refresh(); speakerAction.click();
      speakerSetup(false) && speakerAction.disabled && el('speaker-notice').innerText.includes('공간 부족') &&
      el('speaker-notice').innerText.includes('93.64 MB') && sent.length===beforeSpeaker
      """)
    check(
      """
      model.free_bytes=48300000000;
      setSpeaker(false,{available:false,reason:'현재 기기에서는 설치할 수 없습니다.'});
      refresh(); speakerAction.click();
      speakerSetup(false) && speakerAction.disabled && el('speaker-notice').innerText==='이 컴퓨터에서는 설치할 수 없습니다.' &&
      sent.length===beforeSpeaker
      """)
    check(
      """
      setSpeaker(false,{partial_bytes:16534404,download_bytes:10000000});
      refresh('live'); speakerAction.click();
      const liveInstallBlocked=speakerAction.disabled && sent.length===beforeSpeaker;
      refresh();
      liveInstallBlocked && speakerSetup(false) && !speakerAction.disabled &&
      el('speaker-notice').innerText==='남은 다운로드 10 MB'
      """)
    check(
      """
      el('model-custom').click();
      change('model-asr','qwen17'); change('model-mt','efficient');
      const customSpace=picker('.setup-space').innerText;
      const customSpeaker=speakerSetup(false) && !speakerAction.disabled &&
        el('speaker-notice').innerText==='남은 다운로드 10 MB';
      speakerAction.click(); speakerAction.click(); picker('.download-only').click();
      customSpeaker && last('install_models','speaker') && sent.length===beforeSpeaker+1 && speakerAction.disabled
      """)
    check(
      """
      model.job={id:'speaker',stage:'error',action:'install',message:'연결 오류'};
      refresh(); picker('.model-other').click();
      const restored=el('model-mt').value==='efficient' && speakerSetup(false);
      speakerAction.click();
      model.job={id:'speaker',stage:'verifying',action:'install'}; refresh();
      const verifying=speakerHidden() && el('install-models').hidden;
      speakerReady();
      const customKept=el('model-custom').getAttribute('aria-pressed')==='true' &&
        el('model-asr').value==='qwen17' && el('model-mt').value==='efficient' &&
        el('install-models').dataset.id==='efficient' && picker('.download-only').dataset.id==='efficient' &&
        picker('.setup-space').innerText===customSpace;
      restored && verifying && customKept && model.active==='balanced' && speakerSetup(true) &&
      last('install_models','speaker') && sent.length===beforeSpeaker+2
      """)

    view.setFrameSize(NSSize(width: 860, height: 740))
    check(
      """
      setSpeaker(false); model.job={}; refresh(); el('model-presets').click();
      compare(model.recommended); el('model-details').open=true;
      browse()==='ok' && el('profile-list').querySelectorAll('section').length===1 &&
      !document.querySelector('#profile-list button[aria-label$=" 삭제"]')
      """)
    check(
      """
      compare('light');
      el('profile-list').innerText.includes('이전 구성') && !document.querySelector('#profile-list button[aria-label$=" 삭제"]')
      """, "profiles")
    check("el('install-models').click(); last('activate_profile','light')")
    check(
      """
      refresh('live');
      [...document.querySelectorAll('#profile-list button')].every(button=>button.disabled) &&
      (el('install-models').disabled || el('install-models').hidden)
      """)
    check(
      """
      el('models-dialog').close(); el('settings-button').click();
      cueReceive({phase:'idle', models:model, vocabulary:{value:{terms:[],enabled:false},asr_supported:true}});
      const firstTerm=el('term-rows').querySelector('input');
      firstTerm.value='CueThread';firstTerm.dispatchEvent(new Event('input',{bubbles:true}));
      el('use-asr-terms').click();refresh();el('save-terms').click();
      sent[sent.length-1].type==='save_vocabulary' && sent[sent.length-1].vocabulary.terms[0][0]==='CueThread' &&
        sent[sent.length-1].vocabulary.enabled && el('term-fields').disabled
      """)
    check(
      """
      cueReceive({phase:'idle',models:model,vocabulary:{value:{terms:[['CueThread','']],enabled:true},saved:true,asr_supported:true}});
      refresh('live');el('term-fields').disabled && el('term-count').textContent.includes('1개')
      """)
    check(
      """
      refresh();el('term-rows').querySelector('button').click();el('undo-terms').click();
      el('term-rows').querySelector('input').value==='CueThread' && el('save-terms').disabled
      """)
    check(
      """
      const lang = el('speech-language'), changeLanguage = () => lang.dispatchEvent(new Event('change'));
      const languageState = (phase, bilingual, forced=false, error=null) =>
        cueReceive({phase, models:model, language:{bilingual,forced,error}});
      const beforeLanguage = sent.length;
      const unsupportedHidden = el('recognition-language').hidden;
      languageState('idle',false);
      unsupportedHidden && !el('recognition-language').hidden && lang.value==='en' && !lang.disabled && sent.length===beforeLanguage
      """)
    check(
      """
      lang.value='auto'; changeLanguage();
      sent.length===beforeLanguage+1 && last('set_bilingual') && sent.at(-1).enabled===true && lang.disabled
      """)
    check(
      """
      ['starting','live','finishing'].every(phase=>{
        languageState(phase,true); lang.value='en'; changeLanguage();
        return lang.disabled && lang.value==='auto' && sent.length===beforeLanguage+1;
      }) && el('source-language').textContent==='한·영 자동'
      """)
    check(
      """
      languageState('stopped',true); lang.value='en'; changeLanguage();
      last('set_bilingual') && sent.at(-1).enabled===false && sent.length===beforeLanguage+2
      """)
    check(
      """
      languageState('idle',true,false,'저장 오류');
      lang.value==='auto' && !lang.disabled && el('language-help').textContent==='저장 오류'
      """)
    check("languageState('idle',true,true); lang.disabled && lang.value==='auto'")
    view.setFrameSize(NSSize(width: 520, height: 560))
    check(
      """
      el('settings-dialog').close(); model.active=''; refresh(); el('models-button').click(); el('model-details').open=true;
      const beforeBrowse=sent.length;
      highTiers();
      cueReceive({phase:'idle',models:model,language:{target:'en',recognition:'auto',locale:'en',
        show_original:false,supported:true}});
      const englishFits=[...document.querySelectorAll('.model-option[data-id]')].filter(o=>!o.hidden);
      const translatedFits=picker('.setup-message').innerText.includes('Korean and English audio') && englishFits.length>0 && englishFits.every(o=>
        !/[가-힣]/.test(o.getAttribute('aria-label')) &&
        !/원활|확인 필요|자막 지연 가능|실행 불가/.test(o.textContent));
      refresh();
      translatedFits && optionIds().join()==='efficient,accurate,advanced,maximum' && selected('advanced') &&
      presetMatches('advanced') && el('preset-models').innerText.includes('Hy-MT3 7B Q4_K_M')
      """)
    check(
      """
      compare('maximum');
      selected('maximum') && !el('model-options').hidden &&
      presetMatches('maximum') && el('preset-models').innerText.includes('Hy-MT3 7B Q8_0')
      """)
    check(
      """
      standardTiers();
      optionIds().join()==='light,balanced,efficient,accurate' && selected('balanced') &&
      !el('profile-list').querySelector('button[data-id=maximum]')
      """)
    check(
      """
      highTiers();
      el('model-installed').click();
      manage('light').click();
      manage('light').getAttribute('aria-expanded')==='true' && !!manage('balanced') &&
      !!command('activate_profile') && storageButton.disabled && el('model-details').hidden
      """)
    check(
      """
      el('model-presets').click();
      compare(model.recommended);
      optionIds().join()==='efficient,accurate,advanced,maximum' && selected('advanced') &&
      el('profile-list').querySelectorAll('section').length===1 && sent.length===beforeBrowse
      """)
    check(
      "el('model-installed').click(); command('activate_profile').click(); last('activate_profile','light') && sent.length===beforeBrowse+1"
    )
    check(
      """
      model.job={id:'maximum',stage:'paused',received:123000000,total:10100000000};
      standardTiers();
      picker('.setup-title').innerText.includes('최고 사양') && el('install-models').dataset.id==='maximum'
      """)
    check("el('install-models').click(); last('resume_install','maximum')")
    check(
      """
      const future={...profiles[0], id:'future_v2-3', name:'새 구성', suitability_reason:'', description:'카탈로그 설명', installed:false};
      model.job={};
      model.profiles=[null,{id:'../file'},{id:'speaker'},future,{...future,name:'중복'},...profiles];
      model.tiers=['speaker','../file','missing','future_v2-3','future_v2-3','efficient','balanced','accurate'];
      model.recommended='future_v2-3';
      model.reason='';
      refresh(); el('model-presets').click();
      optionIds().join()==='future_v2-3,efficient,balanced,accurate' &&
      selected('future_v2-3') &&
      picker('.model-picker strong').textContent==='새 구성' &&
      picker('.model-picker .model-reason').textContent==='카탈로그 설명'
      """)
    check("el('install-models').click(); last('install_models','future_v2-3')")
    check(
      """
      const countBeforeComparison=sent.length;
      steadyRecommendation(); steadyMatches()
      """)
    check(
      """
      compare('balanced');
      const cleanNeighbor=selected('balanced') && !picker('.model-picker .model-reason').innerText.includes('메모리') &&
        !picker('.model-load-warning').textContent;
      compare(model.recommended);
      el('model-custom').click();
      cleanNeighbor && el('model-mt').value==='accurate' && el('custom-reason').offsetHeight &&
      el('custom-reason').innerText.includes('메모리')
      """)
    check(
      """
      el('model-installed').click();
      const steadyPair=primaryPair('accurate');
      el('model-presets').click();
      const restoredWarning=steadyMatches();
      model.profiles.find(p=>p.id==='accurate').load_warning='';
      refresh();
      steadyPair && restoredWarning && steadyMatches(false) && sent.length===countBeforeComparison
      """)
    check(
      """
      const lagNotPromoted=optionIds().includes('advanced') && !picker('.model-option.recommended[data-id=advanced]');
      el('model-custom').click(); change('model-asr','qwen17'); change('model-mt','advanced');
      el('install-models').click();
      lagNotPromoted && el('model-mt').value==='advanced' && !!picker('.setup-message.warning') &&
      sent.length===countBeforeComparison
      """)
    check(
      """
      model.job={}; fullCatalog(['qwen06','hy18q4','qwen17','hy18q8']); standardTiers();
      const beforeCustom=sent.length;
      el('model-custom').click();
      change('model-asr','qwen17'); change('model-mt','maximum');
      sent.length===beforeCustom && el('model-mt').value==='maximum' &&
      !picker('.download-only').hidden && !picker('.download-only').disabled
      """)
    check(
      """
      const maximumCost=model.profiles.find(p=>p.id==='maximum');
      model.free_bytes=maximumCost.stage_required_bytes-1; refresh();
      const foregroundOnly=!captionInstall.disabled && picker('.download-only').disabled &&
        picker('.setup-space').querySelectorAll('strong').length===3;
      picker('.download-only').click();
      model.free_bytes++; refresh(); picker('.download-only').click();
      foregroundOnly && picker('.setup-space').querySelectorAll('strong').length===2 &&
        sent.length===beforeCustom+1 && last('download_models','maximum')
      """)
    check(
      """
      model.free_bytes--;
      model.job={id:'maximum',stage:'error',action:'download',message:'연결 오류'}; refresh();
      const blockedRetry=captionInstall.disabled && captionInstall.dataset.command==='download_models' &&
        picker('.setup-space').innerText.includes('다운로드만');
      model.free_bytes=48300000000; refresh();
      picker('.model-other').click();
      el('model-installed').click();
      if (manage('light').getAttribute('aria-expanded')!=='true') manage('light').click();
      command('activate_profile').click();
      blockedRetry && last('activate_profile','light')
      """)
    check(
      """
      model.job={id:'light',stage:'ready',action:'download'};model.active='';model.qwen=model.hy=false;refresh();
      el('models-dialog').open && el('record-label').textContent==='모델 선택'
      """)
    check(
      """
      model.active='light';model.previous='';model.hy=model.qwen=true;model.job={};
      fullCatalog();
      if(!el('models-dialog').open) el('models-button').click();
      el('model-installed').click();
      const cleanup=el('model-cleanup'), review=el('review-removal'), removal=el('remove-dialog');
      const cancelCleanup=el('cancel-cleanup'), cleanupStart=sent.length;
      const previewsOnly=()=>sent.slice(cleanupStart).every(msg=>msg.type==='preview_model_removal');
      setSpeaker(true); refresh();
      const speakerTabCheck=['presets','custom','installed','presets','installed'].every(mode=>{
        el('model-'+mode).click();
        speakerAction.click();
        if(mode==='installed') return el('installed-models').contains(speakerRow) &&
          !speakerStatus.hidden && speakerAction.hidden && speakerAction.disabled && storageButton.offsetHeight &&
          !storageButton.disabled && cleanup.hidden && el('storage-management').hidden &&
          speakerStatus.innerText==='공용' && speakerStatus.title.includes('모든 구성') &&
          el('installed-total').innerText==='설치된 모델 4개 · 4.29 GB' && components().length===3 && speakerIdentity();
        storageButton.click();
        return speakerSetup(true) && cleanup.hidden && !removal.open;
      });
      speakerTabCheck && el('models-heading').innerText==='모델 설치 및 관리' &&
      el('models-dialog').querySelectorAll('#speaker-model').length===1 &&
      el('models-dialog').innerText.split('WeSpeaker').length===2 && sent.length===cleanupStart
      """)
    check(
      """
      refresh('live');storageButton.click();
      const liveRemoveBlocked=storageButton.disabled && cleanup.hidden && !removal.open;
      const protection='기존 버전에서 설치한 모델은 삭제할 수 없습니다.';
      scanFiles({speaker:protection,hy18q4:protection});refresh();storageButton.click();
      const protectedRows=['speaker','hy18q4'].every(key=>{
        const box=fileCheck(key);
        box.click();
        return box.disabled && !box.checked && box.labels[0].querySelector('.component-reason').innerText===protection;
      });
      const headingFocused=document.activeElement===el('models-heading');
      const escapeCleanup=new Event('cancel',{cancelable:true});
      el('models-dialog').dispatchEvent(escapeCleanup);
      liveRemoveBlocked && protectedRows && headingFocused && escapeCleanup.defaultPrevented &&
        cleanup.hidden && !removal.open && document.activeElement===storageButton && sent.length===cleanupStart
      """)
    check(
      """
      const badInventory = [
        inv=>inv.revision='bad',
        inv=>inv.components[0].bytes++,
        inv=>inv.components[0].key='unknown',
        inv=>inv.components.push(inv.components[0]),
        inv=>inv.components.pop()
      ].every(corrupt=>{
        scanFiles();corrupt(model.component_removal);refresh();storageButton.click();
        return cleanup.hidden && !removal.open && sent.length===cleanupStart;
      });
      scanFiles();refresh();storageButton.click();
      const fields=[...el('cleanup-items').querySelectorAll('fieldset')];
      badInventory && !cleanup.hidden && el('close-models').hidden && !el('model-library').offsetHeight &&
        cancelCleanup.offsetHeight && el('models-heading').innerText==='삭제할 모델 선택' &&
        fields.length===2 && fields[0].querySelector('legend').innerText==='추가 모델' &&
        fields[0].contains(fileCheck('hy18q8')) && fields[1].querySelector('legend').innerText.includes('가볍게') &&
        ['qwen06','hy18q4','speaker'].every(k=>fields[1].contains(fileCheck(k))) &&
        fileCheck('qwen06').labels[0].innerText.includes('2개 구성에서 사용') &&
        cleanup.querySelectorAll('input').length===4 && !cleanup.querySelector('input:checked') &&
        review.disabled && el('cleanup-count').innerText==='선택한 모델 없음' && sent.length===cleanupStart
      """)
    check(
      """
      chooseFile('speaker','speaker');
      review.click();
      const waitingPreview=review.disabled && !removal.open && !el('cleanup-space').innerText;
      replyPreview(['speaker']);
      review.click();
      const speakerPrompt=removal.open && el('remove-title').innerText==='화자 구분 모델을 삭제할까요?' &&
        el('confirm-remove').innerText==='모델 삭제' && el('remove-space').innerText.includes('26.53 MB') &&
        removalNames().join()==='WeSpeaker ResNet34 (VoxCeleb)' && el('remove-affected').hidden &&
        el('remove-impact').innerText.includes('모든 구성에서 화자 구분이 꺼집니다.') &&
        document.activeElement===removal.querySelector('[value=cancel]');
      finishReview();
      const backToSelection=document.activeElement===review && fileCheck('speaker').checked;
      chooseFile('speaker');
      waitingPreview && speakerPrompt && backToSelection && review.disabled &&
        !el('cleanup-space').textContent && !el('cleanup-impact').textContent && sent.length===cleanupStart+1
      """)
    check(
      """
      chooseFile('qwen06','qwen06');
      chooseFile('hy18q4','hy18q4','qwen06');
      const twoFiles=['hy18q4','qwen06'];
      const blockedPreview=()=>{
        review.click();
        return review.disabled && !removal.open && !el('cleanup-space').textContent &&
          !el('cleanup-impact').textContent && sent.length===cleanupStart+3;
      };
      replyPreview(['qwen06']);
      const delayed=blockedPreview();
      const invalidPreview=[
        {token:''}, {token:'z'.repeat(64)}, {token:'f'.repeat(63)}, {token:'d'.repeat(65)},
        {bytes:1}, {revision:'f'.repeat(64)}, {current:'balanced'},
        {keys:['qwen06','hy18q4']}, {keys:['hy18q4','hy18q4']}, {keys:['hy18q4','unknown']},
        {affected:['light']}, {affected:['light','unknown']}, {affected:['balanced','balanced']}, {affected:null}
      ].every(change=>{
        replyPreview(twoFiles,change);
        return blockedPreview();
      });
      replyPreview(twoFiles);
      delayed && invalidPreview && !review.disabled && el('cleanup-count').innerText==='2개 선택' &&
        el('cleanup-space').innerText.includes('2.36 GB') && el('cleanup-impact').classList.contains('warning') &&
        el('cleanup-impact').innerText.includes('다시 설치') && previewsOnly()
      """)
    check(
      """
      review.click();
      const groupedRemoval=removal.open && el('remove-title').innerText==='모델 2개를 삭제할까요?' &&
        el('confirm-remove').innerText==='모델 2개 삭제' && el('remove-space').innerText.includes('2.36 GB') &&
        removalNames().sort().join()==='Hy-MT3 1.8B Q4_K_M,Qwen3-ASR 0.6B 8-bit' &&
        el('remove-affected').open && el('remove-affected').querySelectorAll('li').length===2 &&
        ['가볍게','균형 있게'].every(name=>el('remove-affected').innerText.includes(name)) &&
        el('remove-impact').innerText.includes('다시 설치') && el('remove-help').innerText.includes('번역 기록과 녹음');
      finishReview();
      chooseFile('hy18q8','hy18q4','hy18q8','qwen06');
      replyPreview(['hy18q4','hy18q8','qwen06']);
      review.click();
      const allPairsRemoval=removalNames().length===3 && !el('remove-components').innerText.includes('WeSpeaker') &&
        el('remove-space').innerText.includes('4.27 GB');
      finishReview();cancelCleanup.click();
      groupedRemoval && allPairsRemoval && cleanup.hidden && !fileCheck('speaker') && document.activeElement===storageButton &&
        sent.length===cleanupStart+4 && previewsOnly()
      """)
    check(
      """
      setSpeaker(false);
      model.active='balanced'; model.previous='light'; model.recommended='light';
      fullCatalog();
      storageButton.click();chooseFile('hy18q4','hy18q4');replyPreview(['hy18q4']);
      model.retest_required=true;refresh();
      const retestImpact=!el('cleanup-impact').innerText.includes('계속 번역');
      model.retest_required=false;model.unsupported=true;refresh();
      const unsupportedImpact=!el('cleanup-impact').innerText.includes('계속 번역');
      model.unsupported=false;refresh();
      const extraImpact=retestImpact && unsupportedImpact && !el('cleanup-impact').classList.contains('warning') &&
        el('cleanup-impact').innerText.includes('1개 구성 사용 불가');
      review.click();
      extraImpact && sharedRemoval() && previewsOnly()
      """)
    check(
      """
      finishReview();cancelCleanup.click();
      const quickSelection={
        items:model.profiles.filter(p=>p.installed).map(p=>({provider:'local',id:'local:'+p.hy,name:p.translation})),
        local_profile:'light',selected:'local:hy18q4',local:'local:hy18q4',default_local:'local:hy18q8'
      };
      cueReceive({phase:'idle',models:model,translations:quickSelection});
      const extraTranslator = key => components(el('installed-components')).length===1 &&
        el('installed-components').contains(component('mt',key)) && components().length===3;
      primaryPair('light') && extraTranslator('hy18q8') && manage('balanced').innerText.includes('기본 구성') &&
      el('installed-total').innerText==='설치된 모델 3개 · 4.27 GB' && speakerHidden() && previewsOnly()
      """)
    check(
      """
      // A quick pick uses the same recognizer but has different fallback consequences.
      const translatorImpact = (key, removed) => {
        const other=key==='hy18q4'?'hy18q8':'hy18q4';
        scanFiles({qwen06:protection,[other]:protection});
        cueReceive({phase:'idle',models:model,translations:quickSelection});
        storageButton.click();
        const saved=fileCheck('hy18q8').labels[0].innerText.includes('기본 구성');
        chooseFile(key,key);
        replyPreview([key],{current:'balanced'},quickSelection);
        const wrongCurrent=review.disabled;
        replyPreview([key],{},quickSelection);
        review.click();
        const impact=el('remove-impact').innerText;
        const name=model.profiles.find(p=>p.id===removed).translation;
        const accurate=saved && wrongCurrent && removal.open && removalNames().join()===name &&
          el('remove-title').innerText==='번역 모델을 삭제할까요?' &&
          el('confirm-remove').innerText==='모델 삭제' && el('remove-impact').classList.contains('warning');
        finishReview();cancelCleanup.click();
        return accurate ? impact : '';
      };
      const removingQuick=translatorImpact('hy18q4','light'), removingDefault=translatorImpact('hy18q8','balanced');
      fullCatalog();
      let initial=sent.length;
      removingQuick.includes('‘균형 있게’ 구성으로 돌아갑니다.') &&
      removingDefault.includes('기본 구성이 삭제됩니다.') && removingDefault.includes('다시 선택') &&
      !removingDefault.includes('사용 중인 구성도 삭제') && initial===cleanupStart+7 && previewsOnly()
      """)
    check(
      """
      refresh();
      primaryPair('balanced') && extraTranslator('hy18q4') &&
      !manage('balanced').innerText.includes('기본 구성') && sent.length===initial
      """)
    check(
      """
      el('model-custom').click();
      change('model-asr','turbo');
      const paired = () => el('model-mt').value;
      const turbo = 'turbo_hy18q8';
      Number(el('model-asr').querySelector('small').innerText)===speechOrder.length && Number(el('model-mt').querySelector('small').innerText)===5 &&
      paired()===turbo && el('install-models').dataset.id===turbo &&
      el('model-pair').innerText.includes('사용 중') &&
      menuItems('model-mt').find(o=>o.selected).text.includes('사용 중') &&
      menuItems('model-mt').some(o=>o.value==='turbo_hy18q4' && o.text.includes('설치됨')) &&
      menuItems('model-asr').filter(o=>o.text.includes('사용 중')).map(o=>o.value).join()==='qwen06' &&
      el('setup-models').innerText.includes('874.19 MB') && sent.length===initial
      """)
    check(
      """
      el('model-mt').click();
      const scoreLegend=el('model-catalog').querySelector('.catalog-metric').innerText;
      const scoreLabel=id=>el('model-catalog').querySelector('button[value='+id+']').getAttribute('aria-label');
      const scoresExplained=scoreLegend.includes('핵심 표현 검사') && scoreLegend.includes('통과 / 전체') &&
        scoreLabel('turbo_hy18q4').includes('한국어 출력 검사 74개 중 72개 통과') &&
        scoreLabel('turbo_hy18q4').includes('영어 출력 검사 56개 중 56개 통과') && scoreLabel('turbo_hy7q8').includes('비교 자료 없음');
      el('model-mt').click();el('model-asr').click();
      const errorsOnly=el('model-catalog').querySelector('.catalog-metric').innerText.includes('오류율');
      el('model-asr').click();
      scoresExplained && errorsOnly && sent.length===initial
      """)
    check(
      """
      change('model-mt','turbo_hy7iq2');
      change('model-asr','wsmall');
      const keptExplicit=paired()==='wsmall_hy7iq2';
      el('model-presets').click();el('model-custom').click();
      model.active=''; model.hy=model.qwen=false; model.recommended='balanced'; model.previous='';
      fullCatalog(['hy18q4']); change('model-asr','turbo');
      const keptInstalled=paired()==='turbo_hy18q4';
      fullCatalog([]); change('model-asr','wsmall');
      const pickedRecommended=paired()==='wsmall_hy18q8';
      const speechMenu=menuItems('model-asr');
      const allPairs = speechMenu.map(o=>o.value).join()===speechOrder.join() && speechMenu.every(o=>{
        change('model-asr',o.value);
        const pairs=menuItems('model-mt'), expected=expectedPairs(o.value);
        return Number(el('model-mt').querySelector('small').innerText)===expected.length &&
          pairs.map(t=>t.value).join()===expected.join() && pairs.every(t=>{
            change('model-mt',t.value);
            return el('install-models').dataset.id===t.value && picker('.download-only').dataset.id===t.value &&
              (!experimentalSpeech[o.value] || (el('install-models').dataset.command==='trial_models' &&
               el('custom-access').innerText==='시험용' && el('custom-fit').innerText==='검사 후 선택'));
          });
      });
      keptExplicit && keptInstalled && pickedRecommended && allPairs && sent.length===initial
      """)
    check(
      """
      el('model-installed').click();
      !el('browse-models').hidden && installedRows().length===0 && !el('installed-heading')?.offsetHeight &&
      components().length===0 && el('installed-total').innerText==='설치된 모델 0개' &&
      speakerHidden() && storageButton.hidden && storageButton.disabled && el('model-details').hidden
      """)
    check(
      """
      fullCatalog(['hy18q4']);
      const orphanListed=components().length===1 && el('installed-components').contains(component('mt','hy18q4')) &&
        showsPart(component('mt','hy18q4'),'한국어 번역','Hy-MT3 1.8B Q4_K_M','1.35 GB') &&
        !el('installed-models').querySelector('[aria-current=true]') && installedRows().length===0 &&
        el('installed-total').innerText==='설치된 모델 1개 · 1.35 GB' && speakerHidden() && sent.length===initial;
      storageButton.click();
      chooseFile('hy18q4','hy18q4');replyPreview(['hy18q4']);
      review.click();
      const detached=removal.open && el('remove-affected').hidden && !el('remove-impact').innerText &&
        removalNames().join()==='Hy-MT3 1.8B Q4_K_M' && el('remove-space').innerText.includes('1.35 GB');
      finishReview();cancelCleanup.click();
      initial++;
      orphanListed && detached && sent.length===initial && previewsOnly()
      """)
    check(
      """
      fullCatalog(['qwen06','hy18q4']);
      const onlyPair=primaryPair('light',false) && !el('installed-heading')?.offsetHeight;
      fullCatalog();
      const unselected=installedRows().length===2 && components().length===3 &&
        !el('installed-models').querySelector('[aria-current=true]');
      model.active='light'; refresh();
      const savedPair=primaryPair('light',false) && extraTranslator('hy18q8') &&
        manage('light').innerText.includes('실행 확인 필요');
      model.active=''; fullCatalog(['hy18q4']);
      onlyPair && unselected && savedPair && sent.length===initial
      """)
    check(
      """
      el('model-presets').click(); compare('light');
      presetMatches('light') && el('install-models').dataset.id==='light' && !el('model-details').open &&
      el('preset-models').querySelector('[data-role=asr] .component-size').innerText==='1.01 GB' &&
      el('preset-models').querySelector('[data-role=mt] .component-state').innerText==='설치됨' &&
      sent.length===initial
      """)
    check(
      """
      threeInstalled();
      if (!el('models-dialog').open) el('models-button').click();
      el('model-installed').click();
      checkThreeInstalled()==='ok' && sent.length===initial
      """)
    check(
      """
      const pinnedPair=checkThreeInstalled()==='ok' && storageButton.innerText==='모델 삭제…';
      command('verify_models').focus();
      const oldMemory=model.available_memory;
      model.available_memory=24*2**30;refresh();
      const retainedFocus=document.activeElement===command('verify_models');
      model.available_memory=oldMemory;
      refresh('live');
      const commands=['benchmark_models','verify_models'].map(type=>command(type));
      commands.forEach(button=>button.click());
      storageButton.click();
      const lockedPair=commands.every(button=>button.disabled) && storageButton.disabled && el('model-cleanup').hidden;
      refresh();
      const unlockedPair=!storageButton.disabled && commands.every(button=>!command(button.dataset.command).disabled);
      pinnedPair && retainedFocus && lockedPair && unlockedPair && checkThreeInstalled()==='ok' && sent.length===initial
      """)
    check(
      """
      model.active='balanced'; fullCatalog(['qwen06','hy18q4','hy18q8','turbo']);
      const p = id => model.profiles.find(p=>p.id===id);
      setSpeaker(false);
      Object.assign(p(turbo), {final_ms:310, asr_ratio:0.5, first_ms:1823});
      p('turbo_hy18q4').final_ms=490;
      refresh();
      expandProfile(turbo);
      const rows=installedRows(), turboRow=manage(turbo).parentElement;
      rows.map(row=>row.querySelector('.installed-grid').dataset.id).join()==='balanced,turbo_hy18q8,turbo_hy18q4,light' &&
      primaryPair('balanced') && manage('light').parentElement.innerText.includes('미측정') &&
      ['2.00배','310 ms','1823 ms'].every(value=>turboRow.innerText.includes(value)) &&
      el('installed-total').innerText==='설치된 모델 4개 · 5.14 GB' && components().length===4 &&
      el('installed-profiles').querySelectorAll('.profile-option').length===1 && el('primary-profile').querySelectorAll('.profile-option').length===1 && sent.length===initial
      """)
    check(
      """
      refresh('live');
      command('activate_profile').click();
      const blockedSwitch=command('activate_profile').disabled &&
        [...el('installed-models').querySelectorAll('.installed-row [data-command]')].every(button=>button.disabled);
      refresh();
      blockedSwitch && !command('activate_profile').disabled && sent.length===initial && !el('remove-dialog').open
      """)
    check(
      """
      command('benchmark_models').click();
      last('benchmark_models',turbo) && model.active==='balanced'
      """)
    check(
      """
      refresh(); command('verify_models').click(); last('verify_models',turbo)
      """)
    check(
      """
      refresh(); el('reveal-models').click(); last('reveal_models')
      """)
    check(
      """
      const installedMessage=el('installed-message');
      const showReview=(...keys)=>{
        storageButton.click();
        for (let i=0;i<keys.length;i++) chooseFile(keys[i],...keys.slice(0,i+1).sort());
        replyPreview([...keys].sort());
        review.click();
        if (!removal.open) throw Error('No confirmation for '+keys);
      };
      const stalePreview=[
        {bytes:componentBytes('turbo')+1}, {token:'d'.repeat(64)}, {affected:['light']}, {keys:['hy18q8']}
      ].every(change=>{
        const before=sent.length;
        showReview('turbo');
        replyPreview(['turbo'],change);
        finishReview('remove');
        return sent.length===before+1 && last('preview_model_removal') &&
          cleanup.hidden && installedMessage.innerText.includes('다시 확인');
      });
      stalePreview && !removal.open
      """)
    check(
      """
      const invalidated= ['revision','quick-pick','live','scan'].every(change=>{
        const before=sent.length;
        showReview('turbo');
        if (change==='revision') scanFiles();
        if (change==='scan') model.scanning=true;
        if (change==='quick-pick') cueReceive({phase:'idle',models:model,translations:quickSelection});
        else refresh(change==='live'?'live':'idle');
        const closed=!removal.open && cleanup.hidden && sent.length===before+1 &&
          last('preview_model_removal') && !installedMessage.classList.contains('success');
        // Flush the cancellation queued when the host invalidated this selection.
        removal.dispatchEvent(new Event('close'));
        model.scanning=false;refresh();
        return closed && sent.length===before+1;
      });
      invalidated
      """)
    check(
      """
      const submitRemoval=(keys, token=removalToken)=>{
        const before=sent.length;
        finishReview('remove');
        // Even a repeated close notification or a second click cannot submit twice.
        removal.dispatchEvent(new Event('close'));
        review.click();storageButton.click();
        const msg=sent.at(-1);
        return sent.length===before+1 && msg.type==='remove_model_components' &&
          Object.keys(msg).sort().join()==='keys,token,type' && msg.token===token &&
          JSON.stringify(msg.keys)===JSON.stringify(keys) && !removal.open && cleanup.hidden;
      };
      showReview('turbo');
      const sentFailedRemoval=submitRemoval(['turbo']);
      model.job={action:'remove_components',stage:'error',message:'다른 앱에서 사용하는 파일입니다.'};
      delete model.removal_preview;refresh();
      const failureShown=installedMessage.classList.contains('error') && installedMessage.innerText===model.job.message &&
        !installedMessage.classList.contains('success') && !storageButton.disabled && storageButton.offsetHeight;
      model.job={};refresh();
      showReview('turbo');
      const sentUnchanged=submitRemoval(['turbo']);
      model.job={action:'remove_components',stage:'done',removed:['turbo']};
      delete model.removal_preview;refresh();
      sentFailedRemoval && failureShown && sentUnchanged && installedMessage.innerText.includes('다시 확인') &&
        !installedMessage.classList.contains('success') && !!component('asr','turbo')
      """)
    check(
      """
      model.job={};refresh();
      p(turbo).test_deferred=true;
      showReview('qwen06','hy18q4');
      const mustWait=el('remove-impact').innerText.includes('남은 구성은 바로 사용할 수 없습니다.');
      finishReview();cancelCleanup.click();
      p(turbo).slow=false;refresh();
      showReview('qwen06','hy18q4');
      const affectsCurrent=el('remove-impact').classList.contains('warning') &&
        el('remove-impact').innerText.includes('다른 구성을 선택') &&
        el('remove-affected').querySelectorAll('li').length===3 && el('remove-affected').open;
      const exactMulti=submitRemoval(['hy18q4','qwen06']);
      model.job={action:'remove_components',stage:'done',removed:['hy18q4','qwen06']};
      model.active='';model.hy=model.qwen=false;
      fullCatalog(['turbo','hy18q8']);
      const chooseNext=el('choose-installed');
      const recovered=installedMessage.classList.contains('success') &&
        installedMessage.innerText==='모델 2개 삭제 · 2.36 GB 확보' &&
        !component('asr','qwen06') && !component('mt','hy18q4') && primaryPair(turbo,false) &&
        el('browse-models').hidden && chooseNext.offsetHeight && document.activeElement===chooseNext;
      const afterMulti=sent.length;
      chooseNext.click();
      mustWait && affectsCurrent && exactMulti && recovered && document.activeElement===command('activate_profile') &&
        manage(turbo).matches('h4') && !manage(turbo).hasAttribute('aria-expanded') && sent.length===afterMulti
      """)
    check(
      """
      command('benchmark_models').click();
      const clearedRemoval=last('benchmark_models',turbo) && !installedMessage.classList.contains('success') &&
        !installedMessage.innerText;
      model.job={action:'benchmark',stage:'ready',id:turbo,message:'자막이 밀릴 수 있습니다.',measurement:{limited:true}};
      refresh();
      clearedRemoval && installedMessage.innerText===model.job.message && !installedMessage.classList.contains('success')
      """)
    check(
      """
      model.job={};refresh();
      const nextProfile=model.profiles.find(p=>p.id===turbo);
      const checkUnavailable = state => {
        const previous={...nextProfile};
        Object.assign(nextProfile,state);
        refresh();
        const unavailable=chooseNext.hidden && !el('browse-models').hidden && !command('activate_profile');
        for(const key of Object.keys(state))nextProfile[key]=previous[key];
        return unavailable;
      };
      const skippedBlocked=[{test_first:true,test_blocked:true},{failed:true},{needs_review:true},
        {suitability:'unsupported'},{test_deferred:true}].every(checkUnavailable);
      Object.assign(nextProfile,{test_deferred:true,slow:false});refresh();
      const cachedAvailable=!chooseNext.hidden && !command('activate_profile').disabled && command('benchmark_models').disabled;
      delete nextProfile.test_deferred;delete nextProfile.slow;
      refresh();
      skippedBlocked && cachedAvailable && !chooseNext.hidden && !command('benchmark_models').disabled
      """)
    check(
      """
      const unfinished=el('clear-partials'), beforeCleanup=sent.length;
      const totalBefore=el('installed-total').innerText;
      const absent=unfinished.hidden;
      const invalidPartial=[
        {keys:['wsmall'],token:'bad'}, {keys:['missing'],token:removalToken},
        {keys:['wsmall','wsmall'],token:removalToken},
        {keys:'wsmall',token:removalToken}, {keys:['wsmall'],token:removalToken,bytes:-5}
      ].every(data=>{
        model.partials={bytes:1000,...data};refresh();unfinished.click();
        return unfinished.hidden && unfinished.disabled && !removal.open && sent.length===beforeCleanup;
      });
      model.partials={keys:['wsmall','hy7iq2'],bytes:320000000,token:removalToken};
      refresh('live');el('storage-management').querySelector('summary').click();
      unfinished.click();
      const cannotClearLive=unfinished.offsetHeight && unfinished.disabled && !removal.open;
      refresh(); unfinished.click();
      const previewOk=removal.open && el('remove-title').innerText.includes('미완료') &&
        removalNames().length===2 && el('remove-affected').hidden && el('remove-impact').innerText.includes('설치한 모델은 유지') &&
        el('remove-space').innerText.includes('320 MB') && el('installed-total').innerText===totalBefore;
      finishReview();
      const restoredPartial=document.activeElement===unfinished;
      unfinished.click();model.partials.token='d'.repeat(64);refresh();finishReview('remove');
      const staleCleanupRejected=sent.length===beforeCleanup;
      unfinished.click();finishReview('remove');
      const sentCleanup=sent.length===beforeCleanup+1 && last('clear_partials') &&
        sent.at(-1).token===model.partials.token && Object.keys(sent.at(-1)).sort().join()==='token,type';
      delete model.partials; refresh();
      absent && invalidPartial && cannotClearLive && previewOk && restoredPartial && staleCleanupRejected &&
        sentCleanup && unfinished.hidden && el('storage-management').hidden
      """)
    check(
      """
      model.active='';model.hy=model.qwen=false;setSpeaker(true);fullCatalog([]);
      const onlySpeaker=el('installed-total').innerText==='설치된 모델 1개 · 26.53 MB' &&
        !speakerStatus.hidden && speakerIdentity() && components().length===0 && installedRows().length===0;
      storageButton.click();
      chooseFile('speaker','speaker');
      replyPreview(['speaker'],{token:'a'.repeat(64)});review.click();
      const soloSpeaker=removalNames().join()==='WeSpeaker ResNet34 (VoxCeleb)' &&
        el('remove-affected').hidden && !el('remove-impact').innerText.includes('다시 번역');
      onlySpeaker && soloSpeaker && submitRemoval(['speaker'],'a'.repeat(64))
      """)
    check(
      """
      model.job={action:'remove_components',stage:'done',removed:['speaker']};
      setSpeaker(false); refresh();
      const afterSpeakerRemoval=sent.length;
      speakerAction.click();storageButton.click();
      const emptyLibrary=speakerHidden() && el('installed-total').innerText==='설치된 모델 0개' &&
        installedMessage.innerText==='모델 1개 삭제 · 26.53 MB 확보' && installedMessage.classList.contains('success') &&
        document.activeElement===el('browse-models') && storageButton.hidden && storageButton.disabled;
      el('browse-models').click();
      model.job={};
      emptyLibrary && !removal.open && cleanup.hidden && sent.length===afterSpeakerRemoval &&
        speakerSetup(false) && !speakerAction.disabled
      """)
    check(
      """
      model.active=turbo;model.hy=model.qwen=true; el('models-dialog').close();
      fullCatalog(['qwen06','hy18q4','hy18q8','turbo']); el('models-button').click();
      selected('balanced') && picker('.model-option[aria-current=true]').dataset.id===turbo &&
      picker('.model-option[aria-current=true]').getAttribute('aria-label').includes(p(turbo).name) && !el('install-models').hidden &&
      el('use-asr-terms').disabled && !el('term-fields').disabled && !el('add-term').disabled
      """)
    check(
      """
      el('model-presets').click();
      optionIds().join()==='light,balanced,efficient,'+turbo && picker('.model-option[aria-current=true]').dataset.id===turbo &&
      el('profile-list').querySelectorAll('section').length===1
      """)
    check(
      """
      el('models-dialog').close(); model.active='balanced'; fullCatalog();
      el('settings-button').click(); model.custom_folder=true; model.model_folder='New SSD'; refresh();
      el('choose-model-folder').click();
      last('choose_model_folder') && el('model-folder').innerText.includes('New SSD') &&
      !el('restore-model-folder').hidden && !el('use-asr-terms').disabled
      """)
    check(
      """
      el('restore-model-folder').click(); model.job={action:'move',stage:'moving',message:'복사 중'}; refresh();
      last('restore_model_folder') && el('restore-model-folder').disabled &&
      el('choose-model-folder').disabled && el('folder-status').innerText.includes('복사 중')
      """)
    check(
      """
      model.job={action:'move',stage:'error',message:'폴더 오류'}; refresh();
      el('folder-status').innerText.includes('폴더 오류') && el('model-folder').innerText.includes('저장 위치는 그대로') &&
      !el('choose-model-folder').disabled
      """)
    check(
      """
      el('settings-dialog').close(); model.job={}; refresh('live'); el('models-button').click();
      el('model-custom').click(); change('model-asr','turbo');
      const beforeDownload=sent.length;
      model.free_bytes=p(turbo).stage_required_bytes-1; refresh('live');
      const liveBlocked=picker('.download-only').disabled && picker('.setup-space').innerText.includes('다운로드만') &&
        !picker('.setup-space').innerText.includes('설치에 필요한');
      model.free_bytes=48300000000; refresh('live');
      el('install-models').click(); el('install-speaker').click(); el('analyze-device').click();
      picker('.download-only').click();
      liveBlocked && el('models-dialog').open && el('choose-model-folder').disabled && el('restore-model-folder').disabled &&
      sent.length===beforeDownload+1 && last('download_models',turbo)
      """)
    check(
      """
      model.job={id:turbo, action:'download',stage:'downloading',total:1024,received:512,message:'번역 중 다운로드'};
      refresh('live');el('install-models').click();
      last('pause_install',turbo) && picker('.setup-message').innerText.includes('번역 중 다운로드')
      """)
    check(
      """
      model.job.stage='paused'; model.job.auto_pause=true; model.job.message='자동 정지';
      refresh('live'); el('install-models').click(); delete model.job.auto_pause;
      last('resume_install',turbo) && picker('.setup-message').innerText.includes('자동 정지') &&
        !picker('.setup-space').innerText && !el('setup-device').innerText.includes('디스크 여유')
      """)
    check(
      """
      model.job.staged=true; model.job.received=model.job.total;
      model.job.message='번역을 마치면 파일을 확인합니다.'; refresh('live');
      const awaitingVerification=captionInstall.hidden && !captionInstall.dataset.command &&
        !picker('.setup-space').innerText && scanTrial.disabled &&
        picker('.setup-title').innerText.includes('파일 확인 대기') &&
        el('model-transfer').innerText==='파일 확인 대기' &&
        !el('models-button').title.includes('일시 정지');
      const liveLocale=locale=>cueReceive({phase:'live',models:model,language:{locale,target:'ko',recognition:'auto'}});
      liveLocale('en');
      const stagedEnglish=captionInstall.hidden && el('model-transfer').innerText==='Verification pending' &&
        picker('.setup-title').innerText.includes('Verification pending') &&
        picker('.setup-message').innerText.includes('Files will be verified when translation stops.');
      liveLocale('ko');
      picker('.setup-cancel').click(); delete model.job.staged;
      awaitingVerification && stagedEnglish && last('cancel_install',turbo)
      """)
    check(
      """
      model.job.action='install'; refresh('live');
      el('install-models').disabled && picker('.setup-cancel').disabled
      """)
    check(
      """
      model.installing=false;model.job={};model.hy=model.qwen=true;model.active='balanced';
      fullCatalog(['qwen06','turbo','hy18q8']);
      if (!el('models-dialog').open) el('models-button').click();
      el('model-custom').click();change('model-asr','turbo');
      const panelHeight=el('models-dialog').offsetHeight;
      el('install-models').click();
      model.installing=true;model.job={id:turbo,stage:'verifying',action:'verify'};refresh();
      const steady=label=>el('models-dialog').open && el('models-dialog').offsetHeight===panelHeight &&
        el('model-asr').value==='turbo' && el('model-asr').disabled && el('install-models').disabled &&
        el('install-models').innerText===label && !el('model-customize').hidden;
      last('activate_profile',turbo) && steady('모델 변경 중')
      """)
    check(
      """
      model.job={id:turbo,stage:'testing',action:'activate'};refresh();
      steady('성능 확인 중')
      """)
    check(
      """
      model.installing=false;
      const slowPair=model.profiles.find(p=>p.id===turbo);
      slowPair.suitability='possible_lag';slowPair.warning_token='1'.repeat(64);
      model.job={id:turbo,stage:'ready',action:'activate',measurement:{limited:true,slow:false},
        message:'자막이 밀릴 수 있어 기존 구성을 유지했습니다.'};refresh();
      const countBeforeWarning=sent.length;
      el('install-models').click();
      const retained=model.active==='balanced' && sent.length===countBeforeWarning &&
        el('models-dialog').open && picker('.setup-message').classList.contains('warning');
      slowPair.warning_token='2'.repeat(64); refresh();
      el('install-models').click();
      const changedWarning=sent.length===countBeforeWarning && picker('.setup-message').classList.contains('warning');
      el('install-models').click();
      const bound=sent.at(-1).warning_token===slowPair.warning_token;
      delete slowPair.suitability;delete slowPair.warning_token;
      retained && changedWarning && bound && sent.length===countBeforeWarning+1 && last('activate_profile',turbo)
      """)
    check(
      """
      model.installing=false;model.active=turbo;
      model.job={id:turbo,stage:'ready',action:'activate',reused_measurement:true,measurement:{limited:true}};refresh();
      !el('models-dialog').open && !el('models-button').disabled && !el('model-asr').disabled
      """)
    check(
      """
      el('models-button').click();el('model-custom').click();change('model-asr','qwen06');
      el('install-models').click();
      model.job={id:'balanced',stage:'error',action:'activate',message:'모델 파일 오류'};refresh();
      el('models-dialog').open && el('setup-models').innerText.includes('모델 파일 오류') &&
        !el('install-models').disabled && model.active===turbo
      """)
    check(
      """
      const retryPair = model.profiles.find(p=>p.id==='balanced');
      Object.assign(retryPair,{suitability:'possible_lag',warning_token:'3'.repeat(64)});
      model.job={id:'balanced',stage:'error',action:'activate',message:'모델 파일 오류'};refresh();
      const retryCount=sent.length;captionInstall.click();
      const retryWarning=sent.length===retryCount && picker('.setup-message').classList.contains('warning') &&
        picker('.setup-message').innerText.includes('계속할까요') && captionInstall.innerText==='계속 사용하기';
      captionInstall.click();
      retryWarning && sent.length===retryCount+1 && last('activate_profile','balanced') &&
        sent.at(-1).warning_token===retryPair.warning_token
      """)
    check(
      """
      const reviewResult='샘플 번역을 확인하지 못했습니다. 다시 검사해 주세요.';
      el('close-models').click();
      Object.assign(model,{active:'',hy:false,qwen:false,recommended:'light',trial:'',tiers:['light','balanced'],job:{}});
      fullCatalog([]); refresh(); if(!el('models-dialog').open)el('models-button').click();
      el('model-presets').click();compare('light');captionInstall.click();
      const postedLight=last('install_models','light');
      model.job={id:'light',stage:'paused',action:'install'};refresh();
      captionInstall.click();const resumedLight=last('resume_install','light');
      model.tiers=['balanced','accurate'];model.recommended='balanced';fullCatalog(['qwen06','hy18q4']);
      Object.assign(model.profiles.find(p=>p.id==='light'),{needs_review:true,suitability:'unknown'});
      model.job={id:'light',stage:'ready',action:'install',message:reviewResult,measurement:{needs_review:true}};refresh();
      postedLight && resumedLight && el('models-dialog').open && !el('model-customize').hidden &&
        captionInstall.dataset.id==='light' && captionInstall.dataset.command==='benchmark_models' &&
        !captionInstall.hidden && picker('.setup-message').innerText.includes('다시 검사')
      """)
    check(
      """
      el('close-models').click();
      const compactId='wsmall_hy18q4', compactStart=sent.length;
      Object.assign(model,{active:'',previous:'',recommended:'',trial:'',memory_saver:compactId,
        tiers:[compactId,'light','balanced'],hy:false,qwen:false,job:{},free_bytes:64e9});
      fullCatalog([]);
      const compactProfile=model.profiles.find(p=>p.id===compactId);
      Object.assign(compactProfile,{suitability:'possible_lag',test_first:true,memory_bytes:3.5*2**30});
      model.available_memory=2**30;
      refresh(); el('models-button').click();
      const firstOption=()=>picker('.model-option[data-id='+compactId+']');
      selected(compactId) && !el('model-options').hidden &&
        firstOption().querySelector('strong').textContent.includes('Whisper Small') &&
        firstOption().getAttribute('aria-label').includes(compactProfile.name) &&
        picker('.model-picker .model-reason').innerText.includes('3.5 GiB') &&
        picker('.model-picker .model-tag').innerText==='검사 후 선택' && el('preset-models').offsetHeight &&
        firstOption().innerText.includes('검사 후보') && !picker('.model-option.recommended') &&
        captionInstall.dataset.command==='trial_models' && captionInstall.disabled && sent.length===compactStart
      """)
    check(
      """
      compare(compactId); captionInstall.click();
      const cautioned=sent.length===compactStart && picker('.model-load-warning').innerText.includes('메모리 여유');
      model.free_bytes=1; delete model.available_memory; refresh();
      const blocked=captionInstall.disabled;
      el('close-models').click(); model.free_bytes=64e9;
      model.trial=compactId; model.trial_reason='memory'; compactProfile.suitability='unknown';
      refresh(); el('models-button').click();
      const trialLabel=picker('.model-picker .model-tag').innerText;
      captionInstall.click();
      cautioned && blocked && trialLabel==='검사 후 선택' && sent.length===compactStart+1 &&
        last('trial_models',compactId)
      """)
    check(
      """
      model.trial='';model.tiers=[compactId,'light','wsmall_hy18q8'];
      model.profiles.find(p=>p.id==='wsmall_hy18q8').suitability='estimated_good';refresh();
      firstOption().querySelector('strong').textContent.includes('Q4') &&
        picker('.model-option[data-id=wsmall_hy18q8] strong').textContent.includes('Q8')
      """)
    check(
      """
      const qSearch=el('model-search'), qInstalled=el('model-installed-filter'), qStart=sent.length;
      const searchModels=term=>{qSearch.value=term;qSearch.dispatchEvent(new Event('input'))};
      Object.assign(model,{active:'balanced',hy:true,qwen:true,job:{},recommended:'balanced',
        memory_saver:'',tiers:['light','balanced','accurate','efficient','maximum'],reason:''});
      fullCatalog(['qwen06','hy18q4','hy18q8','turbo']);
      if (!el('models-dialog').open) el('models-button').click();
      el('model-custom').click();
      const beforeSearch=captionInstall.dataset.id;
      searchModels('Whisper');
      const allWhisper=menuItems('model-asr').map(o=>o.value).join()===whisperOrder.join() &&
        captionInstall.dataset.id==='turbo_hy18q8';
      change('model-asr','wmediumq5');
      const keptCurrent=captionInstall.dataset.id==='wmediumq5_hy18q8';
      el('model-presets').click();el('model-custom').click();
      searchModels('wHisper Q8_0');
      const onlyWhisper=allWhisper && keptCurrent &&
        menuItems('model-asr').map(o=>o.value).join()==='wsmallq8,turbo';
      searchModels('Whisper Small Q8');
      const exactSpeech=captionInstall.dataset.id==='wsmallq8_hy18q8' &&
        menuItems('model-asr').map(o=>o.value).join()==='wsmallq8' &&
        menuItems('model-mt').map(o=>o.value).join()===expectedPairs('wsmallq8').join();
      const originalTiers=model.tiers;
      model.tiers=['wsmall_hy18q4','light','balanced'];
      model.memory_saver='wsmall_hy18q4';refresh();
      searchModels('Whisper Small Q5');
      const keptTranslator=captionInstall.dataset.id==='wsmall_hy18q8';
      model.tiers=originalTiers;model.memory_saver='';refresh();
      searchModels('small 7B q8_0');el('model-mt').click();
      const filteredCatalog=el('model-catalog');
      const noScores=filteredCatalog.querySelector('.catalog-metric')?.innerText==='비교 자료 없음' &&
        !filteredCatalog.querySelector('p') && document.activeElement.value==='wsmall_hy7q8' &&
        scoreLabel('wsmall_hy7q8').includes('비교 자료 없음');
      el('model-mt').click();
      searchModels('small 1.8B q8_0');
      onlyWhisper && exactSpeech && keptTranslator && noScores && menuItems('model-asr').map(o=>o.value).join()==='wsmall,wsmallq8' && el('model-asr').value==='wsmall' &&
      Number(el('model-mt').querySelector('small').innerText)===1 && captionInstall.dataset.id==='wsmall_hy18q8' && sent.length===qStart
      """)
    check(
      """
      el('model-mt').click();
      const dismissSearch=new Event('cancel',{cancelable:true});
      el('models-dialog').dispatchEvent(dismissSearch);
      searchModels('');
      const keptPreview=dismissSearch.defaultPrevented && filteredCatalog.hidden && document.activeElement===el('model-mt') &&
        captionInstall.dataset.id===beforeSearch;
      searchModels('small 1.8B q8_0');change('model-mt','wsmall_hy18q8');searchModels('');
      const pickedTranslation=paired()==='wsmall_hy18q8' && captionInstall.dataset.id===paired();
      searchModels('small 7B q8_0');el('model-asr').click();
      const highlighted=document.activeElement;
      highlighted.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',ctrlKey:true,bubbles:true}));
      // Synthetic keys don't trigger a button's native keyboard click in the in-process driver.
      highlighted.click();searchModels('');
      const pickedSpeech=highlighted.value==='wsmall' && document.activeElement===el('model-asr') &&
        paired()==='wsmall_hy7q8' && captionInstall.dataset.id===paired() && picker('.download-only').dataset.id===paired();
      searchModels('small 1.8B q8_0');
      keptPreview && pickedTranslation && pickedSpeech && sent.length===qStart
      """)
    check(
      """
      qInstalled.click(); captionInstall.click(); picker('.download-only').click();
      const noMatch=el('model-asr').disabled && el('model-mt').disabled && el('model-details').hidden &&
        el('model-pair').innerText.includes('일치하는 구성이 없습니다') && !el('setup-space').innerText &&
        captionInstall.hidden && captionInstall.disabled && qInstalled.getAttribute('aria-pressed')==='true';
      searchModels('');change('model-asr','turbo');
      const savedPairs=menuItems('model-mt').map(o=>o.value).sort().join();
      noMatch && savedPairs==='turbo_hy18q4,turbo_hy18q8' &&
      el('model-mt').value==='turbo_hy18q8' && sent.length===qStart
      """)
    check(
      """
      qInstalled.click();searchModels('');
      const compact=p('wsmall_hy18q4');
      p('wsmall_hy18q8').suitability='unsupported';refresh();
      change('model-asr','wsmall');
      const validAlternative=el('model-mt').value===compact.id && !captionInstall.disabled;
      change('model-mt','wsmall_hy18q8');captionInstall.click();picker('.download-only').click();
      validAlternative && captionInstall.disabled && picker('.download-only').disabled && sent.length===qStart
      """)
    check(
      """
      const storedCompact = {...compact};
      Object.assign(compact,{offline_only:true,available:false,installed:false,test_first:true,
        manual_test:true,suitability_reason:'설치 후 검사',memory_bytes:4*2**30});
      refresh();change('model-mt',compact.id);
      const closedDownload=el('custom-fit').innerText==='다운로드 불가' &&
        el('custom-reason').innerText.includes('승인 기간') && !el('custom-stats').innerText &&
        !el('profile-list').textContent.includes('설치 후 검사') && captionInstall.hidden &&
        captionInstall.disabled && picker('.download-only').hidden;
      Object.assign(compact,{installed:true,asr_installed:true,mt_installed:true,available:true,
        required_bytes:0,download_bytes:0});refresh();
      const localTest=!captionInstall.hidden && !captionInstall.disabled &&
        captionInstall.dataset.command==='benchmark_models' && !el('custom-reason').innerText.includes('승인 기간');
      model.profiles[model.profiles.indexOf(compact)]=storedCompact;refresh();
      closedDownload && localTest && sent.length===qStart
      """)
    check(
      """
      el('model-presets').click();
      const choiceModel=p('balanced');
      Object.assign(choiceModel, {evidence:'usage', recognizer_kind:'qwen'});
      for(const id of ['accurate','efficient','maximum']) p(id).suitability='estimated_good';
      model.usage_history=true; refresh();
      const recommended=selected('balanced') && picker('.model-tag').innerText.includes('실제 사용') &&
        optionIds().join()==='light,balanced,accurate,efficient' && picker('.model-option[aria-current=true]').dataset.id==='balanced';
      choiceModel.usage_warning='recognition';model.recommended='light'; refresh();
      const current=picker('.model-option[aria-current=true]').innerText.includes('균형 있게');
      compare('balanced');
      const recognition=picker('.model-load-warning').innerText.includes('음성 인식');
      choiceModel.usage_warning='translation';refresh();
      recommended && current && recognition && picker('.model-load-warning').innerText.includes('번역') &&
      !picker('.model-load-warning').innerText.includes('음성 인식') && sent.length===qStart
      """)
    check(
      """
      const savedFree=model.available_memory, savedNeed=choiceModel.memory_bytes;
      model.available_memory=3*2**30;choiceModel.memory_bytes=3.5*2**30;refresh();
      const pressure=picker('.model-load-warning').innerText.includes('0.5 GiB') &&
        picker('.model-reason').innerText.includes('최근 사용 시 번역이 늦었습니다.');
      model.available_memory=savedFree;choiceModel.memory_bytes=savedNeed;refresh();
      pressure && !picker('.model-load-warning').innerText.includes('0.5 GiB') &&
        picker('.model-load-warning').innerText.includes('최근 사용 시 번역이 늦었습니다.')
      """)
    check(
      """
      el('model-installed').click();
      const clearHistory=el('clear-performance');
      const historyCollapsed=!clearHistory.offsetHeight && !el('storage-management').open;
      el('storage-management').open=true;
      const hasNote=historyCollapsed && clearHistory.offsetHeight && !clearHistory.disabled &&
        el(clearHistory.getAttribute('aria-describedby')).innerText.includes('설치한 모델과 현재 선택은 유지');
      refresh('live'); clearHistory.click();
      const safe=clearHistory.disabled && sent.length===qStart;
      model.scanning=true;refresh();clearHistory.click();
      const locked=clearHistory.disabled && sent.length===qStart;
      model.scanning=false;refresh();clearHistory.click();clearHistory.click();
      hasNote && safe && locked && sent.length===qStart+1 && JSON.stringify(sent.at(-1))==='{"type":"clear_performance"}'
      """)
    check(
      """
      model.usage_history=false;choiceModel.usage_warning=null;refresh();
      clearHistory.click();
      !clearHistory.offsetHeight && clearHistory.disabled && sent.length===qStart+1 &&
      primaryPair('balanced') && el('model-installed').getAttribute('aria-pressed')==='true'
      """)
    check(
      """
      // Restoring the default uses the same confirmation as a quick switch.
      fullCatalog();
      const restoreStart=sent.length;
      model.active='balanced'; model.recommended='light'; model.job={stage:'idle'};
      const restorePair=id=>model.profiles.find(p=>p.id===id);
      for(const id of ['light','balanced']) Object.assign(restorePair(id),{installed:true,available:true});
      Object.assign(restorePair('balanced'), {content_warning:true,suitability:'content_warning',warning_token:'4'.repeat(64),
        suitability_reason:'샘플의 숫자나 핵심 표현을 확인하지 못했습니다. 다른 구성과 비교해 보세요.'});
      cueReceive({phase:'idle',models:model,translations:{
        items:['hy18q4','hy18q8'].map(id=>({provider:'local',id:'local:'+id,name:id})),
        local_profile:'light',selected:'local:hy18q4',local:'local:hy18q4',default_local:'local:hy18q8'
      }});
      el('model-installed').click();
      const baseRow=()=>manage('balanced').closest('.installed-row');
      if(manage('balanced').getAttribute('aria-expanded')==='false') manage('balanced').click();
      const useDefault=()=>baseRow().querySelector('[data-command="activate_profile"]');
      useDefault().click();
      const confirmsContent=sent.length===restoreStart && baseRow().querySelector('.warning').innerText.includes('표현');
      useDefault().click();
      confirmsContent && sent.length===restoreStart+1 && last('select_translation','local:hy18q8') &&
        sent.at(-1).confirmed===true && sent.at(-1).warning_token==='4'.repeat(64) &&
        useDefault().getAttribute('aria-busy')==='true' &&
        !el('primary-profile').querySelector('[data-command=activate_profile]').hasAttribute('aria-busy')
      """)
    check(
      """
      el('models-dialog').close();
      window.model={active:'',recommended:'balanced',tiers:['light','balanced','efficient','accurate'],
        speaker_offer:true,speaker_default:true,free_bytes:32e9,available_memory:10*2**30,job:{},
        device:'Apple M2',reason:'작은 음성 인식 모델과 8비트 번역 모델을 사용합니다.'};
      setSpeaker(false);fullCatalog([]);
      const setupStart=sent.length, choice=p('balanced'), include=el('include-speaker');
      Object.assign(choice,{suitability:'estimated_good',memory_bytes:9*2**30});
      refresh();
      if (!el('models-dialog').open) el('models-button').click();
      const sameAdvice=()=>optionIds().join()===model.tiers.join() && selected('balanced') &&
        picker('.model-option.recommended').dataset.id==='balanced' &&
        picker('.model-reason').innerText===model.reason && captionInstall.dataset.command==='install_models';
      const warningText=()=>picker('.model-load-warning').textContent;
      const installCost=()=>el('setup-space').querySelector('strong').textContent;
      const withSpeaker=installCost();
      sameAdvice() && !warningText() && include.checked && !include.disabled && include.offsetHeight &&
        speakerSetup(false) && withSpeaker==='2.95 GB' &&
        picker('.model-option[aria-pressed=true] .model-cost').innerText==='총 '+withSpeaker && sent.length===setupStart
      """)
    check(
      """
      el('model-custom').click();
      const pairOnly=picker('.download-only').innerText.includes('화자 구분 제외 · 2.92 GB') && installCost()===withSpeaker;
      el('model-presets').click();
      const originalDownload=choice.download_bytes;
      choice.partial_bytes=1e9;choice.download_bytes-=choice.partial_bytes;
      setSpeaker(false,{partial_bytes:16534404,download_bytes:10000000});refresh();
      const card=picker('.model-option[aria-pressed=true]');
      const resumeSizes=speakerSetup(false) && el('speaker-notice').innerText==='남은 다운로드 10 MB' &&
        installCost()==='1.93 GB' && card.querySelector('.model-cost').innerText==='총 2.95 GB' &&
        !card.title.includes('1.93 GB') && card.title.includes('WeSpeaker');
      cueReceive({phase:'idle',models:model,language:{locale:'en',target:'ko'}});
      const partialSpeaker=el('speaker-size').innerText==='26.53 MB' && el('speaker-notice').innerText==='Remaining 10 MB' &&
        installCost()==='1.93 GB' && picker('.model-option[aria-pressed=true] .model-cost').innerText==='2.95 GB total';
      choice.download_bytes=originalDownload;choice.partial_bytes=0;setSpeaker(false);refresh();
      pairOnly && resumeSizes && partialSpeaker && installCost()===withSpeaker && sent.length===setupStart
      """)
    check(
      """
      include.click();
      const cheaper=installCost()==='2.92 GB' &&
        picker('.model-option[aria-pressed=true] .model-cost').innerText==='총 '+installCost();
      compare('light');compare('balanced');
      model.available_memory=2*2**30;choice.suitability='possible_lag';refresh();
      const memoryOnly=sameAdvice() && warningText().includes('7 GiB') && !include.checked;
      model.available_memory=10*2**30;model.resource_warning='CPU 부하가 높습니다.';refresh();
      const cpuOnly=sameAdvice() && warningText()===model.resource_warning;
      model.resource_warning='';choice.suitability='estimated_good';refresh();
      cheaper && memoryOnly && cpuOnly && sameAdvice() && !warningText() &&
        !include.checked && installCost()==='2.92 GB' && sent.length===setupStart
      """)
    check(
      """
      include.click();
      model.free_bytes=choice.required_bytes;refresh();
      const fitsPair=include.disabled && !include.checked && !captionInstall.disabled &&
        installCost()==='2.92 GB' && el('speaker-notice').innerText.includes('공간 부족');
      model.free_bytes+=model.speaker_profile.download_bytes;refresh();
      const fitsBoth=include.checked && !include.disabled && installCost()===withSpeaker;
      model.free_bytes=32e9;model.available_memory=2*2**30;refresh();captionInstall.click();
      const confirmed=sent.length===setupStart && captionInstall.innerText==='계속 설치하기';
      captionInstall.click();
      fitsPair && fitsBoth && confirmed && last('install_models','balanced') &&
        sent.at(-1).include_speaker===true && sent.length===setupStart+1
      """)
    check(
      """
      Object.assign(model,{speaker_offer:false,active:'balanced',qwen:true,hy:true,available_memory:10*2**30,
        job:{id:'speaker',stage:'downloading',action:'install',total:26530000,received:1}});
      fullCatalog();
      captionInstall.click();
      const pauseLabels=last('pause_install','speaker') && !('include_speaker' in sent.at(-1));
      model.job={id:'balanced',stage:'ready',action:'install',measurement:{slow:false,limited:false},
        speaker_error:'화자 구분 설치를 완료하지 못했습니다.'};refresh();
      const canRetry=el('models-dialog').open && el('speaker-notice').innerText===model.job.speaker_error &&
        !el('install-speaker').disabled && captionInstall.hidden;
      setSpeaker(true,{needs_retry:true});refresh();el('install-speaker').click();
      pauseLabels && canRetry && last('verify_models','speaker') && model.active==='balanced'
      """)
    check(
      """
      model.job={};refresh();el('models-dialog').close();el('settings-button').click();
      const labels=el('speaker-labels');
      const needsCheck=labels.disabled && el('speaker-setting-note').innerText.includes('다시 확인');
      setSpeaker(true);model.speaker_enabled=true;refresh('live');
      const blockedLive=labels.checked && labels.disabled;
      refresh();labels.click();
      const updateSent=last('set_speaker_labels') && sent.at(-1).enabled===false && labels.disabled;
      model.job={id:'speaker',stage:'error',action:'speaker_off',message:'설정을 저장할 수 없습니다.'};refresh();
      const failedSetting=labels.checked && !labels.disabled &&
        el('speaker-setting-note').innerText===model.job.message;
      el('settings-dialog').close();el('models-button').click();el('manage-profiles').click();
      needsCheck && blockedLive && updateSent && failedSetting && el('models-dialog').open &&
        selected('balanced') && captionInstall.hidden && !el('setup-models').classList.contains('has-error')
      """)
    check(
      """
      el('model-custom').click();el('model-asr').click();
      const catalogList=el('model-catalog'), catalogStart=sent.length;
      const asrRows=[...catalogList.querySelectorAll('button')];
      const keyDown=key=>document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key,bubbles:true}));
      asrRows[0].focus();keyDown('ArrowDown');
      const moved=document.activeElement===asrRows[1];
      keyDown('End');
      const grouped=moved && document.activeElement===asrRows.at(-1) &&
        catalogList.querySelectorAll('h4').length===2 && asrRows.map(row=>row.value).join()===speechOrder.join() &&
        catalogList.innerText.includes('오류율') && asrRows.every(row=>speechScoresMatch(row,componentInfo));
      const escapeMenu=new Event('cancel',{cancelable:true});
      el('models-dialog').dispatchEvent(escapeMenu);
      grouped && escapeMenu.defaultPrevented && catalogList.hidden && document.activeElement===el('model-asr') &&
        el('models-dialog').open && sent.length===catalogStart
      """)
    check(
      """
      el('models-dialog').close();
      Object.assign(model,{active:'',recommended:'',hy:false,qwen:false,job:{},available_memory:0,
        memory_saver:compactId,trial:'',tiers:[compactId,'light','balanced']});
      setSpeaker(false);fullCatalog([]);
      const stagedSmall=()=>Object.assign(p(compactId),{test_first:true,memory_bytes:3.5*2**30});
      stagedSmall();refresh();if(!el('models-dialog').open) el('models-button').click();
      const pressureStart=sent.length;
      const pendingTest=()=>selected(compactId) && captionInstall.dataset.command==='trial_models' &&
        captionInstall.disabled && !picker('.download-only').disabled && !!warningText();
      const zeroBlocked=pendingTest();
      model.available_memory=null;refresh();captionInstall.click();
      const missingBlocked=pendingTest();
      model.available_memory=4*2**30;model.resource_warning='현재 메모리 여유나 CPU 부하를 확인할 수 없습니다.';refresh();
      const missingLoad=pendingTest();
      model.job={id:compactId,action:'trial',stage:'paused'};refresh();
      const staysPaused=captionInstall.disabled && !el('analyze-device').disabled && !picker('.setup-cancel').disabled;
      model.job.stage='error';refresh();captionInstall.click();
      const retryBlocked=captionInstall.disabled;
      model.job={};model.resource_warning='';model.trial=compactId;refresh();
      zeroBlocked && missingBlocked && missingLoad && staysPaused && retryBlocked && !captionInstall.disabled &&
        captionInstall.dataset.command==='trial_models' && selected(compactId) && sent.length===pressureStart
      """)
    check(
      """
      Object.assign(model,{resource_warning:'CPU 상태를 확인할 수 없습니다. 다른 작업을 마친 뒤 직접 검사하세요.',trial:''});
      Object.assign(p(compactId),{manual_test:true}); refresh();
      const manualOnly=selected(compactId) && !captionInstall.disabled &&
        captionInstall.dataset.command==='trial_models' && warningText().includes('직접 검사');
      model.available_memory=null; refresh(); captionInstall.click();
      const missingMemory=captionInstall.disabled;
      model.available_memory=3*2**30; refresh(); captionInstall.click();
      const lowMemory=captionInstall.disabled;
      Object.assign(model,{available_memory:3*2**30,resource_warning:''});
      Object.assign(p(compactId),{manual_test:false,test_deferred:true}); refresh();
      manualOnly && missingMemory && lowMemory && captionInstall.disabled && warningText().includes('0.5 GiB') &&
        !picker('.setup-message').textContent &&
        sent.length===pressureStart
      """)
    check(
      """
      const newCandidate={id:'balanced',qwen:'qwen06',hy:'hy18q8',available:true,installed:true,test_deferred:true};
      const quickOptions={current:'light',active:'light',profiles:[
        {id:'light',qwen:'qwen06',hy:'hy18q4',available:true,installed:true}, newCandidate]};
      const quickMode=phase=>captionModels.options('mt',{models:quickOptions,phase},{
        choices:new Map([['local:hy18q8',{id:'local:hy18q8',provider:'local'}]]),
        modelLocked:()=>phase==='live',enoughSpace:()=>true,size:()=>'',space:()=>'',busy:false
      })[1];
      const gatedPick=()=>quickMode('idle').command==='review_profile' && !!quickMode('live').blocked;
      const gatedDeferred=gatedPick();
      newCandidate.slow=false;
      const checkedPick=quickMode('live').command==='select_translation' && !quickMode('live').blocked;
      Object.assign(newCandidate,{expired:true,test_deferred:false});
      const expiredPick=gatedPick();
      Object.assign(newCandidate,{expired:false,needs_review:true});
      const reviewPick=gatedPick();
      const unverified={...newCandidate,id:'efficient',qwen:'qwen17',hy:'hy18q4'};
      const verified={...unverified,id:'accurate',hy:'hy18q8',needs_review:false};
      quickOptions.profiles.push(unverified,verified);
      const pickAsr=()=>captionModels.options('asr',{models:quickOptions,phase:'idle'},{
        choices:new Map(), modelLocked:(cmd,id)=>cmd==='activate_profile' && id==='efficient',
        enoughSpace:()=>true,size:()=>'',space:()=>'',busy:false
      })[1];
      const availablePair=pickAsr();
      quickOptions.profiles.pop();
      const retestPair=pickAsr();
      gatedDeferred && checkedPick && expiredPick && reviewPick &&
        availablePair.profile==='accurate' && availablePair.command==='activate_profile' && !availablePair.blocked &&
        retestPair.profile==='efficient' && retestPair.command==='review_profile' && !retestPair.blocked
      """)
    check(
      """
      const alternative=el('try-alternative');
      Object.assign(model,{available_memory:4*2**30,recommended:'light',trial:compactId,trial_reason:'memory'});
      Object.assign(p('light'),{memory_bytes:7*2**30,test_deferred:true});
      Object.assign(stagedSmall(),{test_deferred:false}); refresh();
      const stablePick=selected('light') && !alternative.hidden && captionInstall.disabled &&
        picker('.model-option.recommended').dataset.id==='light';
      alternative.click();
      const pickedByHand=selected(compactId) && alternative.hidden && !captionInstall.disabled &&
        captionInstall.dataset.command==='trial_models';
      model.trial='';model.alternative=compactId;fullCatalog(['wsmall','hy18q4']);
      Object.assign(p('light'),{memory_bytes:7*2**30,test_deferred:true});
      Object.assign(p(compactId),{slow:false,first_ms:2100,final_ms:630,suitability:'measured_good',test_first:false});
      refresh();compare('light');
      const proven=!alternative.hidden && alternative.innerText.includes('통과');
      alternative.click();
      stablePick && pickedByHand && proven && selected(compactId) &&
        captionInstall.dataset.command==='activate_profile' && !captionInstall.disabled && sent.length===pressureStart
      """)
    check(
      """
      el('models-dialog').close();
      Object.assign(model,{recommended:'',alternative:'',memory_saver:'',trial:'',available_memory:5*2**30,
        tiers:[compactId,'wsmall_hy18q8','turbo_hy18q4']});
      fullCatalog(['wsmall','hy18q4']);
      Object.assign(p(compactId),{slow:true,limited:true,asr_ratio:1.21,final_ms:6064,evidence:'sample',
        suitability:'possible_lag',suitability_reason:'샘플에서 자막이 밀렸어요.'});
      refresh();if(!el('models-dialog').open) el('models-button').click();
      const lagInfo=()=>picker('.model-reason').innerText;
      const observed=lagInfo().includes('음성 인식') && lagInfo().includes('6.1초') &&
        !picker('.model-option[aria-pressed=true]') && captionInstall.hidden;
      p(compactId).asr_ratio=0.4;refresh();
      const translationOnly=!lagInfo().includes('음성 인식') && lagInfo().includes('6.1초');
      p(compactId).evidence='estimated';refresh();
      observed && translationOnly && !lagInfo().includes('6.1초') && sent.length===pressureStart
      """)
    check(
      """
      el('models-dialog').close();
      Object.assign(model,{recommended:'',alternative:'',memory_saver:'',available_memory:5*2**30,trial:'turbo_hy18q4',
        trial_reason:'check_recognition',tiers:[compactId,'wsmall_hy18q8','turbo_hy18q4']});
      fullCatalog(['wsmall','hy18q4','hy18q8']);
      Object.assign(p(compactId),{slow:false,content_warning:true,content_issue:'recognition',suitability:'content_warning'});
      Object.assign(p('wsmall_hy18q8'),{test_first:true,related_warning:'같은 음성 인식 모델로 검사했을 때 일부 표현을 확인하지 못했어요.'});
      p('turbo_hy18q4').test_first=true;
      refresh(); if (!el('models-dialog').open) el('models-button').click();
      const noAuto=!picker('.model-option[aria-pressed=true]') && captionInstall.hidden &&
        picker('.model-reason').innerText.includes('원문') && el('speaker-model').hidden;
      compare(compactId);
      const issue=p('wsmall_hy18q8').installed && !alternative.hidden && alternative.dataset.id==='turbo_hy18q4';
      el('model-custom').click();
      const customLink=!!alternative.offsetHeight && !alternative.hidden;
      alternative.click();
      const targeted=el('model-asr').value==='turbo' && el('model-mt').value==='turbo_hy18q4' &&
        captionInstall.dataset.command==='trial_models' && alternative.hidden;
      el('models-dialog').close();
      Object.assign(model,{trial:'',trial_reason:'',memory_saver:compactId,tiers:[compactId,'light','balanced']});
      fullCatalog([]);stagedSmall();refresh();if(!el('models-dialog').open) el('models-button').click();
      noAuto && issue && customLink && targeted && sent.length===pressureStart
      """)
    check(
      """
      model.available_memory=1;model.trial='';fullCatalog(['wsmall','hy18q4']);stagedSmall();refresh();
      const deferredPrimary=captionInstall.disabled && captionInstall.dataset.command==='benchmark_models' &&
        !el('profile-list').querySelector('button');
      el('model-installed').click();
      const storedCheck=()=>{
        const button=manage(compactId);
        if(button.getAttribute('aria-expanded')==='false') button.click();
        return button.closest('.installed-row').querySelector('[data-command=benchmark_models]');
      };
      const disabledCheck=storedCheck().disabled && el('empty-instruction').textContent==='설치한 모델을 확인하세요.';
      model.available_memory=5*2**30;refresh();
      deferredPrimary && disabledCheck && !storedCheck().disabled && sent.length===pressureStart
      """)
    check(
      """
      el('close-models').click();
      Object.assign(model,{active:'light',hy:true,qwen:true,trial:compactId});
      fullCatalog(['qwen06','hy18q4']);stagedSmall();refresh();
      el('models-button').click();el('model-custom').click();
      const selectedLight=()=>el('model-mt').value==='light' && el('model-asr').value==='qwen06';
      const idleLight=selectedLight();
      model.trial='';model.resource_warning='CPU 부하가 높습니다.';refresh();
      const busyLight=selectedLight();
      model.trial=compactId;model.resource_warning='';refresh();
      idleLight && busyLight && selectedLight() && sent.length===pressureStart
      """)
    check(
      """
      el('close-models').click();
      Object.assign(model,{active:'',hy:false,qwen:false,trial:'',job:{}});
      fullCatalog(['qwen06','hy18q8']);stagedSmall();refresh();
      if(!el('models-dialog').open) el('models-button').click();
      const pinnedSmall=()=>selected(compactId) && el('model-presets').getAttribute('aria-pressed')==='true';
      const noTrial=pinnedSmall();
      el('close-models').click();model.trial=compactId;refresh();
      if(!el('models-dialog').open) el('models-button').click();
      model.trial='';refresh();
      noTrial && pinnedSmall() && sent.length===pressureStart
      """)
    check(
      """
      el('close-models').click();
      Object.assign(model,{available_memory:4*2**30,tiers:[compactId,'wsmall_hy18q8','turbo_hy18q4']});
      fullCatalog([]);
      for (const id of model.tiers) Object.assign(p(id),{test_first:true,memory_bytes:p(id).installed_bytes+2*2**30});
      Object.assign(p('balanced'),{test_first:true,test_blocked:true,memory_bytes:9*2**30,final_ms:null});
      refresh(); if (!el('models-dialog').open) el('models-button').click();
      const compactLabels=optionIds().map(id=>picker('.model-option[data-id='+id+'] strong').textContent);
      const firstFits=selected(compactId) && !captionInstall.disabled;
      compare('turbo_hy18q4');
      const temporary=captionInstall.disabled && !picker('.download-only').hidden && warningText().includes('GiB') &&
        warningText().includes('다시 분석');
      el('model-custom').click();searchModels('균형 있게');
      captionInstall.click();picker('.download-only').click();
      firstFits && temporary && compactLabels.join()==='Whisper Small + Q4,Whisper Small + Q8,Whisper Turbo + Q4' &&
        el('custom-fit').innerText==='검사 불가' && el('custom-stats').innerText.includes('9 GiB') &&
        el('custom-reason').innerText.includes('전체 메모리') && !el('setup-models').innerText.includes('다시 분석한 뒤') &&
        captionInstall.hidden && captionInstall.disabled && picker('.download-only').hidden && sent.length===pressureStart
      """)
    check(
      """
      el('close-models').click();
      Object.assign(model,{active:'balanced',qwen:true,hy:true,tiers:[...model.tiers,'balanced']});
      fullCatalog(['qwen06','hy18q8']);
      Object.assign(p('balanced'),{test_first:true,test_blocked:true,memory_bytes:9*2**30,final_ms:null});
      refresh(); if (!el('models-dialog').open) el('models-button').click();
      const kept=selected('balanced') && captionInstall.hidden && warningText().includes('다시 측정');
      el('model-installed').click();
      if(manage('balanced').getAttribute('aria-expanded')==='false') manage('balanced').click();
      const retestActive=baseRow().querySelector('[data-command=benchmark_models]');
      retestActive.click();
      kept && retestActive.disabled && !baseRow().querySelector('[data-command=verify_models]').disabled &&
        sent.length===pressureStart
      """)
    check(
      """
      model.active='light';fullCatalog();
      Object.assign(p('balanced'),{test_first:true,test_blocked:true,memory_bytes:9*2**30,final_ms:null});
      const quickPick=(id,hy,base)=>cueReceive({phase:'idle',models:model,translations:{
        items:['hy18q4','hy18q8'].map(key=>({provider:'local',id:'local:'+key,name:key})),
        local_profile:id,selected:'local:'+hy,local:'local:'+hy,default_local:'local:'+base
      }});
      quickPick('balanced','hy18q8','hy18q4');
      if(manage('balanced').getAttribute('aria-expanded')==='false') manage('balanced').click();
      const cannotPromote=useDefault().disabled && baseRow().querySelector('[data-command=benchmark_models]').disabled;
      model.active='balanced';quickPick('light','hy18q4','hy18q8');
      if(manage('balanced').getAttribute('aria-expanded')==='false') manage('balanced').click();
      cannotPromote && !useDefault().disabled && sent.length===pressureStart
      """)
    check(
      """
      el('close-models').click();
      Object.assign(model,{memory_saver:'',recommended:'accurate',speaker_enabled:true,speaker_offer:false,
        tiers:['light','balanced','efficient','accurate'],available_memory:12*2**30});
      threeInstalled();
      if (!el('models-dialog').open) el('models-button').click();
      const completeSet=()=>selected('accurate') && speakerSetup(true) && speakerStatus.hidden &&
        el('speaker-size').innerText==='26.53 MB' && installCost()==='4.4 GB';
      const cardSizes=()=>[...el('model-options').querySelectorAll('.model-cost')].map(e=>e.innerText).join();
      const activeSet=completeSet() && cardSizes()==='총 2.39 GB,총 2.95 GB,총 3.84 GB,총 4.4 GB';
      compare('balanced');
      const reuseTranslation=installCost()==='1.01 GB';
      compare('efficient');
      const reuseRecognition=installCost()==='1.35 GB';
      compare('accurate');
      model.speaker_enabled=false;refresh();
      const mutedSet=speakerSetup(true) && speakerStatus.innerText==='사용 안 함' && installCost()==='4.38 GB' &&
        cardSizes()==='총 2.36 GB,총 2.92 GB,총 3.82 GB,총 4.38 GB';
      model.speaker_enabled=true;refresh();
      el('model-installed').click();
      const uniqueFiles=el('installed-total').innerText==='설치된 모델 3개 · 4.4 GB';
      el('model-presets').click();
      activeSet && reuseRecognition && reuseTranslation && mutedSet && uniqueFiles && completeSet() && sent.length===pressureStart
      """)
    check(
      """
      el('close-models').click();
      setSpeaker(false);model.speaker_enabled=false;
      Object.assign(model,{active:'',hy:false,qwen:false,memory_saver:'',recommended:'balanced',speaker_offer:true,speaker_default:true,
        tiers:['light','balanced','efficient','accurate'],available_memory:12*2**30});
      fullCatalog([]);if (!el('models-dialog').open) el('models-button').click();
      include.click();captionInstall.click();
      last('install_models','balanced') && sent.at(-1).include_speaker===false &&
        sent.length===pressureStart+1
      """)
    check(
      """
      el('models-dialog').close();
      Object.assign(model,{active:'balanced',hy:true,qwen:true,can_refresh_catalog:true,
        recommended:'balanced',speaker_offer:false,job:{}});
      fullCatalog();
      const opened=sent.length;
      el('models-button').click();
      const modelInfo=el('model-details'), deviceInfo=el('device-details');
      const localTiming=()=>modelInfo.querySelector('.local-performance').innerText;
      const correctLabels=[...el('model-modes').children].map(button=>button.innerText).join()==='추천 구성,전체 모델,설치한 모델';
      modelInfo.open=true;
      const localOnly=infoMatches('balanced') && !modelInfo.innerText.includes('고정 샘플 비교') &&
        !modelInfo.querySelector('article[data-role=speaker]').innerText.includes('지원 언어') &&
        modelInfo.querySelector('article[data-role=asr]').innerText.includes('지원 언어') &&
        !modelInfo.innerText.includes('%') && !modelInfo.innerText.includes('검사 74개') &&
        localTiming().includes('420 ms') && !modelInfo.innerText.includes('Apple M4 Pro') && !deviceInfo.open;
      deviceInfo.open=true;refresh();compare('efficient');
      const speechFocus=picker('.model-reason').innerText.includes('1.7B');
      compare('light');
      const followed=infoMatches('light') && localTiming().includes('이 컴퓨터에서 미측정') &&
        !modelInfo.querySelector('.local-performance dl') && !localTiming().includes('420 ms');
      el('model-custom').click();searchModels('openai llama.cpp 7B');change('model-asr','turbo');
      change('model-mt','turbo_hy7q8');modelInfo.open=true;
      correctLabels && localOnly && speechFocus && followed && infoMatches('turbo_hy7q8') &&
        !modelInfo.innerText.includes('비교 자료 없음') && !modelInfo.innerText.includes('검사 74개') &&
        menuItems('model-asr').length===2 && menuItems('model-mt').length===3 &&
        model.active==='balanced' && last('refresh_model_catalog') && sent.length===opened+1
      """)
    check(
      """
      searchModels('');
      // Synthetic scores keep malformed and mixed-runtime checks independent
      // of which actual models have two matching runs in this release.
      const sample={reference:'speech-en-ko-v1',environment:'Test host',metric:'asr',
        totals:[120,60],runtime_sha256:'a'.repeat(64),values:[6.75,8]};
      const samples=Object.fromEntries(Object.entries(componentInfo).map(([id,info])=>
        [id,{...info,benchmark:id==='wsmall'?{...sample,values:[9.31,11]}:undefined}]));
      const checkTurboSample=(patch, valid, shared)=>{
        const benchmark=patch && {...sample,...patch};
        model.component_info={...samples,turbo:{...samples.turbo,benchmark}};
        refresh();
        const details=infoMatches('turbo_hy7q8') && !modelInfo.innerText.includes('%');
        el('model-asr').click();
        const panel=el('model-catalog');
        const result=details && panel.querySelector('[aria-pressed=true]')?.value==='turbo' &&
          panel.querySelector('.catalog-metric').innerText.includes('Test host')===shared &&
          scoreLabel('turbo').includes('6.75%')===(valid && shared) &&
          scoreLabel('wsmall').includes('9.31%')===shared &&
          (shared || (!panel.innerText.includes('%') && !panel.querySelector('p')));
        el('model-asr').click();
        return result;
      };
      [null,{reference:undefined},{environment:' '},{totals:undefined},{runtime_sha256:undefined},
        {runtime_sha256:'a'.repeat(63)},{runtime_sha256:'A'.repeat(64)},{runtime_sha256:[sample.runtime_sha256]}]
        .every(patch=>checkTurboSample(patch,false,true)) &&
        [{reference:'other-v1'},{environment:'Other device'},{totals:[119,60]},{totals:[120,61]},
          {runtime_sha256:'b'.repeat(64)}].every(patch=>checkTurboSample(patch,true,false)) &&
        checkTurboSample({},true,true) && sent.length===opened+1
      """)
    check(
      """
      model.component_info={...samples,unused:{family:'Unused',variant:'Research only'},
        turbo:{...samples.turbo,benchmark:{...sample,values:[null,3]}}};
      refresh();
      const malformedRows=menuItems('model-asr');
      const malformed=!malformedRows.find(item=>item.value==='turbo').text.includes('%') &&
        !malformedRows.some(item=>item.text.includes('Research only'));
      delete model.component_info; refresh();
      const oldHost=modelInfo.innerText.includes('Whisper Large v3 Turbo Q8_0') &&
        !modelInfo.innerText.includes('%') && !modelInfo.innerText.includes('M4 Pro') &&
        !modelInfo.innerText.includes('undefined') &&
        menuItems('model-asr').map(o=>o.value).sort().join()===[...speechOrder].sort().join();
      el('models-dialog').close();refresh('live');el('models-button').click();
      const noRefreshLive=el('models-dialog').open && !deviceInfo.open && sent.length===opened+1;
      el('models-dialog').close();model.job={stage:'downloading',action:'download',id:'maximum',total:100,received:2};
      refresh();el('models-button').click();
      malformed && oldHost && noRefreshLive && sent.length===opened+1 && el('models-dialog').open
      """)
    check(
      """
      const orphanStart=sent.length, pendingCancel=picker('.setup-cancel'), pendingID='a'.repeat(64);
      model.job=orphan(pendingID);refresh();
      const dismissible=captionInstall.dataset.command==='dismiss_pending' && !captionInstall.disabled &&
        pendingCancel.hidden && el('models-label').innerText==='확인 필요' &&
        picker('.setup-message').innerText.includes('이미 받은 파일은 유지됩니다');
      captionInstall.click();
      const asking=!pendingCancel.hidden && picker('.setup-title').innerText.includes('지울까요');
      pendingCancel.click();
      const backedOut=pendingCancel.hidden && sent.length===orphanStart;
      captionInstall.click();
      model.job=orphan('b'.repeat(64));refresh();
      const stale=pendingCancel.hidden && captionInstall.innerText==='기록 지우기…';
      captionInstall.click();
      const fresh=sent.length===orphanStart;
      captionInstall.click();captionInstall.click();
      dismissible && asking && backedOut && stale && fresh && sent.length===orphanStart+1 &&
        last('dismiss_pending') && sent.at(-1).token==='b'.repeat(64) && Object.keys(sent.at(-1)).length===2
      """)
    check(
      """
      model.job=orphan('invalid');refresh();
      const invalidRecovery=captionInstall.hidden && pendingCancel.hidden;
      model.job=orphan(pendingID);refresh('live');
      const orphanLiveBlocked=captionInstall.disabled;
      model.job={stage:'paused',action:'download',id:'maximum',resume_blocked:true,
        message:'이 모델은 현재 이어받을 수 없습니다. 다운로드를 취소하고 다른 모델을 선택하세요.'};
      refresh();captionInstall.click();
      const cannotResume=captionInstall.hidden && !pendingCancel.hidden && !pendingCancel.disabled &&
        el('models-label').innerText==='확인 필요' && picker('.setup-message').innerText.includes('이어받을 수 없습니다');
      pendingCancel.click();
      invalidRecovery && orphanLiveBlocked && cannotResume && last('cancel_install','maximum') && sent.length===orphanStart+2
      """)
    check("uiErrors.length===0 || uiErrors.join(' | ')")
    print("Model setup checks passed")
    exit(0)
  }
}
// Hosted macOS runners can throttle background WebKit processes during the layout matrix.
let timeout: TimeInterval =
  ProcessInfo.processInfo.environment["GITHUB_ACTIONS"] == "true" ? 180 : 35
DispatchQueue.main.asyncAfter(deadline: .now() + timeout) {
  print("WebKit timeout in setup at", currentCase)
  exit(1)
}
MainActor.assumeIsolated {
  if CommandLine.arguments.contains("--wk") || reports != nil {
    let test = DesktopTest()
    test.view.navigationDelegate = test
    test.load()
    withExtendedLifetime(test) { application.run() }
  } else {
    let test = SetupTest()
    test.view.frameLoadDelegate = test
    test.view.mainFrame.loadHTMLString(html, baseURL: nil)
    withExtendedLifetime(test) { application.run() }
  }
}
