from pathlib import Path
import subprocess, json, sys, threading
root=Path(sys.argv[1])
ui=Path('ui')
read=lambda p:(ui/p).read_text(encoding='utf8')
html=read('index.html')
for k,v in [('TOKENS','tokens.css'),('STYLE','style.css'),('SCRIPT','app.js')]:
 html=html.replace('/*__CUE_'+k+'__*/',read(v))
html=html.replace('<!--__CUE_SPEAKER_AVATARS__-->',read('speaker-avatars.svg'))
source=Path('support/desktop.py').read_text(encoding='utf8')
source=source.replace('    window.events.shown += listen','''    def probe():
        import time
        for i in range(4):
            time.sleep(3)
            print("EVENTS", window.events.shown.is_set(), window.events.loaded.is_set(), file=sys.stderr)
            if window.events.loaded.is_set():
                print("DOM", window.evaluate_js("[document.title,document.body.innerHTML.length,document.scripts.length,document.documentElement.dataset.desktop,document.readyState,typeof window.cueReceive,typeof window.pywebview?.api?.post]"), file=sys.stderr)
    threading.Thread(target=probe,daemon=True).start()
    window.events.shown += listen''')
source=source.replace('        window.events.shown -= listen','        print("SHOWN",file=sys.stderr)\n        window.events.shown -= listen').replace('            if op == "quit":','            print("COMMAND",op,file=sys.stderr)\n            if op == "quit":')
source=source.replace('            if str(event.Uri)', '            print("NAV",str(event.Uri)[:55],len(str(event.Uri)),file=sys.stderr)\n            if str(event.Uri)')
html=html.replace("<head>", """<head><script>window.onerror=(m,u,l)=>{document.title=m+' @'+l};</script>""")
for mode in ['bundle']:
 print('TEST',mode,flush=True)
 code=source if mode=='bundle' else source.replace('if WINDOWS and (resources / "webview2").is_dir():','if False:')
 p=subprocess.Popen([str(root/'resources/runtime/python.exe'),'-I','-X','utf8','-B','-u','-c',code],stdout=subprocess.PIPE,stdin=subprocess.PIPE)
 p.stdin.write((json.dumps({'op':'init','html':html})+'\n').encode())
 p.stdin.flush()
 def answer(p):
    for line in p.stdout:
        print("RECEIVED",line[:100],flush=True)
        if b'ready' in line:p.stdin.write(b'{"op":"quit"}\n');p.stdin.flush()
 threading.Thread(target=answer,args=(p,),daemon=True).start()
 try:p.wait(10)
 except subprocess.TimeoutExpired:p.kill();p.wait()
 print('return',p.returncode)
