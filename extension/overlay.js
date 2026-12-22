// Executed only in the active tab's isolated world. No caption text is
// written into the page, even inside the closed shadow tree.
function injectFrame(src) {
  const controller = new AbortController();
  const {signal} = controller;
  const host = document.createElement('div');
  host.style.cssText = 'all:initial!important;position:fixed!important;top:0!important;left:0!important;z-index:2147483647!important;width:min(92vw,800px)!important;pointer-events:none!important';
  const shadow = host.attachShadow({mode:'closed'});
  const frame = document.createElement('iframe');
  frame.src = src;
  frame.title = 'CueThread';
  frame.style.cssText = 'display:block;width:100%;height:64px;border:none;pointer-events:auto';
  shadow.append(frame);
  let x = .5, y = .88;
  const clamp = n => Math.max(0,Math.min(1,n));
  function position() {
    host.style.setProperty('left', x * (innerWidth - host.offsetWidth) + 'px', 'important');
    host.style.setProperty('top', y * Math.max(0,innerHeight - host.offsetHeight) + 'px', 'important');
  }
  function mount() {
    const parent = document.fullscreenElement || document.documentElement;
    if (host.isConnected) parent.moveBefore(host,null);
    else parent.append(host);
    position();
  }
  const timeout = setTimeout(close, 6000);
  function close() {
    clearTimeout(timeout);
    controller.abort();
    host.remove();
  }
  window.addEventListener('message', e => {
    // Only geometry and teardown cross this boundary.
    if (e.source !== frame.contentWindow || !e.data) return;
    const {action,dx,dy,height} = e.data;
    if (action === 'close') return close();
    if (action === 'height' && Number.isFinite(height)) {
      clearTimeout(timeout);
      frame.style.height = Math.max(40, Math.min(height, innerHeight * .65)) + 'px';
    }
    if (action === 'drag' && Number.isFinite(dx) && Number.isFinite(dy)) {
      x = clamp(x + dx / Math.max(1,innerWidth-host.offsetWidth));
      y = clamp(y + dy / Math.max(1,innerHeight-host.offsetHeight));
    }
    position();
  },{signal});
  window.addEventListener('pagehide', close, {signal,once:true});
  window.addEventListener('resize', position, {signal});
  document.addEventListener('fullscreenchange', mount, {signal});
  mount();
}

export async function mountOverlay(tabId) {
  // A web page may embed its own copy of the public frame. Bind exactly
  // one port to a fresh capability carried in the private frame's fragment.
  const nonce = crypto.randomUUID();
  const src = chrome.runtime.getURL('overlay/frame.html') + '#' + nonce;
  return new Promise((resolve,reject) => {
    const timeout = setTimeout(() => fail(Error('CueThread overlay could not load.')), 5000);
    function cleanup() {
      chrome.runtime.onConnect.removeListener(connected);
      clearTimeout(timeout);
    }
    function fail(error) {
      cleanup();
      reject(error);
    }
    function connected(port) {
      if (port.name !== 'overlay:' + nonce || port.sender.id !== chrome.runtime.id ||
          port.sender.tab?.id !== tabId || !port.sender.frameId ||
          new URL(port.sender.url).pathname !== '/overlay/frame.html') return;
      cleanup();
      resolve(port);
    }
    chrome.runtime.onConnect.addListener(connected);
    chrome.scripting.executeScript({
      target:{tabId}, world:'ISOLATED', func:injectFrame, args:[src]
    }).catch(fail);
  });
}
