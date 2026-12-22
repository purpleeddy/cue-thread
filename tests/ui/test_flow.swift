// xcrun swift tests/ui/test_flow.swift [snapshot-directory]
// Synthetic session snapshots only. The page has no native message handler.
import Cocoa
import WebKit

let application = NSApplication.shared
var currentCase = "loading"
let output = CommandLine.arguments.dropFirst().first.map { URL(fileURLWithPath: $0) }
if let output {
  try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
}
func source(_ name: String) throws -> String {
  try String(contentsOfFile: "ui/" + name, encoding: .utf8)
}
let mock = """
  window.sent = [];
  window.webkit = { messageHandlers: { cue: { postMessage: payload => sent.push(payload) } } };
  const nativeMedia = window.matchMedia.bind(window);
  window.motion = Object.assign(new EventTarget(), { matches: false });
  window.matchMedia = query => query.includes('prefers-reduced-motion') ? motion : nativeMedia(query);
  window.el = id => document.getElementById(id);
  window.sessions = ['제품 디자인 리뷰', 'Weekly team sync', '파트너 미팅 · 하반기 캠페인 일정 및 신규 랜딩 페이지 디자인 검토', '고객 인터뷰', '기술 세미나', '프로젝트 킥오프', '주간 회고'].map((title, i) => ({
    id:'session-'+i, title, created_at_ms:new Date(2026,11,11-Math.floor(i/2),i%2?10:16,25).getTime(),
    elapsed_ms:i ? 566000*i+42000 : 39000, caption_count:i ? 98*i : 5
  }));
  // One session kept its recording and one still has the title the app wrote itself.
  sessions[1].audio_bytes = 6130000;
  sessions[6].title = '2026-12-08 16:25 번역';
  // Inputs heard and the speakers heard most, as the library derives them from captions.
  const face = (avatar, i) => ({id:'p'+avatar, name:'화자 '+(i+1), avatar, color:i});
  Object.assign(sessions[0], {sources:['system']});
  Object.assign(sessions[1], {sources:['system','microphone'], speakers:[3,7,1].map(face), speaker_count:5});
  Object.assign(sessions[2], {sources:['microphone'], speakers:[4].map(face), speaker_count:1});
  window.captions = [
    ['Can everyone see my screen?', '제 화면이 다들 보이시나요?'],
    ['Yes, we can see it.', '네, 잘 보여요.'],
    ['Let’s start with the new homepage. We moved the search field above the list so it’s easier to find.', '새 홈페이지부터 살펴볼게요. 검색창을 쉽게 찾을 수 있도록 목록 위로 옮겼습니다.'],
    ['Could we try this on a smaller screen, too?', '작은 화면에서도 확인해 볼 수 있을까요?'],
    ['Sure. Here’s the mobile version.', '그럼요. 이게 모바일 버전입니다.']
  ].map(([english,korean],i)=>({
    id:'caption-'+i, english, korean, status:'final', at_ms:[1000,5000,11000,26000,34000][i],
    source:i%2?'microphone':'system', speaker:{id:'s'+i%2,name:'화자 '+(i%2+1),avatar:i%2,color:i%2}
  }));
  window.audio = { supported:true, enabled:false, mask:3, bytes:120000, included:true, duration_ms:39000 };
  window.recorded = {...sessions[0],audio_bytes:audio.bytes};
  window.permissionError = (mic) => cueReceive({
    phase:'live', models:{hy:true,qwen:true}, captions,
    action:mic?'microphone_permissions':'permissions',
    notice_message:mic?'시스템 설정의 ‘개인정보 보호 및 보안 → 마이크’에서 CueThread를 허용하세요.':'출력 장치와 시스템 설정의 ‘화면 및 시스템 오디오 녹음’에서 CueThread의 오디오 접근을 확인하세요.',
    inputs:{system:{enabled:mic,state:mic?'active':'error'},microphone:{enabled:false,state:mic?'error':'off'}}
  });
  window.showFlow = (phase, library={}, status='', mic=true) => cueReceive({
    phase, library, status, language:{bilingual:false},
    models:{active:'balanced',hy:true,qwen:true,profiles:[{id:'balanced',name:'균형 있게',installed:true,qwen:'qwen06',hy:'hy18q8',asr:'Qwen3-ASR 0.6B 8-bit'}]},
    translations:{items:[{id:'local:hy18q8',name:'Hy-MT3 1.8B Q8_0',provider:'local',preset:'균형 있게'}],
      local:'local:hy18q8',local_profile:'balanced',selected:'local:hy18q8'},
    ptt:{mode:mic?'always':'off',key:'AltRight',session:0},
    inputs:{system:{enabled:true,signal:'speech'},microphone:{enabled:mic,signal:'quiet'}},
    elapsed_ms:phase==='idle'?0:39000, captions:phase==='idle'?[]:captions
  });
  window.checkPalette = theme => {
    const errors=[], luminance=new Map(), greenMinusBlue={};
    // Let WebKit resolve light-dark() and convert each CSS color to sRGB.
    const swatch=document.createElement('canvas');
    swatch.width=swatch.height=1;
    swatch.hidden=true;
    document.body.append(swatch);
    const ctx=swatch.getContext('2d');
    const linear=c=>c<=0.04045 ? c/12.92 : ((c+0.055)/1.055)**2.4;
    const light=role=>{
      if (!luminance.has(role)) {
        swatch.style.backgroundColor='var(--'+role+')';
        ctx.fillStyle=getComputedStyle(swatch).backgroundColor;
        ctx.clearRect(0,0,1,1);
        ctx.fillRect(0,0,1,1);
        const [r,g,b,a]=ctx.getImageData(0,0,1,1).data;
        if (a!==255) errors.push('missing or translucent '+role);
        greenMinusBlue[role]=g-b;
        luminance.set(role,0.2126*linear(r/255)+0.7152*linear(g/255)+0.0722*linear(b/255));
      }
      return luminance.get(role);
    };
    const check=(text,background,min=4.5)=>{
      const a=light(text), b=light(background);
      const ratio=(Math.max(a,b)+0.05)/(Math.min(a,b)+0.05);
      if (ratio<min) errors.push(text+' on '+background+' '+ratio.toFixed(2)+' < '+min);
    };
    const dark=theme!=='light';
    if (el('theme').value!==theme || document.documentElement.dataset.theme!==theme ||
        dark!==(light('surface-canvas')<light('text-primary'))) errors.push('theme switch');
    if (dark!==(light('action-fill')>light('action-text'))) errors.push('primary action inversion');
    const colors=['accent','brand','status-live','status-success','status-warning','status-error'];
    for (const role of ['text-primary','text-secondary','text-tertiary',...colors]) {
      check(role,'surface-canvas');
      check(role,'surface-panel');
    }
    for (const role of colors) check(role,role+'-soft');
    check('text-time','surface-canvas');
    check('status-success','accent-soft');
    if (greenMinusBlue['status-success']<=greenMinusBlue['status-live']) errors.push('success should be greener than live');
    for (let i=0;i<8;i++) check('speaker-'+i,'surface-canvas');
    for (const fill of ['action-fill','action-hover']) check('action-text',fill);
    for (const fill of ['status-stop','status-stop-hover']) check('status-stop-text',fill);
    for (const track of ['switch-track','accent']) check('switch-thumb',track,3);
    check('focus-ring','surface-panel',3);
    swatch.remove();
    return errors.join(', ') || 'ok';
  };
  """
let html = try source("index.html")
  .replacingOccurrences(of: "<!--__CUE_VERSION__-->", with: "1.2.3")
  .replacingOccurrences(of: "/*__CUE_TOKENS__*/", with: source("tokens.css"))
  .replacingOccurrences(
    of: "/*__CUE_STYLE__*/",
    with: source("controls.css") + "\n" + source("welcome.css") + "\n" + source("caption-render.css") + "\n" + source("style.css")
      + "\n*, *::before, *::after { transition: none !important; animation: none !important; }"
  )
  .replacingOccurrences(of: "<!--__CUE_SPEAKER_AVATARS__-->", with: source("speaker-avatars.svg"))
  .replacingOccurrences(
    of: "/*__CUE_SCRIPT__*/",
    with: mock + "\n" + source("locale.js") + "\n" + source("shortcuts.js") + "\n"
      + source("caption-models.js") + "\n"
      + source("translation-picker.js") + "\n"
      + source("welcome.js") + "\n" + source("caption-render.js") + "\n" + source("app.js"))

