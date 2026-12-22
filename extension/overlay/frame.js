'use strict';

if (parent !== window && location.hash) {
  const port = chrome.runtime.connect({name:'overlay:' + location.hash.slice(1)});
  const box = document.querySelector('main');
  const close = document.querySelector('button');
  const primary = document.getElementById('translation');
  const secondary = document.getElementById('source');
  const voice = document.getElementById('voice');
  const line = makeLine(box, primary, voice);
  const notify = data => parent.postMessage(data,'*');
  let stale, expired, korean;
  const waiting = () => {
    expired = line.data;
    voice.hidden = true;
    captions.updateTranslation(line, '', korean ? '듣는 중…' : 'Listening…', true);
    captions.setText(secondary, '');
  };
  port.onMessage.addListener(({size,opacity,language,target,row}) => {
    korean = (language || chrome.i18n.getUILanguage()).startsWith('ko');
    document.documentElement.lang = korean ? 'ko' : 'en';
    close.ariaLabel = korean ? '닫기' : 'Close';
    box.style.fontSize = Math.min(48,Math.max(14,size)) + 'px';
    box.style.backgroundColor = 'rgb(0 0 0 / ' + opacity + ')';
    if (!row || expired && row.id === expired.id && row.revision === expired.revision) return waiting();
    primary.lang = target || document.documentElement.lang;
    secondary.lang = primary.lang === 'ko' ? 'en' : 'ko';
    if (row.id !== line.data?.id || row.revision !== line.data?.revision) {
      clearTimeout(stale);
      stale = setTimeout(waiting,10000);
    }
    const review = row.final && !row.target_text;
    const fallback = review ? (korean ? '원문 확인' : 'Check original')
      : row.source_text ? '' : (korean ? '듣는 중…' : 'Listening…');
    renderLine(line, row, fallback);
    voice.hidden = !line.speakerValue && line.legacy.hidden;
    captions.setText(secondary, row.source_text === line.translationText ? '' : row.source_text || '');
  });
  const remove = () => {
    clearTimeout(stale);
    captions.clearCaptionHighlight(line);
    box.remove();
    notify({action:'close'});
  };
  port.onDisconnect.addListener(remove);
  close.onclick = () => { port.disconnect(); remove(); };
  new ResizeObserver(() => notify({action:'height',height:box.offsetHeight})).observe(box);
  box.onpointerdown = e => {
    if (e.target === close || !e.isPrimary || e.button !== 0) return;
    box.setPointerCapture(e.pointerId);
    let x = e.screenX, y = e.screenY;
    box.onpointermove = event => {
      notify({action:'drag',dx:event.screenX-x,dy:event.screenY-y});
      x = event.screenX;
      y = event.screenY;
    };
  };
  box.onlostpointercapture = () => { box.onpointermove = null; };
}
