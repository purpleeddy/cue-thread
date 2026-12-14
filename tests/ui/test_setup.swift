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
let mock = """
  window.sent = [];
  window.webkit = { messageHandlers: { cue: { postMessage: payload => sent.push(payload) } } };
  const profiles = [
    ['light', '가볍게', '0.6B', 'Q4_K_M'], ['balanced', '균형 있게', '0.6B', 'Q8_0'],
    ['accurate', '정확도 우선', '1.7B', 'Q8_0'], ['efficient', '인식 강화', '1.7B', 'Q4_K_M']
  ].map(([id, name, asr, quant], i) => ({
    id, name, asr: 'Qwen3-ASR ' + asr + ' 8-bit', translation: 'Hy-MT3 1.8B ' + quant,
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
  window.picker = (area, selector) => el('setup-'+area).querySelector(selector);
  window.selected = (area, id) => picker(area,'.model-slide.selected')?.dataset.id === id;
  window.optionIds = area => [...el('setup-'+area).querySelectorAll('.model-option')].map(o=>o.dataset.id);
  window.highTiers = () => {
    if (!model.profiles.some(p=>p.id==='advanced')) {
      const large = {asr:'Qwen3-ASR 1.7B 8-bit', available:true, installed:false, suitability:'estimated_good'};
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
  window.browse = area => {
    const get = selector => picker(area, selector);
    const click = selector => get(selector).click();
    const count = sent.length, active = model.active;
    if (optionIds(area).join() !== 'light,balanced,efficient,accurate') return 'option order';
    if (!selected(area,'balanced')) return 'initial recommendation';
    click('.model-option[data-id=light]');
    if (!selected(area,'light')) return 'left neighbor';
    click('.model-next');
    if (!selected(area,'balanced')) return 'next';
    click('.model-option[data-id=efficient]');
    if (!selected(area,'efficient')) return 'right neighbor';
    click('.model-prev');
    if (!selected(area,'balanced')) return 'previous';
    click('.model-option[data-id=accurate]');
    refresh();
    if (!selected(area,'accurate')) return 'option selection lost on refresh';
    const key = key => get('.model-track').dispatchEvent(new KeyboardEvent('keydown',{key,bubbles:true,cancelable:true}));
    get('.model-track').focus({preventScroll:true});
    key('ArrowLeft');
    if (!selected(area,'efficient')) return 'left key';
    key('ArrowRight');
    if (!selected(area,'accurate')) return 'right key';
    click('.model-option.recommended');
    if (!selected(area,'balanced')) return 'return to recommendation';
    if (sent.length!==count || model.active!==active) return 'browsing changed active model or sent a command';
    return 'ok';
  };
  window.last = (type, id) => sent.at(-1).type === type && sent.at(-1).id === id;
  """
