// From the repository root, xcrun swift -suppress-warnings tests/ui/test_setup.swift [snapshot-directory]
// Pass --wk for the WKWebView layout matrix or --layout for the in-process WebView fallback.
// All messages go to a local array. No native commands or downloads run.
import Cocoa
import WebKit

let application = NSApplication.shared
var currentCase = "loading"
let output = CommandLine.arguments.dropFirst().first(where: { !$0.hasPrefix("--") }).map {
  URL(fileURLWithPath: $0)
}
if let output {
  try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
}
func source(_ file: String) throws -> String {
  try String(contentsOfFile: "ui/" + file, encoding: .utf8)
}
let catalog = try String(contentsOfFile: "support/catalog.json", encoding: .utf8)
let mock = """
  window.sent = [];
  window.webkit = { messageHandlers: { cue: { postMessage: payload => sent.push(payload) } } };
  const catalog = \(catalog);
  const componentBytes = key => catalog.components[key].files.reduce((n,f)=>n+f.size,0);
  const speakerBytes = componentBytes('speaker');
  const presetParts = id => {
    const {qwen,hy}=catalog.profiles.find(p=>p.id===id);
    return {qwen,hy,asr_bytes:componentBytes(qwen),mt_bytes:componentBytes(hy)};
  };
  const removalToken = 'c'.repeat(64);
  window.setSpeaker = (installed, overrides = {}) => {
    model.speaker = installed;
    model.speaker_profile = {
      id:'speaker', name:'화자 구분', model_name:catalog.components.speaker.model_name,
      available:true, installed, installed_bytes:speakerBytes, download_bytes:installed?0:speakerBytes,
      required_bytes:installed?0:speakerBytes+67108864, removable:installed,
      removal_bytes:installed?speakerBytes:0, removal_parts:installed?['speaker']:[],
      removal_token:installed?removalToken:'', ...overrides
    };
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
    installed: false, available: true, partial_bytes: 0, removal_token:removalToken
  }));
  for (const p of profiles) p.stage_required_bytes=p.download_bytes+536870912;
  window.model = {
    tiers: ['light','balanced','efficient','accurate'],
    profiles, active: '', recommended: 'balanced', free_bytes: 48300000000,
    device: 'Apple M2 · CPU 8코어 · 메모리 16GB · 약 5.5GB 사용 가능 · GPU Apple M2 · Metal 권장 한도 12.0GB · GPU 공유 여유 추정 5.5GB · CPU 부하 32%',
    device_overview:'Apple M2 · 메모리 16GB\\n약 5.5GB 사용 가능',
    reason: '예상 추천 · 음성 인식 부담을 낮추면서 번역은 8비트 정밀도를 유지해요.',
  };
  setSpeaker(false);
  window.el = id => document.getElementById(id);
  window.refresh = (phase='idle') => cueReceive({phase, models:model});
  window.picker = selector => el('setup-models').querySelector(selector);
  window.selected = id => picker('.model-picker')?.dataset.id === id;
  window.presetMatches = id => {
    const profile=model.profiles.find(p=>p?.id===id), list=el('preset-models');
    if (!profile || !list?.offsetHeight || el('model-summary').innerText!=='모델 상세 정보' ||
        list.querySelectorAll('.profile-part').length!==2) return false;
    return [['asr','음성 인식',profile.asr],['mt','한국어 번역',profile.translation]].every(([role,label,name])=>{
      const row=list.querySelector('.profile-part[data-role='+role+']');
      const title=row?.querySelector('.component-role'), value=row?.querySelector('.component-name');
      return title?.innerText===label && value?.innerText===name && title.offsetHeight && value.offsetHeight &&
        row.scrollWidth<=row.clientWidth+1 && value.scrollWidth<=value.clientWidth+1;
    });
  };
  window.compare = id => {
    const section=el('model-compare');
    if (section.hidden) throw Error('No alternatives to compare');
    if (!section.open) section.querySelector('summary').click();
    const option=picker('.model-option[data-id='+id+']');
    if (!option?.offsetHeight) throw Error('Missing comparison for '+id);
    option.click();
  };
  window.optionIds = () => [...el('setup-models').querySelectorAll('.model-option')].map(o=>o.dataset.id);
  window.fullCatalog = (stored = ['qwen06','hy18q4','hy18q8']) => {
    model.profiles = catalog.profiles.map((p,i) => {
      const asr_installed=stored.includes(p.qwen), mt_installed=stored.includes(p.hy);
      const asr_bytes=componentBytes(p.qwen), mt_bytes=componentBytes(p.hy);
      const download_bytes=(asr_installed?0:asr_bytes)+(mt_installed?0:mt_bytes);
      const installed=asr_installed && mt_installed;
      return {...p, preset:i<6, available:true, asr_installed, mt_installed, asr_bytes, mt_bytes,
        installed, installed_bytes:asr_bytes+mt_bytes,
        download_bytes, required_bytes:download_bytes ? download_bytes+67108864 : 0,
        stage_required_bytes:download_bytes ? download_bytes+536870912 : 0,
        suitability:'unknown', suitability_reason:'내장 음성으로 번역 속도를 확인하세요.',
        removable:installed, removal_parts:installed?[p.hy]:[], removal_bytes:installed?mt_bytes:0,
        removal_token:installed?removalToken:''};
    });
    Object.assign(model.profiles.find(p=>p.id==='light'), {suitability:'estimated_good'});
    Object.assign(model.profiles.find(p=>p.id==='balanced'), {
      suitability:'measured_good',suitability_reason:'내장 음성으로 원활한 실행을 확인했어요.',
      first_ms:2110, final_ms:420, asr_ratio:0.25
    });
    model.clear_keys=[...new Set(stored)].filter(key=>key!=='speaker');
    model.unique_bytes=model.clear_bytes=model.clear_keys.reduce((n,key)=>n+componentBytes(key),0);
    model.clear_profiles=model.profiles.filter(p=>p.installed).map(p=>p.id);
    model.model_folder_available=true;
    model.clear_token='a'.repeat(64);
    refresh();
  };
  window.change = (id,value) => {
    el(id).value=value;
    el(id).dispatchEvent(new Event('change'));
  };
  window.installedRows = () => [...el('installed-models').querySelectorAll('.installed-row')];
  window.manage = id => el('installed-models').querySelector('button.installed-grid[data-id='+id+']');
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
    const badges=[...inventory.querySelectorAll('.model-state')].filter(badge=>badge.offsetHeight && badge.innerText==='현재 선택');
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
      el('speaker-info').innerText==='WeSpeaker ResNet34 (VoxCeleb)' && el('speaker-size').innerText==='26.53 MB' &&
      ['speaker-label','speaker-info','speaker-size'].every(id=>row.contains(el(id)) && el(id).offsetHeight>0);
  };
  window.speakerHidden = () => el('speaker-model').hidden && !el('speaker-model').offsetHeight &&
    !el('installed-models').contains(el('speaker-model')) &&
    el('install-speaker').hidden && el('install-speaker').disabled &&
    el('remove-speaker').hidden && el('remove-speaker').disabled;
  window.speakerSetup = installed => {
    const slot=el('speaker-setup'), action=el('install-speaker'), status=el('speaker-installed');
    return speakerIdentity() && slot.contains(el('speaker-model')) &&
      (el('setup-models').compareDocumentPosition(slot)&Node.DOCUMENT_POSITION_FOLLOWING) &&
      (slot.compareDocumentPosition(el('model-details'))&Node.DOCUMENT_POSITION_FOLLOWING) &&
      el('remove-speaker').hidden && el('remove-speaker').disabled &&
      (installed ? action.hidden && action.disabled && status.offsetHeight>0 && status.innerText==='✓ 설치됨' :
        status.hidden && action.offsetHeight>0 && action.innerText==='추가 설치');
  };
  window.threeInstalled = () => {
    model.active='accurate'; model.previous=''; model.hy=model.qwen=true;
    setSpeaker(true);
    fullCatalog(['qwen17','hy18q8']);
    Object.assign(model.profiles.find(p=>p.id==='accurate'), {
      removal_parts:['qwen17','hy18q8'], removal_bytes:model.unique_bytes,
      suitability:'measured_good', suitability_reason:'내장 음성으로 원활한 실행을 확인했어요.',
      final_ms:552, asr_ratio:0.3125, first_ms:1194
    });
    refresh();
  };
  window.checkThreeInstalled = (expanded=false) => {
    const inventory=el('installed-models'), pairs=el('installed-profiles'), rest=el('installed-components');
    const speaker=el('speaker-model'), primary=el('primary-profile'), row=installedRows()[0];
    if (![primary,pairs,speaker].every(section=>section?.parentElement===inventory) ||
        !inventory.contains(rest) || el('additional-models').offsetHeight ||
        !(primary.compareDocumentPosition(speaker)&Node.DOCUMENT_POSITION_FOLLOWING) ||
        !(speaker.compareDocumentPosition(pairs)&Node.DOCUMENT_POSITION_FOLLOWING) ||
        components(rest).length || el('installed-heading')?.offsetHeight)
      return 'expected one caption configuration and a separate speaker model';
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
        row.querySelectorAll('.installed-remove').length!==1 || !row.querySelector('.installed-remove').offsetHeight)
      return 'expected labelled performance and one delete button on the configuration';
    if (manage('accurate').getAttribute('aria-expanded')!==String(expanded) ||
        !!row.querySelector('.profile-option')!==expanded || row.querySelectorAll('.component-name').length!==2 ||
        (expanded && (!command('benchmark_models') || !command('verify_models') || command('activate_profile'))))
      return 'expanding the configuration should add only details and management actions';
    return 'ok';
  };
  window.sharedRemoval = () => {
    const parts=el('remove-components');
    const entry=(action,role,name)=>{
      const row=parts.querySelector('.remove-component[data-action='+action+']');
      return row && row.querySelector('.component-role').innerText===role &&
        row.querySelector('.component-name').innerText===name &&
        row.querySelector('.component-state').innerText===(action==='remove'?'삭제':'유지');
    };
    return el('remove-dialog').open && el('remove-title').innerText==='‘가볍게’ 구성을 삭제할까요?' &&
      el('confirm-remove').innerText==='구성 삭제' && el('remove-space').innerText.includes('1.35 GB') &&
      parts.querySelectorAll('.remove-component').length===2 &&
      parts.querySelector('.component-note')?.innerText.includes('균형 있게') &&
      entry('remove','한국어 번역','Hy-MT3 1.8B Q4_K_M') && entry('keep','음성 인식','Qwen3-ASR 0.6B 8-bit');
  };
  window.command = type => el('installed-models').querySelector('.installed-grid[aria-expanded=true]')?.parentElement.querySelector('button[data-command='+type+']');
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
      device:'Apple M4 Pro · CPU 12코어 · 메모리 24GB · 약 5.2GB 사용 가능 · GPU Apple M4 Pro',
      device_overview:'Apple M4 Pro · 메모리 24GB\\n약 5.2GB 사용 가능'
    });
    fullCatalog(['qwen17','hy18q8']);
    Object.assign(model.profiles.find(p=>p.id==='balanced'), {
      suitability:'estimated_good', suitability_reason:'원활한 실행이 예상돼요.', first_ms:null, final_ms:null, asr_ratio:null
    });
    Object.assign(model.profiles.find(p=>p.id==='accurate'), {
      suitability:'measured_good', suitability_reason:'내장 음성으로 원활한 실행을 확인했어요.',
      slow:false, asr_ratio:0.3125, first_ms:1194, final_ms:548, load_warning:'지금은 메모리 여유가 적어요.'
    });
    Object.assign(model.profiles.find(p=>p.id==='advanced'), {suitability:'possible_lag',suitability_reason:'지연 주의'});
    refresh(); el('models-button').click();
  };
  window.steadyMatches = (warning=true) => {
    const option=picker('.model-option.recommended'), summary=picker('.model-picker');
    const tag=summary.querySelector('.model-tag').innerText, copy=summary.querySelector('.model-reason');
    const note=summary.querySelector('.model-load-warning');
    return optionIds().join()==='light,balanced,accurate' && option?.dataset.id==='accurate' &&
      option.getAttribute('aria-current')==='true' && summary.getAttribute('aria-live')==='polite' &&
      option.dataset.fit===(warning?'possible_lag':'measured_good') &&
      option.querySelector('.model-fit').textContent===(warning?'여유 적음':'샘플 번역 지연 548 ms') &&
      selected('accurate') && presetMatches('accurate') && summary.querySelector('strong').innerText==='정확도 우선' &&
      tag.includes('샘플 검사') && tag.includes('현재 선택') && el('install-models').hidden &&
      copy.innerText===model.reason && copy.innerText.includes('548 ms') &&
      (warning ? note?.offsetHeight>0 && note.offsetWidth>0 && note.innerText.includes('메모리') : !note?.textContent);
  };
  window.browse = () => {
    const count = sent.length, active = model.active;
    const section=el('model-compare');
    const current=model.active && model.hy && model.qwen ? model.active : '';
    const expected = current ? ['light','balanced'] : ['balanced','light'];
    const ids=optionIds();
    if (ids.length>3+Number(!!current) || !expected.every(id=>ids.includes(id)) || ids.includes('accurate')) return 'unexpected comparisons '+ids;
    if (!selected('balanced') || !presetMatches('balanced') || section.open || section.hidden ||
        picker('.model-option').offsetHeight || picker('.model-picker').hidden) return 'initial recommendation';
    compare('light');
    if (!selected('light') || !presetMatches('light') || section.open || document.activeElement!==picker('.model-heading'))
      return 'comparison did not return to the selected models';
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
          model.device='Apple M4 Max · CPU 16코어 · 메모리 64GB · 약 18.0GB 사용 가능 · GPU Apple M4 Max';
          model.device_overview='Apple M4 Max · 메모리 64GB\\n약 18.0GB 사용 가능';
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
          model.recommended='';
          model.reason='메모리 압력이 높습니다. 메모리를 많이 쓰는 앱을 닫고 다시 분석하세요.';
          model.profiles.forEach(p=>Object.assign(p,{suitability:'possible_lag',suitability_reason:model.reason}));
          refresh();
      """, "#analyze-device, .model-picker .model-reason"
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
      "#install-models, #model-compare summary, #models-heading"
    ),
    (
      "details",
      "el('model-details').open=true; el('model-details').scrollIntoView({block:'start'})",
      "#close-models, #model-details summary, #profile-list section"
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
          el('clear-models').scrollIntoView({block:'nearest'})
      """,
      "#installed-total, #installed-profiles .installed-row, #installed-heading, #clear-models"
    ),
    (
      "installed",
      """
          manage('light').click();
          el('clear-models').scrollIntoView({block:'nearest'})
      """,
      "#installed-heading, #installed-profiles button[aria-expanded=true], .installed-row .profile-actions, #clear-models"
    ),
    (
      "remove-profile",
      "manage('light').parentElement.querySelector('.installed-remove').click()",
      "#remove-title, #remove-space, #remove-components, #remove-help, #confirm-remove"
    ),
    (
      "installed-three",
      """
          el('remove-dialog').close('cancel');
          threeInstalled(); el('models-dialog').scrollTop=0
      """,
      "#installed-total, #primary-profile .installed-row, #speaker-info, #speaker-size, #speaker-installed, #remove-speaker"
    ),
    (
      "installed-three-expanded", "manage('accurate').click()",
      "#primary-profile .installed-row, .installed-row .profile-actions, #primary-profile .installed-remove"
    ),
    (
      "legacy-installed",
      """
          manage('accurate').click();
          model.clear_bytes=0;setSpeaker(true,{legacy:true});
          model.profiles.find(p=>p.id==='accurate').legacy=true;
          refresh()
      """,
      "#primary-profile .installed-row, #primary-profile .installed-remove, #speaker-info, #speaker-installed, #remove-speaker"
    ),
    (
      "legacy-confirm",
      "manage('accurate').parentElement.querySelector('.installed-remove').click()",
      "#remove-title, #remove-space, #remove-help, #confirm-remove"
    ),
    (
      "installed-all",
      """
          el('remove-dialog').close('cancel');setSpeaker(false);model.active='balanced';
          fullCatalog(Object.keys(catalog.components)); manage('light').click();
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
      "turbo-active",
      """
          model.active='turbo_hy18q8';fullCatalog(Object.keys(catalog.components));el('model-custom').click()
      """, "#model-asr, #model-mt, #custom-name"
    ),
    (
      "direct-comparison",
      """
          model.active='qwen17lite_hy7q8';model.tiers=['light','balanced','efficient',model.active];
          refresh();el('model-presets').click();
          compare('qwen17lite_hy7q8')
      """, "#close-models, .model-picker strong, #model-compare summary"
    ),
    (
      "profiles",
      """
          model.active='balanced';standardTiers();el('model-presets').click();
          compare('light');
          el('model-details').open=true; el('model-details').scrollIntoView({block:'start'})
      """, "#close-models, #model-details summary, #profile-list section"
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
          setSpeaker(true,{legacy:true,removable:false,removal_reason:'기존 버전에서 설치한 모델은 삭제할 수 없습니다.'});
          refresh()
      """, "#model-asr, #model-mt, #speaker-info, #speaker-size, #speaker-installed"
    ),
    (
      "speaker-protected", "el('model-installed').click()",
      "#speaker-info, #speaker-notice, #speaker-installed"
    ),
    (
      "language",
      """
          el('models-dialog').close(); el('settings-button').click();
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
    "installed-more-dark-680", "installed-more-light-520", "remove-profile-dark-520",
    "installed-three-dark-520", "installed-three-dark-680", "installed-three-light-520",
    "installed-three-expanded-dark-680", "installed-three-expanded-light-520",
    "manual-live-light-520", "turbo-active-dark-520", "direct-comparison-dark-520",
    "legacy-installed-dark-520", "legacy-confirm-dark-520", "speaker-light-520",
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
            if (window.sent.some(v=>v.type!=='set_theme' && v.type!=='ready')) return 'unexpected command';
            const dialog=el('models-dialog').open ? el('models-dialog') : el('settings-dialog');
            const screen='\(screen)';
            if (screen==='pressure' && (picker('.model-option.recommended') ||
                !picker('.model-picker strong').innerText.includes('보류') ||
                picker('.model-picker .model-reason').innerText!==model.reason ||
                !el('install-models').hidden || !el('model-compare').hidden || el('analyze-device').disabled))
              return 'stale or missing pressure guidance';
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
                if (optionIds().join()!=='advanced,light,accurate' || !selected(id) ||
                    picker('.model-picker strong').innerText!==model.profiles.find(p=>p.id===id).name)
                  return 'wrong 7B model';
              } else if (screen==='steady') {
                if (!steadyMatches()) return 'measured recommendation or load warning lost';
              } else if (screen==='direct-comparison') {
                if (!selected(model.active) || !picker('.model-picker .model-tag').innerText.includes('현재 선택'))
                  return 'custom comparison identity';
              } else if (screen!=='alternative') {
                const result=browse();
                if (result!=='ok') return result;
              } else if (!selected('light')) return 'alternative';
              const card=picker('.model-picker').getBoundingClientRect();
              if (!card.width || !card.height || card.left<0 || card.right>innerWidth || card.top<0 || card.bottom>innerHeight)
                return 'selected models '+JSON.stringify(card);
              const comparison=el('model-compare');
              if (comparison.hidden || comparison.open || picker('.model-option').offsetHeight) return 'comparison should start collapsed';
              comparison.querySelector('summary').click();
              const options=[...el('model-options').children];
              const current=options.filter(o=>o.getAttribute('aria-current')==='true');
              if (current.length>1 || options.length>3+current.length || options.filter(o=>o.getAttribute('aria-pressed')==='true').length!==1)
                return 'wrong number of alternatives or selected rows';
              for (const option of options) {
                const rect=option.getBoundingClientRect();
                const profile=model.profiles.find(p=>p.id===option.dataset.id);
                if (!option.innerText.includes(profile.name) || !option.innerText.includes(profile.asr) ||
                    !option.innerText.includes(profile.translation) || !option.querySelector('.model-fit').innerText)
                  return 'missing model information '+profile.id;
                if (rect.left<card.left-1 || rect.right>card.right+1 || rect.height<36 || option.scrollWidth>option.clientWidth+1 ||
                    option.scrollHeight>option.clientHeight+1) return 'comparison clipped '+profile.id;
              }
              if (picker('.model-option[aria-pressed=true]').dataset.id!==picker('.model-picker').dataset.id) return 'selection mismatch';
              comparison.querySelector('summary').click();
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
                el('model-asr').options.length!==6 || el('model-mt').options.length!==5))
              return 'incomplete catalog or unexpected pair';
            if (screen==='remove-profile' && !sharedRemoval()) return 'shared deletion consent';
            if (screen==='installed-more' || screen==='installed') {
              const other=manage('light').parentElement, expanded=screen==='installed';
              if (installedRows().length!==2 || !primaryPair('balanced') || components().length!==3 ||
                  !el('installed-components').contains(component('mt','hy18q4')) || !el('additional-models').offsetHeight ||
                  !el('installed-profiles').contains(other) ||
                  manage('light').getAttribute('aria-expanded')!==String(expanded))
                return 'current pair and additional translator';
              if (expanded && (other.querySelectorAll('.profile-part').length!==2 ||
                  !showsPart(other.querySelector('.profile-part[data-role=asr]'),'음성 인식','Qwen3-ASR 0.6B 8-bit','1.01 GB') ||
                  !showsPart(other.querySelector('.profile-part[data-role=mt]'),'한국어 번역','Hy-MT3 1.8B Q4_K_M','1.35 GB') ||
                  !command('activate_profile') || !command('benchmark_models') || !command('verify_models')))
                return 'expanded alternative must identify both models and expose its actions';
            }
            if (screen.startsWith('installed-three')) {
              const result=checkThreeInstalled(screen==='installed-three-expanded');
              if (result!=='ok') return result;
            }
            if (screen==='installed-all') {
              if (installedRows().length!==30 || components().length!==11 ||
                  components(el('installed-components')).length!==9 || !primaryPair('balanced') ||
                  el('installed-total').innerText!=='설치된 모델 11개 · 27.86 GB' ||
                  !catalog.profiles.every(p=>component('asr',p.qwen) && component('mt',p.hy)))
                return 'expected 11 models shared across 30 configurations';
            }
            if (screen==='installed-long') {
              const pair=model.profiles.find(p=>p.qwen==='turbo' && p.hy==='hy7q8');
              if (component('asr','turbo').querySelector('.component-name').innerText!==pair.asr ||
                  component('mt','hy7q8').querySelector('.component-name').innerText!==pair.translation)
                return 'long model names lost on refresh';
            }
            if (dialog.open && dialog===el('models-dialog')) {
              const library=el('model-installed').getAttribute('aria-pressed')==='true';
              const container=el(library?'installed-models':'speaker-setup');
              if (el('model-modes').hidden || (library && !model.speaker)) {
                if (!speakerHidden()) return 'unexpected speaker row or active control';
              } else if (library) {
                if (!container.contains(el('speaker-model')) || !speakerIdentity() ||
                    !el('speaker-installed').offsetHeight || !el('install-speaker').hidden)
                  return 'missing installed speaker or unexpected install action';
              } else if (!speakerSetup(model.speaker)) return 'speaker setup placement, fields or actions';
              for (const field of container.querySelectorAll(
                  '.installed-row, .installed-grid, .installed-component, .profile-performance, .component-role, .component-name, .component-size, .component-state, #speaker-model, .speaker-details, #speaker-notice, #install-speaker')) {
                if (field.clientWidth && (field.scrollWidth>field.clientWidth+1 || field.scrollHeight>field.clientHeight+1))
                  return 'clipped model field '+(field.id||field.className)+' '+field.scrollWidth+'x'+field.scrollHeight+
                    ' in '+field.clientWidth+'x'+field.clientHeight+' '+field.innerText;
              }
            }
            if (screen==='manual-live' && (!el('install-models').hidden || picker('.download-only').disabled))
              return 'unsafe or inaccessible action during live translation';
            if (screen==='turbo-active') {
              // Native select elements report the control width even when the text is clipped.
              for (const select of [el('model-asr'),el('model-mt')]) {
                const style=getComputedStyle(select);
                const label=document.createElement('span');
                label.style.cssText='position:absolute;white-space:pre;visibility:hidden';
                label.style.font=style.fontWeight+' '+style.fontSize+' '+style.fontFamily;
                document.body.append(label);
                const room=select.clientWidth-parseFloat(style.paddingLeft)-parseFloat(style.paddingRight);
                for (const option of select.options) {
                  label.textContent=option.text;
                  if (label.offsetWidth>room) return 'clipped label '+option.text+' '+label.offsetWidth+' > '+room;
                }
                label.remove();
              }
            }
            if (screen==='details' && (!dialog.open || !selected('light') || !presetMatches('light') || !el('model-details').open))
              return 'details did not follow selection';
            if (['manual','installed','download','paused','error'].includes(screen) && el('preset-models').offsetHeight)
              return 'stale preset model pair';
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
  print("Passed \(screens.count * 12) layout checks in \(type(of:view))")
  exit(0)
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
  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    Task {
      do {
        try await inspectLayout(
          webView, evaluate: { try await webView.evaluateJavaScript($0) as? String },
          snapshot: {
            let image = try await webView.takeSnapshot(configuration: nil)
            return NSBitmapImageRep(data: image.tiffRepresentation!)!
          })
      } catch {
        print(error)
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
      refresh();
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
      selected('balanced') && sent.length===1 && !el('model-compare').open &&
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
        if (!type) return button.hidden;
        button.click();
        return !button.hidden && last(type,'balanced');
      };
      retry('verify',true,'verify_models') && retry('verify',false,'install_models') &&
      retry('install',true,'activate_profile') && retry('activate',true,'activate_profile') &&
      retry('benchmark',true,'benchmark_models') && retry('cancel',false,'cancel_install') &&
      retry('remove',true,'')
      """)
    check(
      """
      const speakerAction=el('install-speaker'), speakerStatus=el('speaker-installed');
      const speakerRemove=el('remove-speaker'), speakerRow=el('speaker-model');
      const speakerJob = (stage, command, button=el('install-models')) => {
        model.job={id:'speaker',action:'install',stage,received:10000000,total:speakerBytes};
        refresh();
        const before=sent.length;
        speakerAction.click(); speakerRemove.click();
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
      speakerAction.click(); speakerRemove.click();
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
      const candidate=selected('efficient') && picker('.model-picker .model-tag').innerText==='검사 후보' &&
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
      model.job={}; refresh(); el('model-presets').click();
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
      last('resume_install','efficient') && sent.length===trialStart+4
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
      model.recommended='accurate'; refresh();
      !picker('.model-option.recommended') && !optionIds().includes('accurate') && selected('balanced')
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
      model.job={}; model.recommended='balanced'; refresh();
      const beforeSpeaker=sent.length;
      delete model.speaker_profile;
      refresh(); speakerAction.click(); speakerRemove.click();
      const absentSpeaker=speakerHidden() && !el('remove-dialog').open;
      setSpeaker(false); refresh();
      el('model-installed').click();
      speakerAction.click(); speakerRemove.click();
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
      speakerSetup(false) && speakerAction.disabled && el('speaker-notice').innerText===model.speaker_profile.reason &&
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
      const translatedFits=picker('.setup-message').innerText.includes('Korean audio') && englishFits.length>0 && englishFits.every(o=>
        !/[가-힣]/.test(o.querySelector('.model-fit').textContent) &&
        !/원활|확인 필요|자막 지연 가능|실행 불가/.test(o.textContent));
      refresh();
      translatedFits && optionIds().join()==='advanced,maximum' && selected('advanced') &&
      presetMatches('advanced') && el('preset-models').innerText.includes('Hy-MT3 7B Q4_K_M')
      """)
    check(
      """
      compare('maximum');
      selected('maximum') && el('model-compare').open===false &&
      presetMatches('maximum') && el('preset-models').innerText.includes('Hy-MT3 7B Q8_0')
      """)
    check(
      """
      standardTiers();
      optionIds().join()==='balanced,light' && selected('balanced') &&
      !el('profile-list').querySelector('button[data-id=maximum]')
      """)
    check(
      """
      highTiers();
      el('model-installed').click();
      manage('light').click();
      manage('light').getAttribute('aria-expanded')==='true' && !!manage('balanced') &&
      !!command('activate_profile') && !command('remove_profile') && el('model-details').hidden
      """)
    check(
      """
      el('model-presets').click();
      compare(model.recommended);
      optionIds().join()==='advanced,maximum' && selected('advanced') &&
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
      optionIds().join()==='future_v2-3,balanced' &&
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
      const lagNotPromoted=!optionIds().includes('advanced');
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
      el('model-asr').value='qwen17';
      el('model-asr').dispatchEvent(new Event('change'));
      el('model-mt').value='maximum';
      el('model-mt').dispatchEvent(new Event('change'));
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
      foregroundOnly && sent.length===beforeCustom+1 && last('download_models','maximum')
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
      const lightProfile=model.profiles.find(p=>p.id==='light');
      Object.assign(lightProfile,{legacy:true,removal_parts:['qwen06','hy18q4'],
        removal_bytes:lightProfile.installed_bytes,removal_affects:['balanced']});
      refresh();
      if(!el('models-dialog').open) el('models-button').click();
      el('model-installed').click();
      const initial=sent.length;
      setSpeaker(true); refresh();
      const speakerTabCheck=['presets','custom','installed','presets','installed'].every(mode=>{
        el('model-'+mode).click();
        speakerAction.click();
        if(mode==='installed') return el('installed-models').contains(speakerRow) &&
          !speakerStatus.hidden && speakerAction.hidden && speakerAction.disabled && !speakerRemove.hidden &&
          !!speakerRemove.querySelector('svg') && speakerRemove.title==='모델 삭제' &&
          speakerStatus.innerText==='✓ 설치됨' && el('installed-total').innerText==='설치된 모델 4개 · 4.29 GB' &&
          components().length===3 && speakerIdentity();
        speakerRemove.click();
        return speakerSetup(true) && !el('remove-dialog').open;
      });
      speakerTabCheck && el('models-heading').innerText==='모델 설치 및 관리' &&
      el('models-dialog').querySelectorAll('#speaker-model').length===1 &&
      el('models-dialog').innerText.split('WeSpeaker').length===2 &&
      el('clear-models').innerText==='음성 인식·번역 모델 삭제 · 4.27 GB' && sent.length===initial
      """)
    check(
      """
      refresh('live');speakerRemove.click();
      const liveRemoveBlocked=speakerRemove.disabled && !el('remove-dialog').open;
      setSpeaker(true,{legacy:true,removable:false,removal_reason:'이전 버전의 모델은 삭제할 수 없습니다.'});
      refresh();speakerRemove.click();
      liveRemoveBlocked && speakerRemove.hidden && speakerRemove.disabled && !speakerStatus.hidden &&
      el('speaker-notice').innerText===model.speaker_profile.removal_reason &&
      !el('remove-dialog').open && sent.length===initial
      """)
    check(
      """
      setSpeaker(true);refresh();speakerRemove.click();
      el('remove-dialog').open && el('remove-title').innerText==='‘화자 구분’ 모델을 삭제할까요?' &&
      el('confirm-remove').innerText==='모델 삭제' &&
      el('remove-space').innerText.includes('26.53 MB') &&
      el('remove-components').querySelectorAll('.remove-component').length===1 &&
      el('remove-components').querySelector('[data-action=remove]').innerText.includes('WeSpeaker ResNet34 (VoxCeleb)') &&
      sent.length===initial
      """)
    check(
      """
      el('remove-dialog').close('cancel');
      const removeLight=manage('light').parentElement.querySelector('.installed-remove');
      removeLight.click();
      removeLight.title==='구성 삭제' && removeLight.querySelector('svg[aria-hidden=true]') &&
      removeLight.getAttribute('aria-label')==='가볍게 구성 삭제' &&
      el('remove-dialog').open && el('remove-space').innerText.includes('2.36 GB') &&
      el('remove-title').innerText==='‘가볍게’ 구성을 삭제할까요?' && el('confirm-remove').innerText==='구성 삭제' &&
      el('remove-components').querySelectorAll('.remove-component[data-action=remove]').length===2 &&
      el('remove-components').querySelector('.remove-component[data-action=keep]').innerText.includes('WeSpeaker ResNet34 (VoxCeleb)') &&
      el('remove-impact').innerText.includes('균형 있게') && sent.length===initial
      """)
    check(
      """
      el('remove-dialog').close('cancel');el('clear-models').click();
      el('remove-title').innerText.includes('음성 인식·번역') &&
      el('remove-components').querySelectorAll('[data-action=remove]').length===3 &&
      el('remove-components').querySelector('[data-action=keep]').innerText.includes('WeSpeaker') &&
      el('remove-impact').innerText.includes('다시 번역하려면') &&
      el('remove-space').innerText.includes('4.27 GB') && sent.length===initial
      """)
    check(
      """
      el('remove-dialog').close('cancel');
      [undefined, 'd'.repeat(63), 'z'.repeat(64)].every(token=>{
        lightProfile.removal_token=model.speaker_profile.removal_token=token;
        refresh();
        const trash=manage('light').parentElement.querySelector('.installed-remove');
        trash?.click(); speakerRemove.click();
        return (!trash || trash.hidden) && speakerRemove.hidden && !el('remove-dialog').open && sent.length===initial;
      })
      """)
    check(
      """
      lightProfile.removal_token=model.speaker_profile.removal_token=removalToken;
      lightProfile.removal_parts=['qwen06','unknown'];
      model.speaker_profile.removal_parts=['hy18q8'];
      model.clear_keys=['hy18q8','unknown'];
      refresh();
      const invalidTrash=manage('light').parentElement.querySelector('.installed-remove');
      invalidTrash?.click();speakerRemove.click();el('clear-models').click();
      !invalidTrash && speakerRemove.hidden && el('clear-models').hidden && !el('remove-dialog').open && sent.length===initial
      """)
    check(
      """
      setSpeaker(false);
      model.active='balanced'; model.previous='light'; model.recommended='light';
      fullCatalog();
      manage('light').parentElement.querySelector('.installed-remove').click();
      sharedRemoval() && sent.length===initial
      """)
    check(
      """
      el('remove-dialog').close('cancel');
      cueReceive({phase:'idle',models:model,translations:{
        items:model.profiles.filter(p=>p.installed).map(p=>({provider:'local',id:'local:'+p.hy,name:p.translation})),
        local_profile:'light',selected:'local:hy18q4',local:'local:hy18q4',default_local:'local:hy18q8'
      }});
      const extraTranslator = key => components(el('installed-components')).length===1 &&
        el('installed-components').contains(component('mt',key)) && components().length===3;
      primaryPair('light') && extraTranslator('hy18q8') && manage('balanced').innerText.includes('기본 구성') &&
      el('installed-total').innerText==='설치된 모델 3개 · 4.27 GB' && speakerHidden() && sent.length===initial
      """)
    check(
      """
      // One managed translator is cleared while the other translator and recognizer are legacy.
      const bulkImpact = (key, removed) => {
        model.clear_profiles=[removed];
        model.clear_keys=[key];
        model.clear_bytes=componentBytes(key);
        cueReceive({phase:'idle',models:model,translations:{local_profile:'light',items:[]}});
        el('clear-models').click();
        const impact=el('remove-impact').innerText;
        const rows=el('remove-components');
        const accurate=el('remove-dialog').open && rows.querySelectorAll('[data-action=remove]').length===1 &&
          rows.querySelectorAll('[data-action=keep]').length===2 &&
          rows.querySelector('[data-action=remove] .component-name').innerText===model.profiles.find(p=>p.id===removed).translation &&
          impact.includes('이전 버전의 원본 파일');
        el('remove-dialog').close('cancel');
        return accurate ? impact : '';
      };
      const removingQuick=bulkImpact('hy18q4','light'), removingDefault=bulkImpact('hy18q8','balanced');
      fullCatalog();
      removingQuick.includes('‘균형 있게’ 구성으로 돌아갑니다.') &&
      removingDefault.includes('기본 구성이 삭제됩니다.') && removingDefault.includes('다시 선택') &&
      !removingDefault.includes('사용 중인 구성도 삭제') && sent.length===initial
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
      el('model-asr').options.length===6 && el('model-mt').options.length===5 &&
      paired()===turbo && el('install-models').dataset.id===turbo &&
      el('model-pair').innerText.includes('사용 중') &&
      el('model-mt').selectedOptions[0].text.includes('현재 선택') &&
      [...el('model-mt').options].some(o=>o.value==='turbo_hy18q4' && o.text.includes('설치됨')) &&
      [...el('model-asr').options].filter(o=>o.text.includes('현재 선택')).map(o=>o.value).join()==='qwen06' &&
      el('setup-models').innerText.includes('874.19 MB') && sent.length===initial
      """)
    check(
      """
      change('model-mt','turbo_hy7iq2');
      change('model-asr','wsmall');
      const keptActive=paired()==='wsmall_hy18q8';
      model.active=''; model.hy=model.qwen=false; model.recommended='balanced'; model.previous='';
      fullCatalog(['hy18q4']); change('model-asr','turbo');
      const keptInstalled=paired()==='turbo_hy18q4';
      fullCatalog([]); change('model-asr','wsmall');
      const pickedRecommended=paired()==='wsmall_hy18q8';
      const allPairs = [...el('model-asr').options].every(o=>{
        change('model-asr',o.value);
        return el('model-mt').options.length===5 &&
          [...el('model-mt').options].every(t=>{
            change('model-mt',t.value);
            return el('install-models').dataset.id===t.value && picker('.download-only').dataset.id===t.value;
          });
      });
      keptActive && keptInstalled && pickedRecommended && allPairs && sent.length===initial
      """)
    check(
      """
      el('model-installed').click();
      !el('browse-models').hidden && installedRows().length===0 && !el('installed-heading')?.offsetHeight &&
      components().length===0 && el('installed-total').innerText==='설치된 모델 0개' &&
      speakerHidden() && el('clear-models').hidden && el('model-details').hidden
      """)
    check(
      """
      fullCatalog(['hy18q4']);
      components().length===1 && el('installed-components').contains(component('mt','hy18q4')) &&
      showsPart(component('mt','hy18q4'),'한국어 번역','Hy-MT3 1.8B Q4_K_M','1.35 GB') &&
      !el('installed-models').querySelector('[aria-current=true]') && installedRows().length===0 &&
      el('installed-total').innerText==='설치된 모델 1개 · 1.35 GB' && speakerHidden() && sent.length===initial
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
      manage('accurate').click();
      const expandedPair=checkThreeInstalled(true)==='ok' && command('remove_profile').title==='구성 삭제';
      refresh('live');
      const commands=['benchmark_models','verify_models','remove_profile'].map(type=>command(type));
      commands.forEach(button=>button.click());
      const lockedPair=commands.every(button=>button.disabled) && !el('remove-dialog').open;
      refresh();
      const unlockedPair=commands.every(button=>!command(button.dataset.command).disabled);
      manage('accurate').click();
      expandedPair && lockedPair && unlockedPair && checkThreeInstalled()==='ok' && sent.length===initial
      """)
    check(
      """
      model.active='balanced'; fullCatalog(['qwen06','hy18q4','hy18q8','turbo']);
      const p = id => model.profiles.find(p=>p.id===id);
      setSpeaker(false);
      Object.assign(p(turbo), {final_ms:310, asr_ratio:0.5, first_ms:1823,
        removal_parts:['turbo'], removal_bytes:p(turbo).asr_bytes});
      p('turbo_hy18q4').final_ms=490;
      refresh();
      manage(turbo).click();
      const rows=installedRows(), turboRow=manage(turbo).parentElement;
      rows.map(row=>row.querySelector('.installed-grid').dataset.id).join()==='balanced,turbo_hy18q8,turbo_hy18q4,light' &&
      primaryPair('balanced') && manage('light').parentElement.innerText.includes('미측정') &&
      ['2.00배','310 ms','1823 ms'].every(value=>turboRow.innerText.includes(value)) &&
      el('installed-total').innerText==='설치된 모델 4개 · 5.14 GB' && components().length===4 &&
      el('installed-models').querySelectorAll('.profile-option').length===1 && sent.length===initial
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
      // Flush the close handler synchronously while the in-process WebView is inside the test driver.
      const confirmRemove = () => {
        el('remove-dialog').close('remove');
        el('remove-dialog').dispatchEvent(new Event('close'));
        el('remove-dialog').returnValue='';
      };
      const beforeRemove=sent.length;
      command('remove_profile').click(); const bytePrompt=el('remove-dialog').open;
      p(turbo).removal_bytes++; refresh(); confirmRemove();
      const staleRejected=bytePrompt && sent.length===beforeRemove && el('installed-message').innerText.includes('다시 확인');
      command('remove_profile').click(); const tokenPrompt=el('remove-dialog').open;
      p(turbo).removal_token='d'.repeat(64); refresh(); confirmRemove();
      const staleTokenRejected=tokenPrompt && sent.length===beforeRemove;
      command('remove_profile').click(); confirmRemove();
      staleRejected && staleTokenRejected && last('remove_profile',turbo) &&
      sent.at(-1).token===p(turbo).removal_token && sent.length===beforeRemove+1
      """)
    check(
      """
      refresh(); manage('balanced').click(); command('remove_profile').click(); confirmRemove();
      last('remove_current_profile','balanced') && sent.at(-1).token===removalToken
      """)
    check(
      """
      refresh(); el('clear-models').click(); model.clear_token='b'.repeat(64);refresh();confirmRemove();
      const staleClearRejected=last('remove_current_profile','balanced');
      el('clear-models').click();confirmRemove();
      staleClearRejected && last('clear_models') && sent.at(-1).token===model.clear_token
      """)
    check(
      """
      refresh();
      const unfinished=el('clear-partials'), beforeCleanup=sent.length;
      const totalBefore=el('installed-total').innerText;
      const absent=unfinished.hidden;
      model.partials={keys:['wsmall','hy7iq2'],bytes:320000000,token:'c'.repeat(64)};
      refresh('live');
      const cannotClearLive=unfinished.disabled;
      refresh(); unfinished.click();
      const previewOk=el('remove-dialog').open && el('remove-title').innerText.includes('미완료') &&
        el('remove-components').querySelectorAll('[data-action=remove]').length===2 &&
        el('remove-space').innerText.includes('320 MB') && el('installed-total').innerText===totalBefore;
      model.partials.token='d'.repeat(64); refresh(); confirmRemove();
      const staleCleanupRejected=sent.length===beforeCleanup;
      unfinished.click(); confirmRemove();
      const sentCleanup=sent.length===beforeCleanup+1 && last('clear_partials') &&
        sent.at(-1).token===model.partials.token && !('id' in sent.at(-1));
      delete model.partials; refresh();
      absent && cannotClearLive && previewOk && staleCleanupRejected && sentCleanup && unfinished.hidden
      """)
    check(
      """
      model.active='';model.hy=model.qwen=false;setSpeaker(true);fullCatalog([]);
      const onlySpeaker=el('installed-total').innerText==='설치된 모델 1개 · 26.53 MB' && el('clear-models').hidden &&
        !speakerStatus.hidden && speakerIdentity() && components().length===0 && installedRows().length===0;
      speakerRemove.click();confirmRemove();
      onlySpeaker && last('remove_profile','speaker') && sent.at(-1).token===removalToken
      """)
    check(
      """
      setSpeaker(false); refresh();
      const afterSpeakerRemoval=sent.length;
      speakerAction.click(); speakerRemove.click();
      const emptyLibrary=speakerHidden() && el('installed-total').innerText==='설치된 모델 0개';
      el('browse-models').click();
      emptyLibrary && !el('remove-dialog').open && sent.length===afterSpeakerRemoval &&
      speakerSetup(false) && !speakerAction.disabled
      """)
    check(
      """
      model.active=turbo;model.hy=model.qwen=true; el('models-dialog').close();
      fullCatalog(['qwen06','hy18q4','hy18q8','turbo']); el('models-button').click();
      selected('balanced') && picker('.model-option[aria-current=true]').dataset.id===turbo &&
      el('compare-current').innerText.includes(p(turbo).name) && !el('install-models').hidden &&
      el('use-asr-terms').disabled && !el('term-fields').disabled && !el('add-term').disabled
      """)
    check(
      """
      el('model-presets').click();
      optionIds().join()==='balanced,light,'+turbo && picker('.model-option[aria-current=true]').dataset.id===turbo &&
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
      el('folder-status').innerText.includes('폴더 오류') && !el('choose-model-folder').disabled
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
      model.job.staged=true; refresh('live');
      const awaitingVerification=captionInstall.hidden && !picker('.setup-space').innerText && scanTrial.disabled;
      picker('.setup-cancel').click(); delete model.job.staged;
      awaitingVerification && last('cancel_install',turbo)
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
      slowPair.suitability='possible_lag';
      model.job={id:turbo,stage:'ready',action:'activate',measurement:{limited:true,slow:false},
        message:'자막이 밀릴 수 있어 기존 구성을 유지했습니다.'};refresh();
      const countBeforeWarning=sent.length;
      el('install-models').click();
      const retained=model.active==='balanced' && sent.length===countBeforeWarning &&
        el('models-dialog').open && picker('.setup-message').classList.contains('warning');
      el('install-models').click();
      delete slowPair.suitability;
      retained && sent.length===countBeforeWarning+1 && last('activate_profile',turbo)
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
      el('close-models').click();
      const compactId='wsmall_hy18q4', compactStart=sent.length;
      Object.assign(model,{active:'',previous:'',recommended:'',trial:'',memory_saver:compactId,
        tiers:[compactId,'light','balanced'],hy:false,qwen:false,job:{},free_bytes:64e9});
      fullCatalog([]);
      const compactProfile=model.profiles.find(p=>p.id===compactId);
      compactProfile.suitability='possible_lag';
      refresh(); el('models-button').click();
      const firstOption=()=>picker('.model-option[data-id='+compactId+']');
      !selected(compactId) && !el('model-compare').hidden && !el('model-compare').open &&
        firstOption().querySelector('strong').textContent.includes('Whisper Small') &&
        firstOption().textContent.includes(compactProfile.name) &&
        picker('.model-picker .model-tag').innerText==='' && !el('preset-models').offsetHeight &&
        captionInstall.hidden && captionInstall.disabled && sent.length===compactStart
      """)
    check(
      """
      compare(compactId); captionInstall.click();
      const cautioned=sent.length===compactStart && picker('.setup-message').classList.contains('warning');
      model.free_bytes=1; refresh();
      const blocked=captionInstall.disabled;
      el('close-models').click(); model.free_bytes=64e9;
      model.trial=compactId; model.trial_reason='memory'; compactProfile.suitability='unknown';
      refresh(); el('models-button').click();
      const trialLabel=firstOption().querySelector('.model-fit').textContent;
      captionInstall.click();
      cautioned && blocked && trialLabel==='검사 후보' && sent.length===compactStart+1 &&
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
      el('model-custom').click();searchModels('wHisper Q8_0');
      const onlyWhisper=[...el('model-asr').options].map(o=>o.value).sort().join()==='turbo,wsmall';
      searchModels('small 1.8B q8_0');
      onlyWhisper && el('model-asr').options.length===1 && el('model-asr').value==='wsmall' &&
      el('model-mt').options.length===1 && captionInstall.dataset.id==='wsmall_hy18q8' && sent.length===qStart
      """)
    check(
      """
      qInstalled.click(); captionInstall.click(); picker('.download-only').click();
      const noMatch=el('model-asr').disabled && el('model-mt').disabled && el('model-details').hidden &&
        el('model-pair').innerText.includes('일치하는 구성이 없습니다') && !el('setup-space').innerText &&
        captionInstall.hidden && captionInstall.disabled && qInstalled.getAttribute('aria-pressed')==='true';
      searchModels('');change('model-asr','turbo');
      const savedPairs=[...el('model-mt').options].map(o=>o.value).sort().join();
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
      el('model-presets').click();
      const choiceModel=p('balanced');
      Object.assign(choiceModel, {evidence:'usage', recognizer_kind:'qwen'});
      for(const id of ['accurate','efficient','maximum']) p(id).suitability='estimated_good';
      model.usage_history=true; refresh();
      const recommended=selected('balanced') && picker('.model-tag').innerText.includes('실제 사용') &&
        optionIds().join()==='light,accurate,efficient,balanced' && !el('compare-current').innerText;
      choiceModel.usage_warning='recognition';model.recommended='light'; refresh();
      const current=el('compare-current').innerText.includes('균형 있게');
      compare('balanced');
      const recognition=picker('.model-load-warning').innerText.includes('음성 인식');
      choiceModel.usage_warning='translation';refresh();
      recommended && current && recognition && picker('.model-load-warning').innerText.includes('번역') &&
      !picker('.model-load-warning').innerText.includes('음성 인식') && sent.length===qStart
      """)
    check(
      """
      el('model-installed').click();
      const clearHistory=el('clear-performance');
      const hasNote=clearHistory.offsetHeight && !clearHistory.disabled &&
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
      Object.assign(restorePair('balanced'), {content_warning:true,suitability:'content_warning',
        suitability_reason:'샘플의 숫자나 핵심 표현을 확인하지 못했습니다. 다른 구성과 비교해 보세요.'});
      cueReceive({phase:'idle',models:model,translations:{
        items:['hy18q4','hy18q8'].map(id=>({provider:'local',id:'local:'+id,name:id})),
        local_profile:'light',selected:'local:hy18q4',local:'local:hy18q4',default_local:'local:hy18q8'
      }});
      el('model-installed').click();
      const baseRow=()=>manage('balanced').closest('.installed-row');
      if(manage('balanced').getAttribute('aria-expanded')!=='true') manage('balanced').click();
      const useDefault=()=>baseRow().querySelector('[data-command="activate_profile"]');
      useDefault().click();
      const confirmsContent=sent.length===restoreStart && baseRow().querySelector('.warning').innerText.includes('표현');
      useDefault().click();
      confirmsContent && sent.length===restoreStart+1 && last('select_translation','local:hy18q8') &&
        sent.at(-1).confirmed===true
      """)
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
  if CommandLine.arguments.contains("--wk") {
    let test = DesktopTest()
    test.view.navigationDelegate = test
    test.view.loadHTMLString(html, baseURL: nil)
    withExtendedLifetime(test) { application.run() }
  } else {
    let test = SetupTest()
    test.view.frameLoadDelegate = test
    test.view.mainFrame.loadHTMLString(html, baseURL: nil)
    withExtendedLifetime(test) { application.run() }
  }
}