@MainActor
final class FlowTest: NSObject, WKNavigationDelegate {
  let view: WKWebView = {
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    // The layout matrix runs offscreen. Keep JavaScript and layout active between evaluations.
    if #available(macOS 14.0, *) { config.preferences.inactiveSchedulingPolicy = .none }
    return WKWebView(frame: NSRect(x: 0, y: 0, width: 520, height: 560), configuration: config)
  }()
  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    Task {
      do { try await inspect() } catch {
        print(error)
        exit(1)
      }
    }
  }
  func inspect() async throws {
    let screens = [
      ("empty", "showFlow('idle',{show:true})", "#first-session"),
      (
        "home", "showFlow('idle',{show:true,sessions})",
        "#new-session,#library-search,.library-row,.library-trash"
      ),
      (
        "search",
        "el('library-search').value='디자인'; el('library-search').dispatchEvent(new Event('input'))",
        "#library-search,.library-row"
      ),
      (
        "no-results",
        "el('library-search').value='워크숍'; el('library-search').dispatchEvent(new Event('input'))",
        "#clear-library-search"
      ),
      (
        "idle", "el('clear-library-search').click(); showFlow('idle')",
        "#library-back,#record-button,#system-input,#microphone-input"
      ),
      (
        "lid-closed",
        """
          cueMicrophoneAccess('authorized',true);
          if (el('mic-lid-notice').hidden || el('microphone-input').disabled ||
            el('system-input').disabled || el('record-button').disabled) return 'closed lid controls';
        """, "#mic-lid-notice,#microphone-input,#record-button"
      ),
      (
        "route",
        """
          cueMicrophoneAccess('authorized',false);
          if (!el('mic-lid-notice').hidden) return 'open lid or external input';
          el('language-route').click()
        """,
        "#language-route,#language-menu,[data-mode=en],[data-mode=auto]"
      ),
      (
        "live", "el('language-route').click(); showFlow('live',{},'영어를 듣고 한국어로 번역하고 있어요.')",
        "#record-button,#system-input,#microphone-input,#transcript-scroll"
      ),
      (
        "grouped",
        """
          const group = captions.map(c => ({...c}));
          group[1].speaker=group[0].speaker;
          group[1].source=group[0].source;
          group[2].speaker=null;
          cueReceive({phase:'live', elapsed_ms:39000, language:{bilingual:true}, models:{hy:true,qwen:true}, captions:group,
            inputs:{system:{enabled:true,signal:'speech'},microphone:{enabled:true,signal:'quiet'}}});
          for (const peak of [120,850,2400,530,2100,660,90]) cueReceive({meter:'system',peak});
          const list=el('caption-list');
          if (!list.classList.contains('tracking') || !list.children[1].classList.contains('continued') ||
            list.children[2].classList.contains('continued') || !el('listening-hint').hidden ||
            !el('system-input').querySelector('.input-meter.moving') ||
            el('microphone-input').querySelector('.input-meter.moving')) return 'grouping or meter';
        """, "#system-input,#microphone-input,#record-button,#language-route"
      ),
      (
        "system-error", "permissionError(false)",
        "#retry-input,#recovery-button,#system-input,#record-button"
      ),
      (
        "mic-denied", "cueMicrophoneAccess('denied'); permissionError(true)",
        "#recovery-button,#system-input,#microphone-input"
      ),
      (
        "mic-allowed", "cueMicrophoneAccess('authorized')",
        "#retry-input,#system-input,#microphone-input"
      ),
      (
        "access", "el('settings-button').click(); el('settings-dialog').scrollTop=9999",
        "#system-access,#mic-access,#open-permissions,#open-microphone-permissions"
      ),
      (
        "review", "el('close-settings').click(); showFlow('stopped',{can_save:true})",
        "#session-title,#save-session,#discard-review,#transcript-scroll"
      ),
      ("discard", "el('discard-review').click()", "#keep-draft,#confirm-discard"),
      (
        "archive", "el('keep-draft').click(); showFlow('stopped',{selected:sessions[0]})",
        "#archive-title,#library-back,#reveal-session,#trash-session,#transcript-scroll"
      ),
      ("trash", "el('trash-session').click()", "#keep-session,#confirm-trash"),
      (
        "record-option", "el('keep-session').click(); showFlow('idle',{audio:{supported:true}})",
        "#enable-audio,#record-button"
      ),
      (
        "record-system",
        """
          showFlow('idle',{audio:{supported:true,enabled:true}},'',false);
          if (!el('enable-audio').checked || !el('audio-detail').textContent.includes('시스템 소리') ||
              el('audio-detail').textContent.includes('마이크') || el('microphone-input').getAttribute('aria-pressed')!=='false')
            return 'system-only recording selection';
        """,
        "#enable-audio,#system-input,#microphone-input,#microphone-options,#models-button,#record-button"
      ),
      (
        "recording", "showFlow('live',{audio:{supported:true,enabled:true,mask:3}})",
        "#audio-elapsed,#stop-audio,#record-button,#transcript-scroll"
      ),
      (
        "preview", "showFlow('stopped',{can_save:true,audio})",
        "#include-audio,#save-session,#play-audio,#rewind-audio,#forward-audio,#seek-audio,#audio-mode,#audio-speed,#audio-source,#follow-audio,#transcript-scroll"
      ),
      (
        "playback",
        "showFlow('stopped',{selected:recorded,audio:{...audio,playing:true,position_ms:1800}})",
        "#trash-audio,#trash-session,#play-audio,#rewind-audio,#forward-audio,#seek-audio,#audio-mode,#audio-speed,#audio-source,#follow-audio,button.caption-seek,.playing,.playing .caption-text[role=button],#transcript-scroll"
      ),
      (
        "playback-follow",
        "showFlow('stopped',{selected:recorded,audio:{...audio,playing:true,position_ms:18000}})",
        "#play-audio,#rewind-audio,#forward-audio,#seek-audio,.playing button.caption-seek,.playing .caption-text[role=button]"
      ),
      (
        "speakers",
        """
          const voice={...captions[0].speaker,name:'반짝이는 부엉이'};
          const rows=captions.map((c,i)=>({...c,at_ms:3600000+c.at_ms}));
          rows[0].speaker=rows[1].speaker=voice;
          rows[1].source=rows[0].source;
          rows[2].speaker={...captions[1].speaker,name:'긴 이름으로 참여한 화자 '.repeat(8)};
          rows[3].speaker=null;
          const render=(playing=false)=>cueReceive({phase:'stopped',captions:rows,library:{
            selected:{...recorded,elapsed_ms:3639000},
            audio:{...audio,duration_ms:3639000,playing,position_ms:playing?rows[1].at_ms:0}}});
          render();
          el('transcript-scroll').scrollTop=0;
          const articles=[...el('caption-list').children];
          const left=articles[0].querySelector('.caption-text').getBoundingClientRect().left;
          const progressive=matchMedia('(hover: hover) and (pointer: fine) and (not (any-pointer: coarse)) and (prefers-contrast: no-preference)').matches;
          const visible=row=>row.querySelector('.caption-time').checkVisibility({opacityProperty:true,visibilityProperty:true});
          for (const [i,row] of articles.entries()) {
            if (row.querySelector('.caption-play') || row.querySelectorAll('button.caption-seek:enabled').length!==1 ||
                row.querySelector('.caption-seek').tabIndex!==0 || visible(row)!==(i!==1 || !progressive))
              return 'timestamp visibility or controls '+i;
            const rect=selector=>row.querySelector(selector).getBoundingClientRect();
            const avatar=rect('.speaker-avatar'), name=rect('.speaker-name'), time=rect('.caption-seek');
            const line=rect('.caption-text'), expected=i!==1 && i!==3;
            if (Boolean(avatar.width)!==expected || Boolean(name.width)!==expected ||
                row.classList.contains('continued')!==(i===1)) return 'speaker visibility '+i;
            if (expected && (avatar.width<28 || avatar.width>36 || avatar.bottom>time.top ||
                avatar.right>=line.left || name.right>=rect('.caption-source').left)) return 'speaker geometry '+i;
            const firstLine=parseFloat(getComputedStyle(row.querySelector('.caption-text')).lineHeight);
            if (line.left!==left || time.right>=left || time.height<24 || time.left<rect('.caption-meta').left-1 ||
                Math.abs(time.top+time.height/2-line.top-firstLine/2)>2) return 'timestamp alignment '+i;
          }
          const longName=articles[2].querySelector('.speaker-name');
          if (longName.title!==rows[2].speaker.name || longName.scrollWidth<=longName.clientWidth)
            return 'truncated speaker name';
          render(true);
          if (!articles[1].matches('.continued.playing') || !visible(articles[1])) return 'hidden playing time';
          render();
          if (visible(articles[1])===progressive || el('caption-list').querySelector('.caption-play'))
            return 'paused continuation controls';
          el('transcript-scroll').scrollTop=0;
        """, ".speaker-name,.speaker-avatar,.caption-seek,.caption-text,#play-audio"
      ),
      (
        "speaker-locale",
        """
          const rows = ['아늑한 잎새','김정수','맑은 블루베리'].map((name,i)=>({
            ...captions[i],speaker:{id:String(i+1),avatar:0,name,color:i}
          }));
          const check = (locale,system_language,target,expected,archive=false)=>{
            cueReceive({phase:archive?'stopped':'live',models:{hy:true,qwen:true},captions:rows,
              library:archive?{selected:recorded}:{},
              language:{locale,system_language,target,supported:true,recognition:'auto',show_original:true}});
            const names = [...el('caption-list').querySelectorAll('.speaker-name')];
            const first = names[0];
            return first.textContent===expected && first.title===expected &&
              first.getAttribute('aria-label')===(expected==='Cozy Leaf'?'Speaker ':'화자 ')+expected &&
              first.closest('article').getAttribute('aria-label').includes(first.getAttribute('aria-label')) &&
              names[1].textContent==='김정수' && names[2].textContent==='맑은 블루베리';
          };
          if (!check('system','en','ko','Cozy Leaf') || !check('ko','en','en','아늑한 잎새') ||
              !check('en','ko','en','Cozy Leaf') || !check('system','ko','en','아늑한 잎새',true) ||
              !check('en','ko','ko','Cozy Leaf',true)) return 'speaker locale';
        """, ".speaker-name,.speaker-avatar"
      ),
      (
        "lid-live",
        """
          showFlow('idle');
          const rows=Array.from({length:20},(_,i)=>({...captions[i%5],id:'test-'+i,at_ms:i*3000}));
          cueReceive({phase:'live',models:{hy:true,qwen:true},captions:rows,
            inputs:{system:{enabled:true},microphone:{enabled:true}}});
          const scroll=el('transcript-scroll');
          scroll.scrollTop=scroll.scrollHeight;
          for (const covered of [true,false,true]) {
            cueMicrophoneAccess('authorized',covered);
            const edge=el(covered?'mic-lid-notice':'session-controls').getBoundingClientRect().top;
            if (scroll.scrollHeight<=scroll.clientHeight ||
                scroll.scrollHeight-scroll.scrollTop-scroll.clientHeight>1 ||
                el('caption-list').lastElementChild.getBoundingClientRect().bottom>edge+1)
              return 'last caption clipped';
          }
        """, "#mic-lid-notice,#microphone-input,#record-button,#transcript-scroll"
      ),
      (
        "caption-languages",
        """
          cueReceive({phase:'idle',models:{hy:true,qwen:true},language:{
            target:'en',recognition:'auto',locale:'en',supported:true,show_original:false}});
          el('language-route').click();
        """,
        "#language-route,#language-menu,button[data-target=en],button[data-target=ko]"
      ),
      (
        "english-history",
        """
          el('language-route').click();
          cueReceive({phase:'idle',models:{hy:true,qwen:true},library:{show:true,sessions},
            language:{target:'en',recognition:'auto',locale:'en',supported:true}});
          const historyRows=[...document.querySelectorAll('.library-row')];
          if (!historyRows[1].querySelector('small').textContent.includes('5 speakers · 98 captions') ||
              !historyRows[2].querySelector('small').textContent.includes('1 speaker · 196 captions') ||
              !historyRows.at(-1).querySelector('strong').textContent.startsWith('Session at ') ||
              historyRows[0].querySelector('strong').textContent!==sessions[0].title) return 'English history';
          if (el('reveal-session-label').textContent!=='Show in Finder' ||
              el('term-rows').querySelector('button').textContent!=='Delete') return 'stale locale';
          const meta=historyRows[1].querySelector('small');
          if (meta.scrollWidth>meta.clientWidth+1) return 'recording size clipped';
        """, "#library-title,#new-session,#library-search,.library-row,.library-trash"
      ),
      (
        "translation-settings",
        """
          cueReceive({phase:'idle',models:{hy:true,qwen:true},
            library:{audio:{supported:true,recording_default:true}},
            language:{target:'ko',recognition:'en',locale:'ko',supported:true,show_original:true}});
          el('settings-button').click();
          el('settings-dialog').scrollTop=0;
        """, "#translation-settings-heading,#caption-display"
      ),
      (
        "translation-settings-en",
        """
          cueReceive({phase:'idle',models:{hy:true,qwen:true},
            library:{audio:{supported:true,recording_default:true}},
            language:{target:'ko',recognition:'auto',locale:'en',supported:true,show_original:true}});
          el('settings-dialog').scrollTop=0;
        """, "#translation-settings-heading,#caption-display"
      ),
      (
        "speech-troubleshooting",
        """
          el('recognition-language').open=true;
          el('settings-dialog').scrollTop=9999;
          if (!el('speech-language').getClientRects().length) return 'manual input inaccessible';
        """, "#speech-language,#language-help"
      ),
      (
        "english-live",
        """
          el('close-settings').click();
          cueReceive({phase:'live',models:{hy:true,qwen:true},language:{
            target:'ko',recognition:'auto',locale:'en',supported:true,show_original:true}});
        """, "#record-button,#system-input,#microphone-input,#transcript-scroll,#language-route"
      ),
      (
        "recovery",
        "cueMicrophoneAccess('authorized',false); showFlow('idle',{show:true,sessions,audio:{supported:true,recovery:true}})",
        "#restore-audio,#discard-audio,#new-session"
      ),
    ]
    let sizes = [
      (520, 560), (680, 650), (719, 680), (720, 840), (740, 680), (840, 740), (860, 740),
      (1180, 900),
    ]
    let themes = ["dark", "light"]
    var failures = 0
    for (width, height) in sizes {
      view.setFrameSize(NSSize(width: width, height: height))
      for theme in themes {
        _ = try await view.evaluateJavaScript(
          "el('theme').value='\(theme)'; el('theme').dispatchEvent(new Event('change'))")
        if width == sizes[0].0 {
          let palette = try await view.evaluateJavaScript("checkPalette('\(theme)')") as? String
          if palette != "ok" {
            print(theme, palette ?? "palette error")
            failures += 1
          }
        }
        for (screen, update, selectors) in screens {
          currentCase = "\(screen)-\(theme)-\(width)"
          let name = "\(screen)-\(theme)-\(width)"
          let result =
            try await view.evaluateJavaScript(
              """
              (() => {
                \(update);
                if ('\(screen)'.startsWith('translation-settings')) {
                  const dialog=el('settings-dialog');
                  const groups=Array.from(dialog.querySelectorAll('.settings-rows'));
                  if (groups.length!==5 || groups.some(g=>!g.offsetHeight || g.scrollWidth>g.clientWidth) ||
                      dialog.scrollWidth>dialog.clientWidth) return 'settings group layout';
                  const expected='\(screen)'==='translation-settings'?'번역문 + 원문':'Translation + original';
                  if (el('caption-display').selectedOptions[0].textContent!==expected) return 'display label';
                }
                if ('\(screen)'==='empty') {
                  const mark=el('library-empty').querySelector('.welcome-icon');
                  if (mark?.querySelector('use')?.getAttribute('href')!=='#cue-mark'
                      || mark.children.length!==1 || mark.getAttribute('aria-hidden')!=='true')
                    return 'empty library mark';
                  const box=mark.getBoundingClientRect();
                  if (box.width<56 || box.width>80 || box.top<0 ||
                      box.bottom>=el('library-empty-title').getBoundingClientRect().top)
                    return 'empty library mark placement';
                }
                if ('\(screen)'==='idle' && el('status-text').offsetHeight) return 'idle status';
                if (['idle','record-system'].includes('\(screen)')) {
                  if (el('transcript-scroll').tabIndex>=0) return 'empty transcript in tab order';
                  const wave=el('empty-state').querySelector('.welcome-wave');
                  const groups=[el('wave-mark'),el('wave-input'),el('wave-output')];
                  if (!wave || !groups[0]?.querySelector('circle') ||
                      groups.some(g=>!wave.contains(g) || !g.querySelector('path'))) return 'missing welcome artwork';
                  const artwork=[wave,...groups];
                  if (artwork.some(node=>!node.checkVisibility({opacityProperty:true,visibilityProperty:true})))
                    return 'hidden welcome artwork';
                  if (['wave-loop','wave-blue','wave-purple'].some((id,i)=>
                      !el(id)?.querySelector('stop') || !getComputedStyle(groups[i]).stroke.includes('#'+id)))
                    return 'missing welcome gradient';
                  const paths=wave.querySelectorAll('path').length;
                  if (window.welcomePaths && paths!==window.welcomePaths) return 'duplicated welcome strands';
                  window.welcomePaths=paths;
                  const [box,logo,left,right]=artwork.map(node=>node.getBoundingClientRect());
                  const panel=el('transcript-scroll').getBoundingClientRect();
                  const center=r=>(r.left+r.right)/2;
                  if (box.width<390 || box.width>panel.width || Math.abs(box.height-box.width*.3)>2 ||
                      Math.abs(center(box)-center(panel))>2 ||
                      box.top<panel.top || box.bottom>el('empty-title').getBoundingClientRect().top ||
                      el('empty-instruction').getBoundingClientRect().bottom>panel.bottom) return 'welcome layout';
                  if (logo.width<box.width*.12 || logo.height<box.height*.45 || Math.abs(center(logo)-center(box))>5 ||
                      logo.top<box.top || logo.bottom>box.bottom) return 'welcome mark';
                  if (left.right>logo.left || right.left<logo.right || [left,right].some(r=>
                      r.width<box.width*.38 || r.height<box.height*.45 || r.left<box.left-1 || r.right>box.right+1 ||
                      r.top<box.top || r.bottom>box.bottom)) return 'welcome strands';
                }
                if ('\(screen)'==='live' && el('empty-state').offsetHeight) return 'welcome over captions';
                if (innerWidth!==\(width) || innerHeight!==\(height) || document.documentElement.dataset.theme!=='\(theme)') return 'viewport or theme';
                if (sent.some(m=>!['ready','set_theme'].includes(m.type))) return JSON.stringify(sent);
                if ('\(screen)'==='search' && document.querySelectorAll('.library-row').length!==2) return 'filtered count';
                if ('\(screen)'==='home') {
                  const rows=[...document.querySelectorAll('.library-row')], last=rows.at(-1);
                  if (last.querySelector('strong').textContent!=='오후 4:25 번역' || last.title!==sessions[6].title ||
                      last.querySelector('small').textContent!=='자막 588개' || rows[0].hasAttribute('data-audio') ||
                      !rows[1].hasAttribute('data-audio') || !rows[1].querySelector('small').textContent.endsWith('녹음 6.1 MB') ||
                      rows[0].querySelector('.library-row-length').textContent!=='39초') return 'library rows';
                  const tile=row=>row.querySelector('.library-row-icon');
                  if (tile(rows[0]).firstElementChild.dataset.icon!=='system' || tile(rows[0]).getAttribute('aria-label')!=='시스템 소리' ||
                      tile(rows[1]).firstElementChild.dataset.icon!=='system+microphone' ||
                      tile(rows[2]).firstElementChild.dataset.icon!=='microphone' ||
                      tile(last).firstElementChild.dataset.icon!=='captions' || tile(last).hasAttribute('aria-label') ||
                      rows[1].querySelectorAll('.library-speakers svg use[href^="#cue-speaker-"]').length!==3 ||
                      !rows[1].querySelector('small').textContent.includes('화자 5명') ||
                      rows[0].querySelector('.library-speakers')) return 'library inputs and speakers';
                  const captionsShown=row=>row.querySelector('.meta-captions').offsetWidth>0;
                  if (captionsShown(rows[1])!==(innerWidth>600) || !captionsShown(last)) return 'narrow meta';
                  const search=value=>{ el('library-search').value=value; el('library-search').dispatchEvent(new Event('input'));
                    return [...document.querySelectorAll('.library-row')].map(row=>row.dataset.sessionId).join(); };
                  const found=[search('2026-12-08'), search('오후 4:25')];
                  search('');
                  if (found.some(ids=>ids!==sessions[6].id)) return 'default title search';
                }
                if (['idle','live'].includes('\(screen)') && innerWidth===720 &&
                    [...document.querySelectorAll('.input-name')].some(label=>!label.offsetWidth))
                  return 'missing input labels';
                if (['live','review','archive'].includes('\(screen)') && el('caption-list').children.length!==captions.length)
                  return 'missing captions';
                if (['playback','preview'].includes('\(screen)') && el('audio-player').offsetHeight>82) return 'player height';
                if (document.documentElement.scrollWidth>innerWidth || document.body.scrollWidth>innerWidth)
                  return 'page overflow';
                for (const selector of '\(selectors)'.split(',')) {
                  const element=document.querySelector(selector);
                  const r=element?.getBoundingClientRect();
                  if (!r?.width || !r.height || r.left<0 || r.top<0 || r.right>innerWidth || r.bottom>innerHeight)
                    return selector+' '+JSON.stringify(r);
                  if (!element.contains(document.elementFromPoint(r.x+r.width/2, r.y+r.height/2)))
                    return selector+' obscured';
                }
                return 'ok';
              })()
              """) as? String
          if result != "ok" {
            print(name, result ?? "JS error")
            failures += 1
          }
          if let output {
            let image = try await view.takeSnapshot(configuration: nil)
            let bitmap = NSBitmapImageRep(data: image.tiffRepresentation!)!
            try bitmap.representation(using: .png, properties: [:])!.write(
              to: output.appendingPathComponent(name + ".png"))
          }
        }
        _ = try await view.evaluateJavaScript("el('keep-session').click()")
      }
    }
    let recording =
      try await view.callAsyncJavaScript(
        """
          const click = (id,type) => {
            const n = sent.length;
            el(id).click();
            if (sent.length !== n+1 || sent.at(-1).type !== type) throw Error(id);
            return sent.at(-1);
          };
          if (click('restore-audio','recover_audio').discard) return 'restore';
          el('discard-audio').click();
          if (!el('discard-dialog').open || !click('confirm-discard','recover_audio').discard) return 'discard';
          showFlow('idle',{audio:{supported:true,recording_default:true,enabled:true}});
          if (!el('recording-default').checked || !el('enable-audio').checked) return 'recording default';
          if (click('enable-audio','set_recording').enabled || !el('recording-default').checked) return 'one session';
          if (el('recording-heading').hidden) return 'missing recording group';
          if (click('recording-default','set_recording_default').enabled) return 'disable default';
          showFlow('idle',{audio:{supported:true}});
          if (el('enable-audio').checked || !click('enable-audio','set_recording').enabled) return 'opt-in';
          showFlow('live',{audio:{supported:true,enabled:true,mask:1}});
          if (el('audio-detail').textContent.includes('마이크') || click('stop-audio','set_recording').enabled)
            return 'recorded inputs';
          showFlow('stopped',{can_save:true,audio});
          if (!el('include-audio').checked || click('include-audio','set_audio_included').enabled) return 'exclude';
          if (!el('session-toolbar').hidden) return 'draft navigation';
          el('forward-audio').click();
          if (Math.abs(parseFloat(el('seek-audio').style.getPropertyValue('--played'))-1000/39)>0.01) return 'seek fill';
          el('rewind-audio').click();
          if (el('seek-audio').valueAsNumber!==0) return 'rewind';
          el('forward-audio').click();
          el('audio-mode').value='captions';
          el('audio-speed').value='1.25';
          const play = click('play-audio','play_audio');
          if (play.position_ms!==10000 || !play.captions_only || play.speed!==1.25) return 'seek';
          const rows=el('caption-list').children;
          const key=(target,key,options={})=>!target.dispatchEvent(
            new KeyboardEvent('keydown',{key,bubbles:true,cancelable:true,...options}));
          const sentence=(before,caption)=>{
            const message=sent.at(-1);
            return sent.length===before+1 && message.type==='play_audio' && !message.captions_only &&
              message.caption_id===caption.id && message.position_ms===caption.at_ms &&
              message.mask===(caption.source==='system'?1:2);
          };
          const targets=(indices,count=captions.length)=>rows.length===count && [...rows].every((row,i)=>{
            const available=indices.includes(i);
            const lines=[row.querySelector('.caption-text'),row.querySelector('.original-text')];
            const primary=lines[0].hidden ? lines[1] : lines[0];
            if (row.querySelector('.caption-play') || row.classList.contains('playable')!==available ||
                row.querySelectorAll('.caption-seek').length!==Number(available) ||
                (available && !row.querySelector('button.caption-seek:enabled .caption-time'))) return false;
            return lines.every(line=>available && line===primary
              ? !line.hidden && line.matches('[role=button][tabindex="0"]') && line.getAttribute('aria-description')?.includes('자막만')
              : !line.matches('[role=button],[tabindex],[aria-description]'));
          });
          if (!targets([0,1,2,3,4])) return 'sentence or timestamp controls';
          const first=rows[0].querySelector('.caption-text');
          for (const target of [first,rows[0].querySelector('.original-text')]) {
            const before=sent.length;
            target.click();
            if (!sentence(before,captions[0])) return 'line click';
            const selection=window.getSelection();
            selection.selectAllChildren(target);
            target.click();
            key(first,'Enter');
            selection.removeAllRanges();
            if(sent.length!==before+1) return 'selection triggered playback';
          }
          first.focus();
          for (const name of ['Enter',' ']) {
            const before=sent.length;
            if (document.activeElement!==first || !key(first,name) || !sentence(before,captions[0]))
              return 'sentence key '+name;
          }
          const ignored=sent.length;
          for (const flag of ['metaKey','ctrlKey','shiftKey','altKey']) {
            first.dispatchEvent(new MouseEvent('click',{bubbles:true,[flag]:true}));
            key(first,' ',{[flag]:true});
          }
          key(first,'Enter',{repeat:true});
          key(first,'Enter',{isComposing:true});
          if (sent.length!==ignored) return 'modified, repeated or composing activation';
          first.dispatchEvent(new MouseEvent('click',{bubbles:true,detail:1}));
          await new Promise(resolve=>setTimeout(resolve,250));
          first.dispatchEvent(new MouseEvent('mousedown',{bubbles:true,detail:2}));
          first.dispatchEvent(new MouseEvent('click',{bubbles:true,detail:2}));
          if (sent.length!==ignored) return 'double click triggered playback';
          rows[1].querySelector('.original-text').dispatchEvent(new MouseEvent('click',{bubbles:true,detail:1}));
          await new Promise(resolve=>setTimeout(resolve,450));
          if (!sentence(ignored,captions[1])) return 'microphone pointer playback';
          const timestamp=sent.length;
          rows[0].querySelector('button.caption-seek .caption-time').click();
          if (sent.length!==timestamp+1 || sent.at(-1).type!=='play_audio' ||
              sent.at(-1).caption_id!=='' || sent.at(-1).mask!==3 || sent.at(-1).position_ms!==1000)
            return 'timestamp';
          showFlow('stopped',{selected:recorded,audio:{...audio,playing:true,position_ms:1800}});
          el('transcript-scroll').dispatchEvent(new WheelEvent('wheel',{deltaY:1}));
          if (sent.at(-1).type!=='follow_audio' || sent.at(-1).enabled) return 'manual scroll';
          if (!click('follow-audio','follow_audio').enabled) return 'resume';
          click('play-audio','pause_audio');
          el('trash-audio').click();
          if (!el('trash-dialog').open || !el('trash-help').textContent.includes('자막')) return 'confirm audio';
          click('confirm-trash','trash_audio');
          showFlow('stopped',{selected:recorded,audio:{supported:true,error:'파일 오류'}});
          if (!el('audio-player').hidden || el('library-message').textContent!=='파일 오류') return 'read error';
          el('trash-session').click();
          if (!el('trash-help').textContent.includes('녹음')) return 'confirm all';
          el('keep-session').click();
          showFlow('stopped',{selected:sessions[0]});
          if (!el('audio-player').hidden || !targets([])) return 'text only';
          const count = sent.length;
          document.querySelector('.caption-text').click();
          if (sent.length!==count || !el('archive-meta').textContent.includes('자막만 저장됨')) return 'missing audio';
          cueReceive({phase:'stopped',library:{can_save:true,audio:{...audio,mask:2}},captions:[]});
          if (el('audio-player').hidden || !el('include-audio').disabled || !el('follow-audio').hidden ||
              !el('audio-mode').hidden || el('audio-source').value!=='2' || !el('audio-source').disabled || !el('audio-source').hidden)
            return 'audio only';
          showFlow('stopped',{selected:recorded,audio:{...audio,mask:1,duration_ms:9000}});
          if (!el('audio-source').hidden || !targets([0]) || sent.length!==count)
            return 'track boundaries or autoplay';
          showFlow('stopped',{selected:recorded,audio:{...audio,mask:2,duration_ms:26000}});
          if (!targets([1])) return 'missing track or exact duration boundary';
          for (const i of [0,3]) {
            rows[i].querySelector('.original-text').click();
            key(rows[i].querySelector('.caption-text'),'Enter');
          }
          rows[1].querySelector('.caption-seek').focus();
          showFlow('stopped',{selected:recorded,audio:{...audio,mask:0}});
          if (!el('audio-player').hidden || !targets([]) || sent.length!==count ||
              document.activeElement!==el('transcript-scroll')) return 'unavailable track';
          const source={...captions[0],id:'source-only',english:'Hello.',korean:''};
          const archive=caption=>cueReceive({phase:'stopped',library:{selected:recorded,audio},captions:[caption]});
          archive(source);
          const original=rows[0].querySelector('.original-text');
          original.focus();
          if (rows[0].querySelector('.speaker-avatar').getBoundingClientRect().bottom>
              rows[0].querySelector('.caption-seek').getBoundingClientRect().top)
            return 'English-only timestamp overlaps avatar';
          if (!targets([0],1) || original.hidden || !rows[0].querySelector('.caption-text').hidden ||
              !key(original,'Enter') || !sentence(count,source)) return 'English-only playback';
          archive({...source,korean:'안녕하세요.'});
          if (!targets([0],1) || rows[0].querySelector('.caption-text').hidden ||
              document.activeElement!==rows[0].querySelector('.caption-text')) return 'stale English target';
          const many=Array.from({length:30},(_,i)=>({...captions[i%5],id:'piece-'+i,at_ms:i*1000}));
          const playAt=ms=>cueReceive({phase:'stopped',captions:many,library:{
            selected:{...recorded,id:'reading'},audio:{...audio,playing:true,position_ms:ms}}});
          playAt(0);
          const reading=rows[0].querySelector('.caption-text');
          reading.focus();
          playAt(28200);
          if (document.activeElement!==reading || el('follow-audio').getAttribute('aria-pressed')!=='false' ||
              reading.getBoundingClientRect().top<el('transcript-scroll').getBoundingClientRect().top)
            return 'auto-follow scrolled away from keyboard focus';
          el('follow-audio').focus();
          click('follow-audio','follow_audio');
          playAt(0);
          const seek=rows[0].querySelector('.caption-seek');
          seek.dispatchEvent(new MouseEvent('mousedown',{bubbles:true}));
          seek.focus();
          seek.click();
          playAt(28200);
          if (el('follow-audio').getAttribute('aria-pressed')!=='true' || !el('transcript-scroll').scrollTop)
            return 'timestamp click prevented follow';
          showFlow('idle',{audio:{supported:true}});
          if (el('enable-audio').checked) return 'new session';
          return 'ok';
        """, arguments: [:], in: nil, contentWorld: .page) as? String
    if recording != "ok" {
      print(recording ?? "recording error")
      failures += 1
    }
    let controls =
      try await view.evaluateJavaScript(
        """
        (() => {
          const route=el('language-route'), menu=el('language-menu');
          showFlow('idle');
          const count=sent.length;
          route.click();
          menu.querySelector('[data-mode=auto]').click();
          if (!menu.hidden || sent.length!==count+1 || sent.at(-1).type!=='set_bilingual' ||
              !sent.at(-1).enabled || !el('speech-language').disabled) return 'language request';
          const show=(phase,rows=[])=>cueReceive({phase,language:{bilingual:true},models:{hy:true,qwen:true},captions:rows});
          show('live');
          const scroll=el('transcript-scroll');
          if (scroll.tabIndex>=0) return 'listening hint in tab order';
          route.click();
          if (menu.hidden || menu.querySelector('button:enabled') || el('speech-language').value!=='auto' ||
              menu.querySelector('[data-mode=auto]').getAttribute('aria-pressed')!=='true') return 'active lock';
          document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));
          if (!menu.hidden) return 'escape';
          const first=captions[0], second={...first,id:'next',at_ms:6000};
          const list=el('caption-list');
          show('live',[first,second]);
          if (scroll.tabIndex!==0) return 'captions missing from tab order';
          scroll.focus({preventScroll:true});
          const press=key=>scroll.dispatchEvent(new KeyboardEvent('keydown',{key,bubbles:true}));
          press('PageDown');
          if (!scroll.classList.contains('keyboard-focus')) return 'keyboard scrolling lost focus';
          scroll.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true}));
          press('s');
          if (scroll.classList.contains('keyboard-focus') || getComputedStyle(scroll).outlineStyle!=='none')
            return 'character key outlined pointer-focused transcript';
          scroll.blur();
          const last=list.lastElementChild;
          for (const change of [{speaker:null},{source:'microphone'},{at_ms:24000},{status:'uncertain'}]) {
            show('live',[first,{...second,...change}]);
            if (last!==list.lastElementChild || last.classList.contains('continued')) return 'unsafe merge';
          }
          show('live',[first,{...second,korean:'화면이 보이시나요?'}]);
          if (last.querySelector('.caption-change') || last.querySelector('time').title!=='정정됨') return 'deletion';
          show('live',[first,{...second,korean:'자료가 보이시나요?'}]);
          if (!last.querySelector('.caption-change') || !last.classList.contains('continued')) return 'revision';
          const tick=ms=>{
            show('live',[{...first,at_ms:3598000},{...second,at_ms:ms}]);
            return last.querySelector('.caption-text').getBoundingClientRect();
          };
          const time=last.querySelector('.caption-time'), before=tick(3599000);
          if (time.textContent!=='59:59' || !last.matches('.tracking .continued:last-child') ||
              !time.checkVisibility({opacityProperty:true,visibilityProperty:true})) return 'hidden current time';
          const after=tick(3600000);
          if (time.textContent!=='01:00:00' || before.left!==after.left || before.width!==after.width ||
              before.height!==after.height) return 'caption reflow at one hour';
          show('stopped',[first,second]);
          if (list.classList.contains('tracking') || list.children.length!==2) return 'review';
          return 'ok';
        })()
        """) as? String
    if controls != "ok" {
      print(controls ?? "controls error")
      failures += 1
    }
    let slidingPage =
      try await view.evaluateJavaScript(
        """
        (() => {
          const list=el('caption-list');
          const rows=Array.from({length:121},(_,i)=>({
            ...captions[i%2], id:'row-'+i, at_ms:i*1000,
            ...(i===60 ? {status:'uncertain',reason:'확인 필요'} : {})
          }));
          const show=start=>cueReceive({phase:'live',models:{hy:true,qwen:true},
            history:{following:true,older_count:start},captions:rows.slice(start,start+120)});
          show(0);
          const before=Array.from(list.children), row=before[60];
          const summary=row.querySelector('summary'), text=row.querySelector('.caption-text').firstChild;
          summary.focus({preventScroll:true});
          const selection=window.getSelection();
          selection.setBaseAndExtent(text,0,text,2);
          if (document.activeElement!==summary || selection.toString()!==text.data.slice(0,2))
            return 'could not focus and select a caption';
          const observer=new MutationObserver(()=>{});
          observer.observe(list,{childList:true});
          show(1);
          const mutations=observer.takeRecords();
          observer.disconnect();
          const added=mutations.flatMap(record=>Array.from(record.addedNodes));
          const removed=mutations.flatMap(record=>Array.from(record.removedNodes));
          if (added.length!==1 || added[0]!==list.lastElementChild || added[0].dataset.captionId!=='row-120' ||
              removed.length!==1 || removed[0]!==before[0]) return 'sliding page changed '+added.length+' / '+removed.length;
          if (list.children.length!==120 || before.slice(1).some((item,i)=>item!==list.children[i]))
            return 'sliding page replaced a retained row';
          if (document.activeElement!==summary || selection.anchorNode!==text || selection.focusNode!==text ||
              selection.toString()!==text.data.slice(0,2)) return 'sliding page lost focus or selection';
          selection.removeAllRanges();
          summary.blur();
          return 'ok';
        })()
        """) as? String
    if slidingPage != "ok" {
      print(slidingPage ?? "sliding page error")
      failures += 1
    }
    let withdrawal =
      try await view.evaluateJavaScript(
        """
        (() => {
          const list=el('caption-list');
          const show=(english,korean,status,clear_translation=false)=>cueReceive({
            phase:'live',models:{hy:true,qwen:true},
            captions:[{id:'glossary',source:'system',english,korean,status,clear_translation}]
          });
          show('My name is Terry.','제 이름은 테리입니다.','partial');
          show('My name is Teresa.','제 이름은 테레사입니다.','partial');
          const row=list.firstElementChild, translation=row.querySelector('.caption-text');
          if (!translation.querySelector('.caption-change')) return 'missing preview revision';
          show('My name is.','','translating',true);
          if (row!==list.firstElementChild || row.textContent.includes('테레사') ||
              row.querySelector('.caption-change') || row.querySelector('time').title ||
              row.getAttribute('aria-label').includes('정정됨')) return 'withdrawn glossary preview retained';
          show('My name is.','','untranslated',true);
          if (!translation.hidden || row.textContent.includes('이전 번역') || row.textContent.includes('테레사'))
            return 'failed translation revived withdrawn preview';
          show('My name is.','제 이름은.','final');
          if (translation.hidden || translation.textContent!=='제 이름은.' || row.querySelector('.caption-change'))
            return 'restored prefix compared against rejected preview';
          return 'ok';
        })()
        """) as? String
    if withdrawal != "ok" {
      print(withdrawal ?? "withdrawal error")
      failures += 1
    }
    let language =
      try await view.evaluateJavaScript(
        """
        (() => {
          const reply = '네, 잘 보여요.';
          const show = (english,korean,status,archive=false) => {
            cueReceive({
              phase:archive?'stopped':'live', models:{hy:true,qwen:true},
              language:{bilingual:!archive}, library:archive?{selected:sessions[0]}:{},
              captions:[{...captions[0],english,korean,status}]
            });
            const row = el('caption-list').firstElementChild;
            return [row.querySelector('.original-text'), row.querySelector('.caption-text')];
          };
          const singleReply = ([source,translation]) => {
            const selection = window.getSelection();
            selection.selectAllChildren(el('caption-list'));
            const copy = selection.toString();
            selection.removeAllRanges();
            return source.hidden && source.lang==='ko' && source.textContent===reply &&
              translation.lang==='ko' && translation.getAttribute('aria-hidden')==='false' &&
              translation.textContent===reply && copy.split(reply).length===2;
          };
          const [partial] = show('네, 잘','','partial');
          if (partial.hidden || partial.lang!=='ko') return 'partial Korean';
          if (!singleReply(show(reply,reply,'final'))) return 'duplicate live reply';
          const [revised,retained] = show('Yes, we can see it.','','translating');
          if (revised.hidden || revised.lang!=='en' || retained.textContent!==reply) return 'retained translation';
          const [different] = show('네, 잘 보입니다.',reply,'final');
          if (different.hidden || different.lang!=='ko') return 'distinct Korean wording';
          if (!singleReply(show(reply,reply,'final',true))) return 'duplicate archived reply';
          const [english] = show('Yes, we can see it.',reply,'final',true);
          if (english.hidden || english.lang!=='en') return 'archived English';
          const settings={target:'ko',recognition:'en',locale:'ko',supported:true,show_original:true};
          const modern=(props={},data={})=>cueReceive({phase:'idle',models:{hy:true,qwen:true},
            language:{...settings,...props},...data});
          modern({}, {models:{hy:true,qwen:true,installing:true,changing_pair:true,job:{stage:'verifying',action:'verify'}}});
          const lockedCount=sent.length;
          document.querySelector('[data-target=en]').click();
          if(sent.length!==lockedCount || !el('speech-language').disabled ||
             !el('route-notice').textContent.includes('모델 작업') ||
             el('app-locale').disabled || el('caption-display').disabled) return 'route during activation';
          modern({}, {models:{hy:true,qwen:true,installing:true,job:{stage:'testing',action:'trial'}}});
          if(document.querySelector('[data-target=en]').disabled || el('speech-language').disabled) return 'independent trial';
          const record=el('record-button');
          const startState=(models={},phase='idle')=>modern({}, {
            phase,models:{hy:true,qwen:true,...models},inputs:{system:{enabled:true}}
          });
          for (const pending of [{scanning:true},{route_pending:true}]) {
            startState(pending);
            if (!record.disabled) return 'start on stale direction';
            startState(pending,'live');
            if (record.disabled) return 'stop during scan';
          }
          startState({unsupported:true});
          if (!record.classList.contains('needs-model') || el('empty-title').textContent!=='모델을 선택하세요')
            return 'unsupported installed default';
          startState();
          if (record.disabled || record.classList.contains('needs-model')) return 'ready after direction check';
          modern();
          const groups=()=>Array.from(document.querySelectorAll('#settings-dialog .settings-group,#permissions-title'),h=>h.textContent).join(',');
          if (groups()!=='일반,번역,녹음,오디오 권한,고급' ||
              el('recording-heading').hidden!==el('recording-setting').hidden ||
              el('vocabulary').querySelector('summary').textContent.trim()!=='용어와 이름') return 'settings groups';
          const targetNames=()=>Array.from(document.querySelectorAll('#language-menu [data-target]'),b=>b.textContent).join(',');
          if (targetNames()!=='한국어,영어') return 'Korean menu labels';
          const speechOptions=()=>Array.from(el('speech-language').options).filter(o=>!o.hidden).map(o=>o.textContent).join(',');
          if (el('recognition-language').open || el('detect-speech') ||
              el('speech-language').closest('details')!==el('recognition-language') ||
              speechOptions()!=='자동,영어,한국어') return 'troubleshooting controls';
          modern({locale:'system',system_language:'en'});
          if (groups()!=='General,Translation,Recording,Audio permissions,Advanced' ||
              el('vocabulary').querySelector('summary').textContent.trim()!=='Terms and names') return 'English settings groups';
          if (document.documentElement.lang!=='en' || el('source-language').textContent!=='Translate to Korean') return 'system language changed target';
          const status=modelCopy({message:'샘플 번역을 마쳤습니다. 인식 3.20배속 · 마지막 번역 552ms · 첫 번역 1194ms'});
          if (!status.message.includes('Translation delay 552 ms') || /[가-힣]/.test(status.message)) return 'sample latency';
          if (uiText('기존 번역을 유지했습니다. 개인 CLI 요청 시간이 초과되었습니다.')!=='Kept the previous translation. The CLI request timed out.') return 'CLI notice';
          if (uiPhrase('{name}', 'Remove {name}', {name:'설정 $&'})!=='Remove 설정 $&') return 'literal name';
          modern({locale:'en'},{vocabulary:{error:'같은 영어 용어가 두 번 들어 있습니다.'}});
          if (el('term-note').textContent!=='This English term appears more than once.') return 'term error';
          modern({locale:'system',system_language:'ko'});
          if (el('source-language').textContent!=='한국어로 번역') return 'Korean target';
          el('language-route').click();
          if (el('language-menu').querySelector('details, input, select') ||
              el('route-notice').getClientRects().length) return 'extra menu controls';
          document.querySelector('[data-target=en]').click();
          if (sent.at(-1).type!=='set_language' || sent.at(-1).target!=='en' ||
              sent.at(-1).recognition!=='auto' || sent.at(-1).show_original || sent.at(-1).locale!=='system') return 'target request';
          if (!record.disabled) return 'start before route acknowledgement';
          const output={target:'en', recognition:'auto'};
          modern(output);
          if (el('source-language').textContent!=='영어로 번역' ||
              !el('vocabulary').hidden || el('language-heading').textContent!=='다음 언어로 번역') return 'Korean UI';
          if (el('current-mt').previousElementSibling.textContent!=='영어 번역') return 'model target';
          el('language-route').click();
          document.querySelector('[data-target=ko]').click();
          if (sent.at(-1).recognition!=='en' || !sent.at(-1).show_original) return 'restore recognition';
          modern({...output,other:{recognition:'ko',show_original:false}});
          el('language-route').click();
          document.querySelector('[data-target=ko]').click();
          if (sent.at(-1).recognition!=='ko'||sent.at(-1).show_original) return 'saved preferences';
          modern(output);
          if (el('original-setting').hidden || el('recognition-language').hidden ||
              el('speech-language').value!=='auto' || el('caption-display').value!=='both') return 'settings sync';
          el('recognition-language').open=true;
          el('speech-language').value='ko';
          el('speech-language').dispatchEvent(new Event('change'));
          if (sent.at(-1).recognition!=='ko' || sent.at(-1).target!=='en') return 'settings recognition';
          modern({...output, recognition:'ko'});
          el('speech-language').value='auto';
          el('speech-language').dispatchEvent(new Event('change'));
          if (sent.at(-1).recognition!=='auto' || sent.at(-1).target!=='en') return 'restore automatic';
          el('recognition-language').open=false;
          modern(output);
          el('caption-display').value='translation';
          el('caption-display').dispatchEvent(new Event('change'));
          if (sent.at(-1).show_original!==false) return 'settings originals';
          modern(output);
          el('app-locale').value='en';
          el('app-locale').dispatchEvent(new Event('change'));
          if (sent.at(-1).target!=='en'||sent.at(-1).locale!=='en') return 'locale request';
          const row={...captions[0],english:'설정',korean:'Settings',status:'final'};
          const live={phase:'live',captions:[row],caption_target:'en'};
          modern({...output,locale:'en'},live);
          if (speechOptions()!=='Auto,English,Korean') return 'English speech options';
          if (targetNames()!=='Korean,English') return 'English menu labels';
          if (document.documentElement.lang!=='en'||el('library-title').textContent!=='History' ||
              el('record-label').textContent!=='Stop translation' ||
              !el('speech-language').disabled || !document.querySelector('[data-target=ko]').disabled ||
              el('source-language').textContent!=='Translate to English' ||
              el('caption-display').disabled) return 'English UI';
          const list=el('caption-list');
          if (list.querySelector('.original-text').textContent!=='설정' ||
              list.querySelector('.caption-text').lang!=='en') return 'original modified';
          el('caption-display').value='translation';
          el('caption-display').dispatchEvent(new Event('change'));
          if (sent.at(-1).show_original!==false) return 'original request';
          modern({...output,locale:'en',show_original:false},live);
          if (!list.querySelector('.original-text').hidden) return 'original visible';
          for (const status of ['partial','untranslated']) {
            modern({...output,locale:'en',show_original:false},{...live,
              captions:[{...row,id:'pending',korean:'',status,reason:'빈 번역 응답을 받았습니다.'}]});
            if (!list.querySelector('.original-text').hidden || !list.querySelector('.caption-text').innerText)
              return 'pending original visible';
          }
          if (list.querySelector('.caption-state').innerText!=='Translation failed' ||
              list.querySelector('.caption-text').innerText!=='The translator returned no text.')
            return 'missing translation failure';
          modern({...output,locale:'en',show_original:false},{...live,
            captions:[{...row,id:'failed',korean:'',status:'untranslated',reason:'영어 번역을 사용할 수 없습니다: 번역 모델이 영어 문장을 반환하지 않았습니다.'}]});
          if (list.querySelector('.caption-text').innerText!=='English translation unavailable. The model did not return English text.')
            return 'nested failure';
          modern({locale:'ko'},{...live,phase:'stopped',library:{selected:sessions[0]}});
          if (list.querySelector('.caption-text').lang!=='en' ||
              el('library-title').textContent!=='번역 기록') return 'archived target';
          modern({locale:'en',supported:false});
          if (!el('language-route').disabled||el('locale-setting').hidden) return 'locale only';
          return 'ok';
        })()
        """) as? String
    if language != "ok" {
      print(language ?? "caption language error")
      failures += 1
    }
    // Exercise the nested icon targets without dispatching a command to the native app.
    let actions =
      try await view.evaluateJavaScript(
        """
        (() => {
          showFlow('live');
          if (el('cancel-to-home') || el('record-label').textContent!=='번역 중지') return 'live controls';
          el('record-button').click();
          if (sent.at(-1).type!=='stop' || el('discard-dialog').open) return 'stop';
          showFlow('finishing');
          if (!el('record-button').disabled) return 'finishing';
          cueReceive({phase:'stopped',models:{hy:true,qwen:true},captions:[]});
          if (el('library-back').hidden || !el('session-review').hidden) return 'empty session';
          showFlow('live');
          document.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',metaKey:true}));
          if (sent.at(-1).type!=='stop') return 'stop shortcut';
          showFlow('stopped',{can_save:true});
          const beforeDiscard=sent.length;
          el('discard-review').click();
          if (!el('discard-dialog').open || sent.length!==beforeDiscard) return 'discard confirmation';
          el('confirm-discard').click();
          if (sent.at(-1).type!=='cancel_to_home') return 'discard';
          permissionError(true);
          cueMicrophoneAccess('denied');
          if (!el('retry-input').hidden || el('recovery-button').hidden) return 'denied';
          el('recovery-button').click();
          if (sent.at(-1).type!=='open_microphone_permissions') return 'wrong settings';
          const count=sent.length;
          cueMicrophoneAccess('restricted');
          if (!el('recovery-button').hidden || !el('retry-input').hidden) return 'restricted';
          cueMicrophoneAccess('authorized');
          if (sent.length!==count || !el('recovery-button').hidden || el('retry-input').hidden) return 'unexpected capture';
          el('retry-input').click();
          if (sent.at(-1).type!=='retry_microphone') return 'mic retry';
          permissionError(false);
          el('retry-input').click();
          if (sent.at(-1).type!=='retry_system') return 'system retry';
          showFlow('idle',{show:true,sessions});
          const n = sent.length;
          document.querySelector('.library-trash svg path').dispatchEvent(new MouseEvent('click',{bubbles:true}));
          if (!el('trash-dialog').open || sent.length!==n) return 'trash confirmation';
          el('keep-session').click();
          document.querySelector('.library-row-icon svg path').dispatchEvent(new MouseEvent('click',{bubbles:true}));
          if (sent.at(-1).type!=='open_session' || sent.at(-1).id!==sessions[0].id) return 'open session';
          showFlow('stopped',{can_save:true});
          el('session-title').value='  화면 공유  ';
          el('save-session').click();
          if(sent.length!==n+2 || sent.at(-1).type!=='save_session' || sent.at(-1).title!=='화면 공유') return 'save';
          return 'ok';
        })()
        """) as? String
    if actions != "ok" {
      print(actions ?? "action error")
      failures += 1
    }
    // Drive the final screen with a simulated foreground clock, independent of the host display.
    let intro =
      try await view.evaluateJavaScript(
        """
        (() => {
          Object.defineProperty(document,'hidden',{value:false});
          document.hasFocus = () => true;
          let id=0;
          const frames=new Map();
          window.requestAnimationFrame = fn => { frames.set(++id,fn); return id; };
          window.cancelAnimationFrame = key => frames.delete(key);
          const tick = ms => {
            const pending=Array.from(frames.values());
            frames.clear();
            for (const fn of pending) fn(performance.now()+ms);
          };
          const shape=()=>el('wave-input').firstElementChild.getAttribute('d');
          const home=()=>showFlow('idle',{show:true});
          home();
          motion.matches=true;
          showFlow('idle');
          const rest=shape();
          tick(500);
          if (shape()!==rest || frames.size) return 'motion while reduced';
          home();
          motion.matches=false;
          showFlow('idle');
          const initial=shape();
          tick(600);
          const mid=shape();
          if (initial===rest || mid===initial || mid===rest) return 'static intro';
          showFlow('idle',{},'',false);
          if (shape()!==mid) return 'restarted on input change';
          const positions=d=>d.slice(1).split(' ').map(Number);
          const target=positions(rest);
          const remaining=()=>positions(shape()).reduce((sum,v,i)=>sum+Math.abs(v-target[i]),0);
          tick(2400);
          const early=remaining();
          tick(3000);
          const late=remaining();
          tick(3300);
          const tail=remaining();
          if (!(early>late && late>4*tail && tail>0)) return 'abrupt end to intro';
          tick(3700);
          if (shape()!==rest || frames.size) return 'did not settle';
          home();
          showFlow('idle');
          tick(650);
          const atMenu=shape();
          el('models-dialog').showModal();
          tick(850);
          el('models-dialog').close();
          if (shape()!==atMenu || frames.size) return 'jump on opening dialog';
          home();
          showFlow('idle');
          tick(500);
          const atChange=shape();
          motion.matches=true;
          motion.dispatchEvent(new Event('change'));
          if (shape()!==atChange || frames.size) return 'motion preference change';
          home();
          motion.matches=false;
          showFlow('idle');
          const atStart=shape();
          showFlow('live');
          tick(600);
          if (shape()!==atStart || !el('empty-state').hidden) return 'intro during translation';
          return 'ok';
        })()
        """) as? String
    if intro != "ok" {
      print(intro ?? "intro error")
      failures += 1
    }
    print(
      "\(screens.count * sizes.count * themes.count) flow checks plus theme contrast, welcome motion, recording, bilingual captions and icon/save actions, \(failures) failures"
    )
    exit(failures == 0 ? 0 : 1)
  }
}
// Hosted macOS runners can throttle background WebKit processes during the layout matrix.
let timeout: TimeInterval =
  ProcessInfo.processInfo.environment["GITHUB_ACTIONS"] == "true" ? 180 : 60
DispatchQueue.main.asyncAfter(deadline: .now() + timeout) {
  print("WebKit timeout in flow at", currentCase)
  exit(1)
}
MainActor.assumeIsolated {
  let test = FlowTest()
  test.view.navigationDelegate = test
  test.view.loadHTMLString(html, baseURL: nil)
  withExtendedLifetime(test) { application.run() }
}