let html = try source("index.html")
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
      "high-inline",
      """
          highTiers();
          model.device='Apple M4 Max · CPU 16코어 · 메모리 64GB · 약 18.0GB 사용 가능 · GPU Apple M4 Max';
          model.tiers=['light','accurate','advanced','maximum'];
          model.profiles.find(p=>p.id==='accurate').suitability='estimated_good';
          Object.assign(model.profiles.find(p=>p.id==='maximum'),{
            suitability:'possible_lag',suitability_reason:'큰 번역 모델을 사용하면 자막이 밀릴 수 있습니다.'});
          model.reason='예상 추천 · 큰 번역 모델을 쓸 수 있어요. 자막 속도를 위해 메모리 부담을 낮췄어요.';
          refresh()
      """, "#install-recommended, #model-info, #library-back"
    ),
    (
      "high-settings",
      """
          el('settings-button').click(); el('settings-dialog').scrollTop=0;
          picker('settings','.model-next').click()
      """, "#close-settings, #analyze-device, #install-models"
    ),
    (
      "setup", "el('settings-dialog').close(); standardTiers()",
      "#setup-inline .install-button, #model-info, #library-back"
    ),
    (
      "alternative", "picker('inline','.model-option[data-id=accurate]').click()",
      "#install-recommended, #setup-inline .model-option.recommended, #model-info"
    ),
    (
      "details", "el('model-info').click()",
      "#close-settings, #model-details summary, #profile-list section"
    ),
    (
      "download",
      """
          el('settings-dialog').close(); el('model-details').open=false;
          picker('inline','.model-option.recommended').click();
          el('install-recommended').click();
          if (!last('install_models','balanced')) return 'expected balanced installation';
          sent.pop();
          model.job={id:'balanced',stage:'downloading',received:1340000000,total:2919299682,speed:25000000,eta:63};
          refresh()
      """, "#setup-inline progress, #install-recommended, #setup-inline .setup-cancel"
    ),
    (
      "paused", "model.job.stage='paused'; refresh()",
      "#install-recommended, #setup-inline .setup-cancel"
    ),
    (
      "error",
      """
          model.job={id:'balanced',stage:'error',action:'install',message:'네트워크 연결이 끊어졌습니다. 인터넷 연결을 확인하고 다시 시도하세요.'};
          refresh()
      """, "#install-recommended, #setup-inline .setup-cancel"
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
      "settings", "el('settings-button').click(); el('settings-dialog').scrollTop=0",
      "#close-settings, #analyze-device"
    ),
    (
      "profiles",
      """
          picker('settings','.model-option[data-id=light]').click();
          el('model-details').open=true; el('model-details').scrollIntoView({block:'start'})
      """, "#close-settings, #model-details summary, #profile-list section"
    ),
    (
      "speaker", "el('install-speaker').scrollIntoView({block:'center'})",
      "#close-settings, #install-speaker"
    ),
    (
      "language",
      """
          cueReceive({phase:'idle', models:model, language:{bilingual:true,forced:false}});
          el('speech-language').scrollIntoView({block:'center'})
      """, "#close-settings, #speech-language, #language-help"
    ),
    (
      "permissions", "el('settings-dialog').scrollTop=el('settings-dialog').scrollHeight",
      "#close-settings, #theme, #open-permissions, #refresh-status"
    ),
    (
      "live",
      """
          picker('settings','.model-option.recommended').click();
          el('settings-dialog').close(); el('model-details').open=false;
          cueReceive({phase:'live', models:model, captions:[{id:'sample', english:'Good morning, everyone.', korean:'여러분, 좋은 아침입니다.', status:'final'}]})
      """, "#record-button, #system-input, #microphone-input, #cancel-to-home"
    ),
  ]
  let selections = [
    "high-inline-dark-520", "high-settings-light-520", "setup-dark-520", "alternative-light-520",
    "settings-light-520", "download-light-680", "settings-dark-860", "profiles-light-980",
    "error-dark-520",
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
            const dialog=el('settings-dialog');
            const screen='\(screen)';
            if (['setup','settings','alternative','high-inline','high-settings'].includes(screen)) {
              const area=screen.endsWith('settings') ? 'settings' : 'inline';
              if (screen.startsWith('high-')) {
                const id=area==='inline' ? 'advanced' : 'maximum';
                if (optionIds(area).join()!==model.tiers.join() || !selected(area,id) ||
                    picker(area,'.model-slide.selected strong').innerText!==model.profiles.find(p=>p.id===id).name)
                  return 'wrong 7B model';
              } else if (screen!=='alternative') {
                const result=browse(area);
                if (result!=='ok') return result;
              } else if (!selected(area,'accurate')) return 'alternative';
              const track=picker(area,'.model-track').getBoundingClientRect();
              const card=picker(area,'.model-slide.selected').getBoundingClientRect();
              if (!card.width || !card.height || card.left<0 || card.right>innerWidth || card.top<0 || card.bottom>innerHeight ||
                  Math.abs(card.left+card.right-track.left-track.right)>2) return 'selected card '+JSON.stringify(card);
              const options=[...el('setup-'+area).querySelectorAll('.model-option')];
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
              const highlight=picker(area,'.model-highlight').getBoundingClientRect();
              // Legacy WebView rounds the transform's reference width to whole CSS pixels per step.
              const tolerance=Math.max(1,options.indexOf(chosen)*0.5);
              if(!chosen || Math.abs(chosen.getBoundingClientRect().left-highlight.left)>tolerance ||
                 chosen.dataset.id!==picker(area,'.model-slide.selected').dataset.id)
                return 'selection mismatch';
            }
            if (screen==='details' && (!dialog.open || !selected('settings','accurate') || !el('model-details').open))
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
      refresh();
      document.dispatchEvent(new KeyboardEvent('keydown', {key:'Enter',metaKey:true}));
      sent.length === 1 && last('ready') && el('session-controls').hidden &&
      el('setup-inline').innerText.includes('2.92 GB') && el('setup-inline').innerText.includes('2.99 GB') &&
      browse('inline')==='ok'
      """, "initial")
    check(
      """
      const track = picker('inline','.model-track');
      const pointer = (type,x) => track.dispatchEvent(new PointerEvent(type,{pointerId:1,button:0,clientX:x}));
      pointer('pointerdown',160); pointer('pointermove',90); pointer('pointerup',90);
      selected('inline','efficient') && sent.length===1
      """)
    check(
      """
      for(let i=0;i<3;i++) track.dispatchEvent(new WheelEvent('wheel',{deltaX:-50,cancelable:true}));
      selected('inline','balanced') && sent.length===1
      """)
    check(
      """
      picker('inline','.model-option[data-id=accurate]').click();
      el('install-recommended').click();
      sent.length===1 && selected('inline','accurate') && !!picker('inline','.setup-message.warning')?.innerText
      """, "lag-warning")
    check("el('install-recommended').click(); sent.length===2 && last('install_models','accurate')")
    check(
      "refresh(); picker('inline','.model-option.recommended').click(); selected('inline','balanced')"
    )
    check(
      "el('install-recommended').click(); el('install-recommended').click(); sent.length === 3 && last('install_models','balanced')"
    )
    check(
      """
      model.job = {id:'balanced', stage:'downloading', received:1340000000, total:2919299682, speed:25000000, eta:63};
      refresh(); document.querySelector('#setup-inline progress').value === 1340000000
      """, "download")
    check("el('install-recommended').click(); last('pause_install','balanced')")
    check(
      "model.job.stage='paused'; refresh(); el('install-recommended').click(); last('resume_install','balanced')"
    )
    check(
      "model.job.stage='downloading'; refresh(); document.querySelector('#setup-inline .setup-cancel').click(); last('cancel_install','balanced')"
    )
    check(
      "model.job.stage='verifying'; refresh(); el('install-recommended').hidden && document.querySelector('#setup-inline .setup-cancel').hidden"
    )
    check(
      "model.job.stage='error'; model.job.message='연결 오류'; refresh(); el('setup-inline').innerText.includes('연결 오류')"
    )
    check(
      """
      const retry = (action, installed, type) => {
        model.job.action = action;
        model.profiles[1].installed = installed;
        refresh();
        const button = el('install-recommended');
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
      el('install-recommended').disabled && el('setup-inline').innerText.includes('Metal 장치 없음')
      """)
    check("model.profiles=[]; refresh(); el('install-recommended').click(); last('analyze_device')")
    check(
      "model.profiles=profiles; model.free_bytes=1; refresh(); el('install-recommended').disabled && el('setup-inline').innerText.includes('공간 부족')"
    )
    check(
      """
      model.free_bytes=48300000000; model.recommended='balanced'; model.active='balanced'; model.hy=model.qwen=model.profiles[1].installed=true;
      model.previous='light'; model.profiles[0].installed=true; refresh();
      el('setup-inline').hidden && !el('session-controls').hidden && !sent.some(p=>p.type==='start')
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
      model.job={stage:'ready', id:'accurate', message:'기존 구성을 유지했습니다.'};
      refresh();
      selected('settings','balanced') && picker('settings','.setup-message').innerText.includes('기존 구성을 유지했습니다.')
      """)
    check(
      """
      model.job={}; model.recommended='light'; refresh();
      selected('settings','light') && picker('settings','.model-prev').disabled
      """)
    check(
      """
      model.recommended='accurate'; refresh();
      selected('settings','accurate') && picker('settings','.model-next').disabled &&
      picker('settings','.model-announcement').textContent.includes(model.profiles[2].suitability_reason)
      """)
    check(
      """
      picker('settings','.model-option[data-id=efficient]').click();
      model.job={stage:'error',id:'balanced',action:'verify',message:'검증 오류'}; refresh();
      picker('settings','.setup-message').innerText.includes('검증 오류') && picker('settings','.model-picker').hidden
      """)
    check(
      """
      picker('settings','.model-other').click();
      selected('settings','accurate') && !picker('settings','.model-picker').hidden
      """)
    check(
      "model.job={}; model.recommended='balanced'; refresh(); el('install-speaker').click(); last('install_models','speaker')"
    )

    view.setFrameSize(NSSize(width: 860, height: 740))
    check(
      """
      refresh(); el('model-details').open=true;
      browse('settings')==='ok' && el('profile-list').querySelectorAll('section').length===1 &&
      !document.querySelector('#profile-list button[aria-label$=" 삭제"]')
      """)
    check(
      """
      picker('settings','.model-option[data-id=light]').click();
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
      const beforeBrowse=sent.length;
      highTiers();
      optionIds('settings').join()===model.tiers.join() && selected('settings','advanced') &&
      el('profile-list').innerText.includes('Hy-MT3 7B Q4_K_M')
      """)
    check(
      """
      picker('settings','.model-track').dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight',bubbles:true}));
      selected('settings','maximum') && picker('settings','.model-next').disabled &&
      el('profile-list').innerText.includes('Hy-MT3 7B Q8_0')
      """)
    check(
      """
      standardTiers();
      optionIds('settings').join()===model.tiers.join() && selected('settings','balanced') &&
      !el('profile-list').querySelector('button[data-id=maximum]')
      """)
    check(
      """
      highTiers();
      const manage = id => el('profile-list').querySelector('button[data-id='+id+']');
      manage('light').click();
      selected('settings','light') && optionIds('settings').length===4 &&
      picker('settings','.model-option.recommended').dataset.id==='advanced' &&
      el('install-models').dataset.id==='light' && !el('profile-list').querySelector('button[aria-label$=" 삭제"]')
      """)
    check(
      """
      picker('settings','.model-option.recommended').click();
      optionIds('settings').join()===model.tiers.join() && !!manage('balanced') && sent.length===beforeBrowse
      """)
    check(
      "manage('light').click(); el('install-models').click(); last('activate_profile','light') && sent.length===beforeBrowse+1"
    )
    check(
      """
      model.job={id:'maximum',stage:'paused',received:123000000,total:10100000000};
      standardTiers();
      picker('settings','.setup-title').innerText.includes('최고 사양') && el('install-models').dataset.id==='maximum'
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
      refresh();
      optionIds('settings').join()==='future_v2-3,efficient,balanced,accurate' &&
      selected('settings','future_v2-3') &&
      picker('settings','.model-slide.selected strong').textContent==='새 구성' &&
      picker('settings','.model-slide.selected .model-copy').textContent==='카탈로그 설명'
      """)
    check("el('install-models').click(); last('install_models','future_v2-3')")
    print("Model setup checks passed")
    exit(0)
  }
}
DispatchQueue.main.asyncAfter(deadline: .now() + 35) {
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
