// xcrun swift tests/ui/test_flow.swift [snapshot-directory]
// Synthetic session snapshots only. The page has no native message handler.
import Cocoa
import WebKit

let application = NSApplication.shared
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
  window.el = id => document.getElementById(id);
  window.sessions = ['제품 디자인 리뷰', 'Weekly team sync', '파트너 미팅 · 하반기 캠페인 일정 및 신규 랜딩 페이지 디자인 검토', '고객 인터뷰', '기술 세미나', '프로젝트 킥오프', '주간 회고'].map((title, i) => ({
    id:'session-'+i, title, created_at_ms:new Date(2026,11,11-Math.floor(i/2),i%2?10:16,25).getTime(),
    elapsed_ms:i ? 566000*i+42000 : 39000, caption_count:i ? 98*i : 5
  }));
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
  window.showFlow = (phase, library={}, status='') => cueReceive({
    phase, library, status, language:{bilingual:false}, models:{active:'balanced',hy:true,qwen:true,profiles:[{id:'balanced',name:'균형 있게',installed:true}]},
    inputs:{system:{enabled:true,signal:'speech'},microphone:{enabled:true,signal:'quiet'}},
    elapsed_ms:phase==='idle'?0:39000, captions:phase==='idle'?[]:captions
  });
  """
let html = try source("index.html")
  .replacingOccurrences(of: "<!--__CUE_VERSION__-->", with: "1.2.3")
  .replacingOccurrences(of: "/*__CUE_TOKENS__*/", with: source("tokens.css"))
  .replacingOccurrences(
    of: "/*__CUE_STYLE__*/",
    with: source("style.css")
      + "\n*, *::before, *::after { transition: none !important; animation: none !important; }"
  )
  .replacingOccurrences(of: "<!--__CUE_SPEAKER_AVATARS__-->", with: source("speaker-avatars.svg"))
  .replacingOccurrences(of: "/*__CUE_SCRIPT__*/", with: mock + "\n" + source("app.js"))

@MainActor
final class FlowTest: NSObject, WKNavigationDelegate {
  let view: WKWebView = {
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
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
        "lid-closed", """
          cueMicrophoneAccess('authorized',true);
          if (el('mic-lid-notice').hidden || el('microphone-input').disabled ||
            el('system-input').disabled || el('record-button').disabled) return 'closed lid controls';
        """, "#mic-lid-notice,#microphone-input,#record-button"
      ),
      (
        "route", """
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
        "#trash-audio,#trash-session,#play-audio,#rewind-audio,#forward-audio,#seek-audio,#audio-mode,#audio-speed,#audio-source,#follow-audio,.caption-play,.caption-seek,.playing,#transcript-scroll"
      ),
      (
        "playback-follow",
        "showFlow('stopped',{selected:recorded,audio:{...audio,playing:true,position_ms:18000}})",
        "#play-audio,#rewind-audio,#forward-audio,#seek-audio,.playing .caption-play,.playing .caption-seek,.playing .caption-text"
      ),
      (
        "lid-live", """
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
        "recovery", "cueMicrophoneAccess('authorized',false); showFlow('idle',{show:true,sessions,audio:{supported:true,recovery:true}})",
        "#restore-audio,#discard-audio,#new-session"
      ),
    ]
    let sizes = [(520, 560), (680, 650), (719, 680), (720, 840), (740, 680), (840, 740), (860, 740), (1180, 900)]
    let themes = ["dark", "light"]
    var failures = 0
    for (width, height) in sizes {
      view.setFrameSize(NSSize(width: width, height: height))
      for theme in themes {
        _ = try await view.evaluateJavaScript(
          "el('theme').value='\(theme)'; el('theme').dispatchEvent(new Event('change'))")
        for (screen, update, selectors) in screens {
          let name = "\(screen)-\(theme)-\(width)"
          let result =
            try await view.evaluateJavaScript(
              """
              (() => {
                \(update);
                if ('\(screen)'==='idle' && el('status-text').offsetHeight) return 'idle status';
                if (innerWidth!==\(width) || innerHeight!==\(height) || document.documentElement.dataset.theme!=='\(theme)') return 'viewport or theme';
                if (sent.some(m=>!['ready','set_theme'].includes(m.type))) return JSON.stringify(sent);
                if ('\(screen)'==='search' && document.querySelectorAll('.library-row').length!==2) return 'filtered count';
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
      try await view.evaluateJavaScript(
        """
        (() => {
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
          document.querySelector('.caption-play').click();
          if (sent.at(-1).caption_id!=='caption-0' || sent.at(-1).mask!==1 || sent.at(-1).captions_only)
            return 'single caption';
          for (const line of ['.caption-text','.original-text']) {
            const before=sent.length, target=document.querySelector(line);
            target.click();
            if(sent.length!==before+1 || sent.at(-1).caption_id!=='caption-0') return 'line click';
            const selection=window.getSelection();
            selection.selectAllChildren(target);
            target.click();
            selection.removeAllRanges();
            if(sent.length!==before+1) return 'selection triggered playback';
          }
          document.querySelector('.caption-seek').click();
          if (sent.at(-1).caption_id!=='' || sent.at(-1).mask!==3 || sent.at(-1).position_ms!==1000)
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
          if (!el('audio-player').hidden || document.querySelector('.caption-play')) return 'text only';
          const count = sent.length;
          document.querySelector('.caption-text').click();
          if (sent.length!==count || !el('archive-meta').textContent.includes('자막만 저장됨')) return 'missing audio';
          cueReceive({phase:'stopped',library:{can_save:true,audio:{...audio,mask:2}},captions:[]});
          if (el('audio-player').hidden || !el('include-audio').disabled || !el('follow-audio').hidden ||
              !el('audio-mode').hidden || el('audio-source').value!=='2' || !el('audio-source').disabled || !el('audio-source').hidden)
            return 'audio only';
          showFlow('stopped',{selected:recorded,audio:{...audio,mask:1,duration_ms:9000}});
          if (!el('audio-source').hidden || document.querySelectorAll('.caption-play').length!==1 || sent.length!==count)
            return 'track boundaries or autoplay';
          showFlow('idle',{audio:{supported:true}});
          if (el('enable-audio').checked) return 'new session';
          return 'ok';
        })()
        """) as? String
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
          route.click();
          if (menu.hidden || menu.querySelector('button:enabled') || el('speech-language').value!=='auto' ||
              menu.querySelector('[data-mode=auto]').getAttribute('aria-pressed')!=='true') return 'active lock';
          document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));
          if (!menu.hidden) return 'escape';
          const first=captions[0], second={...first,id:'next',at_ms:6000};
          const list=el('caption-list');
          show('live',[first,second]);
          const last=list.lastElementChild;
          for (const change of [{speaker:null},{source:'microphone'},{at_ms:24000},{status:'uncertain'}]) {
            show('live',[first,{...second,...change}]);
            if (last!==list.lastElementChild || last.classList.contains('continued')) return 'unsafe merge';
          }
          show('live',[first,{...second,korean:'화면이 보이시나요?'}]);
          if (last.querySelector('.caption-change') || last.querySelector('time').title!=='정정됨') return 'deletion';
          show('live',[first,{...second,korean:'자료가 보이시나요?'}]);
          if (!last.querySelector('.caption-change') || !last.classList.contains('continued')) return 'revision';
          show('stopped',[first,second]);
          if (list.classList.contains('tracking') || list.children.length!==2) return 'review';
          return 'ok';
        })()
        """) as? String
    if controls != "ok" {
      print(controls ?? "controls error")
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
    print(
      "\(screens.count * sizes.count * themes.count) flow checks plus recording, bilingual captions and icon/save actions, \(failures) failures"
    )
    exit(failures == 0 ? 0 : 1)
  }
}
// Hosted macOS runners can throttle background WebKit processes during the layout matrix.
let timeout: TimeInterval = ProcessInfo.processInfo.environment["GITHUB_ACTIONS"] == "true" ? 180 : 60
DispatchQueue.main.asyncAfter(deadline: .now() + timeout) {
  print("WebKit timeout")
  exit(1)
}
MainActor.assumeIsolated {
  let test = FlowTest()
  test.view.navigationDelegate = test
  test.view.loadHTMLString(html, baseURL: nil)
  withExtendedLifetime(test) { application.run() }
}
