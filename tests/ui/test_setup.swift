// From the repository root, xcrun swift -suppress-warnings tests/ui/test_setup.swift [snapshot-directory]
// Pass --wk for the WKWebView layout matrix or --layout for the in-process WebView fallback.
// All messages go to a local array. No native commands or downloads run.
import Cocoa
import WebKit

let application = NSApplication.shared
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
  const profiles = [
    ['light', '가볍게', '0.6B', 'Q4_K_M'], ['balanced', '균형 있게', '0.6B', 'Q8_0'],
    ['accurate', '정확도 우선', '1.7B', 'Q8_0'], ['efficient', '인식 강화', '1.7B', 'Q4_K_M']
  ].map(([id, name, asr, quant], i) => ({
    id, name, qwen: asr==='1.7B'?'qwen17':'qwen06', asr: 'Qwen3-ASR ' + asr + ' 8-bit', translation: 'Hy-MT3 1.8B ' + quant,
    download_bytes: [2359203394, 2919299682, 4376384951, 3816288663][i],
    required_bytes: [2426312258, 2986408546, 4443493815, 3883397527][i],
    reason:['저장 공간과 메모리 사용을 줄입니다.', '작은 음성 인식 모델과 정밀한 번역 모델을 사용합니다.',
            '음성 인식과 번역 모두에 큰 모델을 사용합니다.', '긴 발화 인식에 집중하고 번역 모델 크기를 줄입니다.'][i],
    suitability: ['measured_good', 'estimated_good', 'possible_lag', 'unknown'][i],
    suitability_reason: ['실측 결과가 좋습니다.', '이 Mac의 성능에 잘 맞을 것으로 예상합니다.',
      '긴 문장을 인식할 때 번역이 늦어질 수 있습니다.', '아직 측정한 결과가 없습니다.'][i],
    installed: false, available: true, partial_bytes: 0
  }));
  window.model = {
    tiers: ['light','balanced','efficient','accurate'],
    profiles, active: '', recommended: 'balanced', free_bytes: 48300000000,
    device: 'Apple M2 · CPU 8코어 · 메모리 16GB · 약 8.5GB 사용 가능 · GPU Apple M2 · Metal 권장 한도 12.0GB · GPU 공유 여유 추정 8.5GB · CPU 부하 32%',
    reason: '예상 추천 · 음성 인식 부담을 줄이면서 번역 품질을 유지하는 구성입니다.',
    speaker_profile: {id:'speaker', available:true, download_bytes:26500000, required_bytes:28000000}
  };
  window.el = id => document.getElementById(id);
  window.refresh = (phase='idle') => cueReceive({phase, models:model});
  window.picker = selector => el('setup-models').querySelector(selector);
  window.selected = id => picker('.model-slide.selected')?.dataset.id === id;
  window.optionIds = () => [...el('setup-models').querySelectorAll('.model-option')].map(o=>o.dataset.id);
  const catalog = \(catalog);
  window.fullCatalog = (stored = ['qwen06','hy18q4','hy18q8']) => {
    const bytes = key => catalog.components[key].files.reduce((n,f) => n + f.size, 0);
    model.profiles = catalog.profiles.map(p => {
      const asr_installed=stored.includes(p.qwen), mt_installed=stored.includes(p.hy);
      const asr_bytes=bytes(p.qwen), mt_bytes=bytes(p.hy);
      const download_bytes=(asr_installed?0:asr_bytes)+(mt_installed?0:mt_bytes);
      return {...p, available:true, asr_installed, mt_installed, asr_bytes, mt_bytes,
        installed:asr_installed && mt_installed, installed_bytes:asr_bytes+mt_bytes,
        download_bytes, required_bytes:download_bytes ? download_bytes+67108864 : 0,
        suitability:'unknown', suitability_reason:'내장 음성으로 번역 속도를 확인하세요.',
        removable:true, removal_bytes:mt_bytes};
    });
    Object.assign(model.profiles.find(p=>p.id==='light'), {suitability:'estimated_good'});
    Object.assign(model.profiles.find(p=>p.id==='balanced'), {
      suitability:'measured_good',suitability_reason:'내장 음성으로 원활한 실행을 확인했어요.',
      first_ms:2110, final_ms:420, asr_ratio:0.25
    });
    model.unique_bytes=model.clear_bytes=stored.reduce((n,key)=>n+bytes(key),0);
    model.model_folder_available=true;
    model.clear_token='a'.repeat(64);
    refresh();
  };
  window.change = (id,value) => {
    el(id).value=value;
    el(id).dispatchEvent(new Event('change'));
  };
  window.manage = id => el('installed-profiles').querySelector('button[data-id='+id+']');
  window.command = type => el('installed-profiles').querySelector('.installed-grid[aria-expanded=true]')?.parentElement.querySelector('button[data-command='+type+']');
  window.highTiers = () => {
    if (!model.profiles.some(p=>p.id==='advanced')) {
      const large = {qwen:'qwen17', asr:'Qwen3-ASR 1.7B 8-bit', available:true, installed:false, suitability:'estimated_good'};
      model.profiles.push(
        {...large,id:'advanced',name:'번역 강화',translation:'Hy-MT3 7B Q4_K_M',download_bytes:7613387735,required_bytes:7680496599},
        {...large,id:'maximum',name:'최고 사양',translation:'Hy-MT3 7B Q8_0',download_bytes:11193605111,required_bytes:11260713975});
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
  window.browse = () => {
    const get = selector => picker(selector);
    const click = selector => get(selector).click();
    const count = sent.length, active = model.active;
    if (optionIds().join() !== 'light,balanced,efficient,accurate') return 'option order';
    if (!selected('balanced')) return 'initial recommendation';
    click('.model-option[data-id=light]');
    if (!selected('light')) return 'left neighbor';
    click('.model-next');
    if (!selected('balanced')) return 'next';
    click('.model-option[data-id=efficient]');
    if (!selected('efficient')) return 'right neighbor';
    click('.model-prev');
    if (!selected('balanced')) return 'previous';
    click('.model-option[data-id=accurate]');
    refresh();
    if (!selected('accurate')) return 'option selection lost on refresh';
    const key = key => get('.model-track').dispatchEvent(new KeyboardEvent('keydown',{key,bubbles:true,cancelable:true}));
    get('.model-track').focus({preventScroll:true});
    key('ArrowLeft');
    if (!selected('efficient')) return 'left key';
    key('ArrowRight');
    if (!selected('accurate')) return 'right key';
    click('.model-option.recommended');
    if (!selected('balanced')) return 'return to recommendation';
    if (sent.length!==count || model.active!==active) return 'browsing changed active model or sent a command';
    return 'ok';
  };
  window.last = (type, id) => sent.at(-1).type === type && sent.at(-1).id === id;
  """
let html = try source("index.html")
  .replacingOccurrences(of: "<!--__CUE_VERSION__-->", with: "1.2.3")
  .replacingOccurrences(of: "/*__CUE_TOKENS__*/", with: source("tokens.css"))
  // Measure final card positions synchronously, even when system motion effects are enabled.
  .replacingOccurrences(
    of: "/*__CUE_STYLE__*/",
    with: source("style.css") + "\n.model-slide, .model-highlight { transition: none !important; }"
  )
  .replacingOccurrences(of: "<!--__CUE_SPEAKER_AVATARS__-->", with: source("speaker-avatars.svg"))
  .replacingOccurrences(of: "/*__CUE_SCRIPT__*/", with: mock + "\n" + source("app.js"))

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
          model.tiers=['light','accurate','advanced','maximum'];
          model.profiles.find(p=>p.id==='accurate').suitability='estimated_good';
          Object.assign(model.profiles.find(p=>p.id==='maximum'),{
            suitability:'possible_lag',suitability_reason:'큰 번역 모델을 사용하면 자막이 밀릴 수 있습니다.'});
          model.reason='예상 추천 · 큰 번역 모델을 쓸 수 있어요. 자막 속도를 위해 메모리 부담을 낮췄어요.';
          refresh()
      """, "#install-models, #models-heading"
    ),
    (
      "high-alternative",
      """
          el('models-dialog').scrollTop=0;
          picker('.model-next').click()
      """, "#close-models, #analyze-device, #install-models"
    ),
    (
      "setup", "el('models-dialog').close(); standardTiers(); el('models-button').click()",
      "#install-models, #models-heading"
    ),
    (
      "missing", "el('close-models').click(); refresh()",
      "#record-button, #models-button, #settings-button, #library-back"
    ),
    (
      "alternative", "el('record-button').click(); picker('.model-option[data-id=accurate]').click()",
      "#install-models, #setup-models .model-option.recommended, #models-heading"
    ),
    (
      "details", "el('model-details').open=true; el('model-details').scrollIntoView({block:'start'})",
      "#close-models, #model-details summary, #profile-list section"
    ),
    (
      "download",
      """
          el('model-details').open=false; el('models-dialog').scrollTop=0;
          picker('.model-option.recommended').click();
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
      """, "#model-asr, #model-mt, .download-only, #install-models, #install-speaker"
    ),
    (
      "manual-live",
      "refresh('live')", "#model-asr, #model-mt, .download-only, .setup-message"
    ),
    (
      "installed",
      "refresh(); el('model-installed').click(); manage('light').click()",
      "#installed-heading, #installed-profiles button, .installed-row .profile-actions, #clear-models"
    ),
    (
      "legacy-installed",
      """
          model.active='accurate'; fullCatalog(['qwen17','hy18q8']);
          model.clear_bytes=0;model.speaker=true;
          Object.assign(model.speaker_profile,{installed:true,legacy:true,removable:true,name:'화자 구분',removal_bytes:26534404});
          Object.assign(model.profiles.find(p=>p.id==='accurate'),{legacy:true,removal_bytes:model.unique_bytes,
            final_ms:552,asr_ratio:0.3125,first_ms:1194});
          refresh()
      """, "#installed-heading, #installed-profiles .installed-remove, #install-speaker"
    ),
    (
      "legacy-confirm",
      "manage('accurate').parentElement.querySelector('.installed-remove').click()",
      "#remove-title, #remove-space, #remove-help, #confirm-remove"
    ),
    (
      "installed-all",
      """
          el('remove-dialog').close('cancel');model.speaker=false;model.active='balanced';
          fullCatalog(Object.keys(catalog.components)); manage('light').click();
          el('models-dialog').scrollTop=0
      """, "#close-models, #model-modes, #installed-heading"
    ),
    (
      "turbo-active",
      """
          model.active='turbo_hy18q8';refresh();el('model-custom').click()
      """, "#model-asr, #model-mt, #custom-name, #install-speaker"
    ),
    (
      "profiles",
      """
          model.active='balanced';refresh();el('model-presets').click();
          picker('.model-option[data-id=light]').click();
          el('model-details').open=true; el('model-details').scrollIntoView({block:'start'})
      """, "#close-models, #model-details summary, #profile-list section"
    ),
    (
      "speaker", "el('install-speaker').scrollIntoView({block:'center'})",
      "#close-models, #install-speaker"
    ),
    (
      "language",
      """
          el('models-dialog').close(); el('settings-button').click();
          cueReceive({phase:'idle', models:model, language:{bilingual:true,forced:false}});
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
    "high-recommended-dark-520", "high-alternative-light-520", "setup-dark-520", "alternative-light-520",
    "missing-dark-520", "language-light-520", "language-dark-860", "download-light-680", "models-dark-860", "profiles-light-980",
    "error-dark-520", "manual-dark-520", "manual-download-light-520", "manual-dark-860",
    "installed-dark-520", "installed-light-520", "installed-all-dark-520", "location-light-520",
    "manual-live-light-520", "turbo-active-dark-520", "legacy-installed-dark-520", "legacy-confirm-dark-520",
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
            if (['setup','models','alternative','high-recommended','high-alternative'].includes(screen)) {
              if (screen.startsWith('high-')) {
                const id=screen==='high-recommended' ? 'advanced' : 'maximum';
                if (optionIds().join()!==model.tiers.join() || !selected(id) ||
                    picker('.model-slide.selected strong').innerText!==model.profiles.find(p=>p.id===id).name)
                  return 'wrong 7B model';
              } else if (screen!=='alternative') {
                const result=browse();
                if (result!=='ok') return result;
              } else if (!selected('accurate')) return 'alternative';
              const track=picker('.model-track').getBoundingClientRect();
              const card=picker('.model-slide.selected').getBoundingClientRect();
              if (!card.width || !card.height || card.left<0 || card.right>innerWidth || card.top<0 || card.bottom>innerHeight ||
                  Math.abs(card.left+card.right-track.left-track.right)>2) return 'selected card '+JSON.stringify(card);
              const options=[...el('setup-models').querySelectorAll('.model-option')];
              let edge=track.left;
              for (const option of options) {
                const rect=option.getBoundingClientRect();
                const profile=model.profiles.find(p=>p.id===option.dataset.id);
                if (option.querySelector('strong').innerText!==profile.name) return 'wrong name '+profile.id;
                if(rect.left<edge-1 || rect.right>track.right+1 || rect.width<80 || option.scrollWidth>option.clientWidth ||
                   option.scrollHeight>option.clientHeight) return 'model control clipped '+option.dataset.id;
                edge=rect.right;
              }
              const chosen=options.find(o=>o.getAttribute('aria-pressed')==='true');
              const highlight=picker('.model-highlight').getBoundingClientRect();
              // Legacy WebView rounds the transform's reference width to whole CSS pixels per step.
              const tolerance=Math.max(1,options.indexOf(chosen)*0.5);
              if(!chosen || Math.abs(chosen.getBoundingClientRect().left-highlight.left)>tolerance ||
                 chosen.dataset.id!==picker('.model-slide.selected').dataset.id)
                return 'selection mismatch';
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
            if (screen==='manual-download' && (el('model-mt').value!=='turbo_hy18q8' ||
                el('model-asr').options.length!==6 || el('model-mt').options.length!==5))
              return 'incomplete catalog or unexpected pair';
            if (screen==='installed-all' && el('installed-profiles').childElementCount!==30)
              return 'wrong installed profile count';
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
            if (screen==='details' && (!dialog.open || !selected('accurate') || !el('model-details').open))
              return 'details did not follow selection';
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
    check("""
      refresh();
      el('models-dialog').open && !el('model-details').open && !el('settings-dialog').open &&
      !el('settings-dialog').querySelector('.model-picker') && sent.length===1
      """)
    check("""
      el('close-models').click(); refresh();
      !el('models-dialog').open && el('record-label').textContent==='모델 설치' && el('models-label').textContent==='모델 설치'
      """)
    check("""
      el('record-button').click();
      el('models-dialog').open && sent.length===1
      """)
    check("""
      el('close-models').click();
      document.dispatchEvent(new KeyboardEvent('keydown', {key:'Enter',metaKey:true}));
      sent.length === 1 && last('ready') && !el('session-controls').hidden && el('models-dialog').open &&
      el('setup-models').innerText.includes('2.92 GB') && el('setup-models').innerText.includes('2.99 GB') &&
      browse()==='ok'
      """, "initial")
    check(
      """
      const track = picker('.model-track');
      const pointer = (type,x) => track.dispatchEvent(new PointerEvent(type,{pointerId:1,button:0,clientX:x}));
      pointer('pointerdown',160); pointer('pointermove',90); pointer('pointerup',90);
      selected('efficient') && sent.length===1
      """)
    check(
      """
      for(let i=0;i<3;i++) track.dispatchEvent(new WheelEvent('wheel',{deltaX:-50,cancelable:true}));
      selected('balanced') && sent.length===1
      """)
    check(
      """
      picker('.model-option[data-id=accurate]').click();
      el('install-models').click();
      sent.length===1 && selected('accurate') && !!picker('.setup-message.warning')?.innerText
      """, "lag-warning")
    check("el('install-models').click(); sent.length===2 && last('install_models','accurate')")
    check(
      "refresh(); picker('.model-option.recommended').click(); selected('balanced')"
    )
    check(
      "el('install-models').click(); el('install-models').click(); sent.length === 3 && last('install_models','balanced')"
    )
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
      model.job={}; model.recommended=''; model.reason='Metal 장치 없음';
      model.profiles=profiles.map(p=>({...p,suitability:'unsupported',available:false}));
      refresh();
      el('install-models').disabled && el('setup-models').innerText.includes('Metal 장치 없음')
      """)
    check("model.profiles=[]; refresh(); el('analyze-device').click(); last('analyze_device')")
    check(
      "model.profiles=profiles; model.free_bytes=1; refresh(); el('install-models').disabled && el('setup-models').innerText.includes('공간 부족')"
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
    check("model.job={}; model.recommended='balanced';refresh();el('suggest-model').hidden")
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
      model.job={}; model.recommended='light'; refresh();
      selected('balanced') && el('install-models').hidden &&
      picker('.model-option.recommended').dataset.id==='light'
      """)
    check(
      """
      model.recommended='accurate'; refresh(); picker('.model-option[data-id=accurate]').click();
      selected('accurate') && picker('.model-next').disabled &&
      picker('.model-announcement').textContent.includes(model.profiles[2].suitability_reason)
      """)
    check(
      """
      picker('.model-option[data-id=efficient]').click();
      model.job={stage:'error',id:'balanced',action:'verify',message:'검증 오류'}; refresh();
      picker('.setup-message').innerText.includes('검증 오류') && picker('.model-picker').hidden
      """)
    check(
      """
      picker('.model-other').click();
      selected('balanced') && !picker('.model-option.recommended') && !picker('.model-picker').hidden
      """)
    check(
      "model.job={}; model.recommended='balanced'; refresh(); el('install-speaker').click(); last('install_models','speaker')"
    )

    view.setFrameSize(NSSize(width: 860, height: 740))
    check(
      """
      refresh(); el('model-details').open=true;
      browse()==='ok' && el('profile-list').querySelectorAll('section').length===1 &&
      !document.querySelector('#profile-list button[aria-label$=" 삭제"]')
      """)
    check(
      """
      picker('.model-option[data-id=light]').click();
      el('profile-list').innerText.includes('이전 모델') && !document.querySelector('#profile-list button[aria-label$=" 삭제"]')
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
      optionIds().join()===model.tiers.join() && selected('advanced') &&
      el('profile-list').innerText.includes('Hy-MT3 7B Q4_K_M')
      """)
    check(
      """
      picker('.model-track').dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight',bubbles:true}));
      selected('maximum') && picker('.model-next').disabled &&
      el('profile-list').innerText.includes('Hy-MT3 7B Q8_0')
      """)
    check(
      """
      standardTiers();
      optionIds().join()===model.tiers.join() && selected('balanced') &&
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
      picker('.model-option.recommended').click();
      optionIds().join()===model.tiers.join() && selected('advanced') &&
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
      const future={...profiles[0], id:'future_v2-3', name:'새 구성', description:'카탈로그 설명', installed:false};
      model.job={};
      model.profiles=[null,{id:'../file'},{id:'speaker'},future,{...future,name:'중복'},...profiles];
      model.tiers=['speaker','../file','missing','future_v2-3','future_v2-3','efficient','balanced','accurate'];
      model.recommended='future_v2-3';
      model.reason='';
      refresh(); el('model-presets').click();
      optionIds().join()==='future_v2-3,efficient,balanced,accurate' &&
      selected('future_v2-3') &&
      picker('.model-slide.selected strong').textContent==='새 구성' &&
      picker('.model-slide.selected .model-copy').textContent==='카탈로그 설명'
      """)
    check("el('install-models').click(); last('install_models','future_v2-3')")
    check("""
      model.profiles=profiles;
      highTiers();
      Object.assign(model,{tiers:['light','balanced','accurate','advanced'], active:'accurate', recommended:'accurate',hy:true,qwen:true});
      Object.assign(model.profiles.find(p=>p.id==='accurate'),{installed:true,suitability:'measured_good'});
      Object.assign(model.profiles.find(p=>p.id==='advanced'),{suitability:'possible_lag',suitability_reason:'지연 주의'});
      refresh();
      const countBeforeComparison=sent.length;
      selected('accurate') && optionIds().join()===model.tiers.join() && !picker('.model-next').disabled
      """)
    check("""
      picker('.model-next').click();
      el('install-models').click();
      selected('advanced') && picker('.model-next').disabled && !!picker('.setup-message.warning') &&
      sent.length===countBeforeComparison && picker('.model-option.recommended').dataset.id==='accurate'
      """)
    check("""
      model.job={}; standardTiers();
      const beforeCustom=sent.length;
      el('model-custom').click();
      el('model-asr').value='qwen17';
      el('model-asr').dispatchEvent(new Event('change'));
      el('model-mt').value='maximum';
      el('model-mt').dispatchEvent(new Event('change'));
      sent.length===beforeCustom && el('model-mt').value==='maximum' &&
      !picker('.download-only').hidden && !picker('.download-only').disabled
      """)
    check("picker('.download-only').click(); last('download_models','maximum')")
    check("""
      model.job={id:'maximum',stage:'error',action:'download',message:'연결 오류'}; refresh();
      picker('.model-other').click();
      el('model-installed').click();
      if (manage('light').getAttribute('aria-expanded')!=='true') manage('light').click();
      command('activate_profile').click();
      last('activate_profile','light')
      """)
    check("""
      model.job={id:'light',stage:'ready',action:'download'};model.active='';model.qwen=model.hy=false;refresh();
      el('models-dialog').open && el('record-label').textContent==='모델 선택'
      """)
    check("""
      model.active='light';model.hy=model.qwen=true;model.job={};
      Object.assign(model.profiles.find(p=>p.id==='light'),{legacy:true,removable:true,removal_bytes:1250000000,removal_affects:['balanced']});
      model.clear_bytes=2800000000;model.clear_token='a'.repeat(64);model.clear_profiles=['light','balanced'];refresh();
      if(!el('models-dialog').open) el('models-button').click();
      el('model-installed').click();
      const initial=sent.length;
      model.speaker=true; model.speaker_profile.removable=true; refresh();
      const speakerAction=el('install-speaker');
      const speakerStatus=el('speaker-installed');
      const speakerTabCheck=['presets','custom','installed','presets','installed'].every(mode=>{
        el('model-'+mode).click();
        if(mode==='installed') return speakerStatus.hidden && !speakerAction.hidden &&
          !!speakerAction.querySelector('svg') && speakerAction.title==='모델 삭제';
        speakerAction.click();
        return !speakerStatus.hidden && speakerAction.hidden && !speakerAction.title &&
          !speakerAction.querySelector('svg') && !el('remove-dialog').open;
      });
      model.speaker=false;refresh();
      speakerTabCheck && !speakerAction.hidden && speakerAction.textContent==='설치' &&
      speakerStatus.hidden && sent.length===initial
      """)
    check("""
      const removeLight=manage('light').parentElement.querySelector('.installed-remove');
      removeLight.click();
      removeLight.title==='모델 삭제' && removeLight.querySelector('svg[aria-hidden=true]') &&
      removeLight.getAttribute('aria-label').includes('삭제') &&
      el('remove-dialog').open && el('remove-space').innerText.includes('1.25 GB') &&
      el('remove-impact').innerText.includes('균형 있게') && sent.length===initial
      """)
    check("""
      el('remove-dialog').close('cancel');el('clear-models').click();
      el('remove-space').innerText.includes('2.8 GB') && sent.length===initial
      """)
    check("""
      el('remove-dialog').close('cancel');
      model.active='balanced'; model.previous='light'; model.recommended='light';
      fullCatalog();
      el('model-custom').click();
      change('model-asr','turbo');
      const paired = () => el('model-mt').value;
      const turbo = 'turbo_hy18q8';
      el('model-asr').options.length===6 && el('model-mt').options.length===5 &&
      paired()===turbo && el('install-models').dataset.id===turbo &&
      el('model-pair').innerText.includes('사용 중') &&
      el('model-mt').selectedOptions[0].text.includes('설치됨') &&
      el('setup-models').innerText.includes('874.19 MB') && sent.length===initial
      """)
    check("""
      change('model-mt','turbo_hy7iq2');
      change('model-asr','wsmall');
      const keptActive=paired()==='wsmall_hy18q8';
      model.active=''; model.recommended='balanced'; model.previous='';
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
    check("""
      el('model-installed').click();
      !el('browse-models').hidden && el('installed-profiles').childElementCount===0 &&
      el('clear-models').hidden && el('model-details').hidden
      """)
    check("""
      model.active='balanced'; fullCatalog(['qwen06','hy18q4','hy18q8','turbo']);
      const p = id => model.profiles.find(p=>p.id===id);
      Object.assign(p(turbo), {final_ms:310, asr_ratio:0.5, first_ms:1823});
      refresh();
      manage(turbo).click();
      const rows = [...el('installed-profiles').querySelectorAll('[data-id]')];
      rows[0].dataset.id===turbo && rows[1].dataset.id==='balanced' &&
      manage('light').innerText.includes('미측정') && manage(turbo).innerText.includes('2.00배') &&
      manage(turbo).innerText.includes('310 ms') && el('installed-profiles').innerText.includes('1823 ms') &&
      el('installed-total').innerText.includes((model.unique_bytes/1e9).toFixed(2)) &&
      el('installed-profiles').querySelectorAll('section').length===1 && sent.length===initial
      """)
    check("""
      command('benchmark_models').click();
      last('benchmark_models',turbo) && model.active==='balanced'
      """)
    check("""
      refresh(); command('verify_models').click(); last('verify_models',turbo)
      """)
    check("""
      refresh(); el('reveal-models').click(); last('reveal_models')
      """)
    check("""
      // Flush the close handler synchronously while the in-process WebView is inside the test driver.
      const confirmRemove = () => {
        el('remove-dialog').close('remove');
        el('remove-dialog').dispatchEvent(new Event('close'));
        el('remove-dialog').returnValue='';
      };
      const beforeRemove=sent.length;
      command('remove_profile').click(); p(turbo).removal_bytes++; refresh(); confirmRemove();
      const staleRejected=sent.length===beforeRemove;
      command('remove_profile').click(); confirmRemove();
      staleRejected && last('remove_profile',turbo) && sent.length===beforeRemove+1
      """)
    check("""
      refresh(); manage('balanced').click(); command('remove_profile').click(); confirmRemove();
      last('remove_current_profile','balanced')
      """)
    check("""
      refresh(); el('clear-models').click(); model.clear_token='b'.repeat(64);refresh();confirmRemove();
      const staleClearRejected=last('remove_current_profile','balanced');
      el('clear-models').click();confirmRemove();
      staleClearRejected && last('clear_models') && sent.at(-1).token===model.clear_token
      """)
    check("""
      model.active=turbo; el('models-dialog').close(); refresh(); el('models-button').click();
      !el('model-customize').hidden && paired()===turbo && el('install-models').hidden &&
      el('use-asr-terms').disabled && !el('term-fields').disabled && !el('add-term').disabled
      """)
    check("""
      el('model-presets').click();
      optionIds().join()===model.tiers.join() && !optionIds().includes(turbo) &&
      el('profile-list').querySelectorAll('section').length===1
      """)
    check("""
      el('models-dialog').close(); model.active='balanced'; fullCatalog();
      el('settings-button').click(); model.custom_folder=true; model.model_folder='New SSD'; refresh();
      el('choose-model-folder').click();
      last('choose_model_folder') && el('model-folder').innerText.includes('New SSD') &&
      !el('restore-model-folder').hidden && !el('use-asr-terms').disabled
      """)
    check("""
      el('restore-model-folder').click(); model.job={action:'move',stage:'moving',message:'복사 중'}; refresh();
      last('restore_model_folder') && el('restore-model-folder').disabled &&
      el('choose-model-folder').disabled && el('folder-status').innerText.includes('복사 중')
      """)
    check("""
      model.job={action:'move',stage:'error',message:'폴더 오류'}; refresh();
      el('folder-status').innerText.includes('폴더 오류') && !el('choose-model-folder').disabled
      """)
    check("""
      el('settings-dialog').close(); model.job={}; refresh('live'); el('models-button').click();
      el('model-custom').click(); change('model-asr','turbo');
      const beforeDownload=sent.length;
      el('install-models').click(); el('install-speaker').click(); el('analyze-device').click();
      picker('.download-only').click();
      el('models-dialog').open && el('choose-model-folder').disabled && el('restore-model-folder').disabled &&
      sent.length===beforeDownload+1 && last('download_models',turbo)
      """)
    check("""
      model.job={id:turbo, action:'download',stage:'downloading',total:1024,received:512,message:'번역 중 다운로드'};
      refresh('live');el('install-models').click();
      last('pause_install',turbo) && picker('.setup-message').innerText.includes('번역 중 다운로드')
      """)
    check("""
      model.job.stage='paused';model.job.message='자동 정지';refresh('live');el('install-models').click();
      last('resume_install',turbo) && picker('.setup-message').innerText.includes('자동 정지')
      """)
    check("""
      refresh('live'); picker('.setup-cancel').click(); last('cancel_install',turbo)
      """)
    check("""
      model.job.action='install'; refresh('live');
      el('install-models').disabled && picker('.setup-cancel').disabled
      """)
    print("Model setup checks passed")
    exit(0)
  }
}
// Hosted macOS runners can throttle background WebKit processes during the layout matrix.
let timeout: TimeInterval = ProcessInfo.processInfo.environment["GITHUB_ACTIONS"] == "true" ? 180 : 35
DispatchQueue.main.asyncAfter(deadline: .now() + timeout) {
  print("WebKit timeout")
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
