// The ports comparison's background worker (ADR-0066): answers the
// content script's ports by name, and runs the tabs.connect cases when
// asked.
const watchLog = [];
chrome.runtime.onConnect.addListener((port) => {
  if (port.name === 'echo' || port.name === '') port.onMessage.addListener((m, p) => p.postMessage(m));
  else if (port.name === 'hangup') setTimeout(() => port.disconnect(), 50);
  else if (port.name === 'sender') {
    const s = port.sender;
    port.postMessage([Object.keys(port).sort().join(','), Object.keys(s).sort().join(','), typeof s.tab, s.frameId, s.url.replace(/.*portpage/, '…'), s.origin, s.documentLifecycle, typeof s.documentId, s.documentId.length, s.id === chrome.runtime.id, s.tab && s.tab.id > 0].join(' '));
  } else if (port.name === 'watch') port.onDisconnect.addListener((p) => watchLog.push('disc:' + (p === port) + ':' + JSON.stringify(chrome.runtime.lastError)));
  else if (port.name === 'greet') port.postMessage('hello');
  else if (port.name === 'multi') setTimeout(() => port.disconnect(), 50);
  else if (port.name === 'throw') port.onMessage.addListener(() => { throw new Error('bg-boom'); });
});

async function tabCases(tab) {
  const out = [];
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  const disc = (p, ms = 1000) => new Promise((res) => { p.onDisconnect.addListener(() => res('fired:' + JSON.stringify(chrome.runtime.lastError))); setTimeout(() => res('timeout'), ms); });
  {
    const p = chrome.tabs.connect(tab, { name: 'from-bg' });
    out.push('tc name=' + p.name + ' sender=' + typeof p.sender + ' keys=' + Object.keys(p).sort().join(','));
    out.push('cs-saw=' + await new Promise((res) => { p.onMessage.addListener(res); setTimeout(() => res('none'), 1000); }));
    p.disconnect();
  }
  { const p = chrome.tabs.connect(tab, { name: 'echo-cs' }); const got = []; p.onMessage.addListener((m) => got.push(m)); p.postMessage({ z: 1 }); await wait(300); out.push('echo-cs=' + got.join('|')); p.disconnect(); }
  { const p = chrome.tabs.connect(tab); out.push('tc-unnamed=' + JSON.stringify(p.name)); p.disconnect(); }
  out.push('badtab=' + await disc(chrome.tabs.connect(999999)));
  out.push('badframe=' + await disc(chrome.tabs.connect(tab, { frameId: 7 })));
  { const p = chrome.tabs.connect(tab, { frameId: 0, name: 'stay' }); out.push('frame0=' + await disc(p, 300)); p.disconnect(); }
  out.push('self=' + await disc(chrome.runtime.connect({ name: 'self' })));
  for (const args of [['x'], [], [tab, 'n'], [tab, { name: 3 }], [tab, { documentId: 'nope' }]]) {
    const shown = JSON.stringify(args).replace(String(tab), 'T');
    try { const p = chrome.tabs.connect(...args); out.push('tabs-args ' + shown + '=' + await disc(p, 300)); p.disconnect(); } catch (e) { out.push('tabs-args ' + shown + '!' + e.constructor.name + ':' + e.message); }
  }
  return out;
}

// A port into the asking tab, for when that tab closes.
const closeLog = [];
chrome.runtime.onMessage.addListener((m, sender, reply) => {
  if (m === 'watch-log') reply(watchLog.join(','));
  if (m === 'arm-close') chrome.tabs.connect(sender.tab.id, { name: 'stay' }).onDisconnect.addListener(() => closeLog.push('tab-closed=fired:' + JSON.stringify(chrome.runtime.lastError)));
  if (m === 'close-log') reply(closeLog.join(','));
  if (m === 'go-bg') { tabCases(sender.tab.id).then(reply); return true; }
  return undefined;
});
