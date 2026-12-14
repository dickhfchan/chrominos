// The ports comparison's content script (ADR-0066): the cases run once
// the page is idle; their results go in #out, one per line.
chrome.runtime.onConnect.addListener((port) => {
  if (port.name === 'from-bg') port.postMessage([Object.keys(port.sender).sort().join(','), port.sender.id === chrome.runtime.id, String(port.sender.url).replace(/[a-p]{32}/, 'ID'), String(port.sender.origin).replace(/[a-p]{32}/, 'ID'), typeof port.sender.tab, typeof port.sender.frameId].join(' '));
  if (port.name === 'echo-cs') port.onMessage.addListener((m) => port.postMessage('cs:' + JSON.stringify(m)));
});
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const done = (out) => { document.getElementById('out').textContent = out.join('\n'); };

async function multi() {
  const out = [];
  const p = chrome.runtime.connect({ name: 'multi' });
  const t0 = performance.now();
  p.onMessage.addListener((m) => out.push('msg=' + JSON.stringify(m)));
  p.postMessage('hi');
  const r = await new Promise((res) => { p.onDisconnect.addListener(() => res('fired:' + (performance.now() - t0 > 250 ? 'late' : 'early') + ':' + JSON.stringify(chrome.runtime.lastError))); setTimeout(() => res('timeout'), 1500); });
  out.push('multi=' + r);
  const q = chrome.runtime.connect({ name: 'echo' });
  const got = [];
  q.onMessage.addListener((m) => got.push(JSON.stringify(m)));
  q.postMessage('both');
  await wait(300);
  out.push('echo2=' + got.sort().join('|'));
  q.disconnect();
  done(out);
}

async function cases() {
  const out = [];
  const log = (s) => out.push(s);
  const errText = (err) => err.constructor.name + ':' + err.message;
  {
    const p = chrome.runtime.connect({ name: 'echo' });
    log('keys=' + Object.keys(p).join(',') + ' proto=' + Object.getOwnPropertyNames(Object.getPrototypeOf(p)).sort().join(','));
    log('name=' + JSON.stringify(p.name) + ' sender=' + typeof p.sender + ' events=' + typeof p.onMessage.addListener + typeof p.onMessage.hasListeners + typeof p.onDisconnect.removeListener);
    const got = [];
    p.onMessage.addListener((m, port) => got.push(JSON.stringify(m) + ':' + (port === p)));
    p.postMessage({ a: 1 }); p.postMessage('two'); p.postMessage([1, null]);
    for (let i = 0; i < 50 && got.length < 3; i++) await wait(20);
    log('echo=' + got.join('|'));
    let fired = false;
    p.onDisconnect.addListener(() => { fired = true; });
    p.disconnect();
    await wait(100);
    log('own-disconnect-fires=' + fired);
    try { p.postMessage(1); log('post-after-disconnect=ok'); } catch (err) { log('post-after-disconnect!' + errText(err)); }
    try { p.disconnect(); log('disconnect-twice=ok'); } catch (err) { log('disconnect-twice!' + errText(err)); }
  }
  { const p = chrome.runtime.connect(); log('unnamed=' + JSON.stringify(p.name)); p.disconnect(); }
  {
    const p = chrome.runtime.connect({ name: 'hangup' });
    const r = await new Promise((res) => p.onDisconnect.addListener((port) => res('fired:' + (port === p) + ':' + JSON.stringify(chrome.runtime.lastError))));
    log('hangup=' + r);
    try { p.postMessage(1); log('post-after-remote=ok'); } catch (err) { log('post-after-remote!' + errText(err)); }
  }
  { const p = chrome.runtime.connect({ name: 'sender' }); const m = await new Promise((res) => p.onMessage.addListener(res)); log('sender=' + m); p.disconnect(); }
  {
    const vals = { undef: undefined, nul: null, nan: NaN, inf: Infinity, date: new Date(0), objundef: { a: undefined, b: 1 }, arrundef: [undefined], re: /x/, map: new Map([[1, 2]]), str: 'str', zero: 0, fls: false, tj: { toJSON() { return 'tj'; } }, nested: { a: [1, { b: 'c' }] } };
    for (const [k, v] of Object.entries(vals)) {
      const p = chrome.runtime.connect({ name: 'echo' });
      const r = await new Promise((res) => { p.onMessage.addListener((m) => res('got ' + (m === undefined ? 'undefined' : JSON.stringify(m)))); p.onDisconnect.addListener(() => res('disc ' + JSON.stringify(chrome.runtime.lastError))); try { p.postMessage(v); } catch (err) { res('throw ' + err.message); } setTimeout(() => res('timeout'), 1000); });
      log(k + '=' + r);
      p.disconnect();
    }
    const p = chrome.runtime.connect({ name: 'echo' });
    for (const [k, f] of [['fn', () => p.postMessage(() => 1)], ['sym', () => p.postMessage(Symbol('s'))], ['cyc', () => { const c = {}; c.c = c; p.postMessage(c); }], ['none', () => p.postMessage()]]) {
      try { f(); log(k + '=ok'); } catch (err) { log(k + '!' + errText(err)); }
    }
    p.disconnect();
  }
  { const p = chrome.runtime.connect({ name: 'watch' }); await wait(100); p.disconnect(); await wait(200); log('bg-saw=' + await chrome.runtime.sendMessage('watch-log')); }
  for (const args of [[123], [{ name: 5 }], [{ name: 1.5 }], [{ name: true }], ['notanid'], [{ nme: 'x' }], [null], [undefined, { name: 'u' }], [{ name: 'a', includeTlsChannelId: true }], [chrome.runtime.id, { name: 'own' }], ['abcdefghijklmnopabcdefghijklmnop'], ['a', {}, 3]]) {
    const shown = JSON.stringify(args).replace(chrome.runtime.id, 'ID');
    try {
      const p = chrome.runtime.connect(...args);
      log('args ' + shown + '=' + JSON.stringify(p.name));
      await new Promise((r) => { p.onDisconnect.addListener(() => { log('  disc ' + JSON.stringify(chrome.runtime.lastError)); r(); }); setTimeout(r, 300); });
      p.disconnect();
    } catch (err) { log('args ' + shown + '!' + errText(err)); }
  }
  { const p = chrome.runtime.connect({ name: 'greet' }); const m = await new Promise((res) => { p.onMessage.addListener(res); setTimeout(() => res('none'), 1000); }); log('greet=' + JSON.stringify(m)); p.disconnect(); }
  { const p = chrome.runtime.connect({ name: 'throw' }); let d = 'no'; p.onDisconnect.addListener(() => { d = 'yes'; }); p.postMessage(1); await wait(200); log('bg-throw-disconnects=' + d); p.disconnect(); }
  {
    const p = chrome.runtime.connect({ name: 'echo' });
    p.onMessage.addListener(() => { throw new Error('cs-boom'); });
    let d = 'no'; p.onDisconnect.addListener(() => { d = 'yes'; });
    p.postMessage(1); await wait(200); log('cs-throw-disconnects=' + d);
    try { p.postMessage(2); log('cs-throw-post=ok'); } catch (err) { log('cs-throw-post!' + errText(err)); }
    p.disconnect();
  }
  for (const line of await chrome.runtime.sendMessage('go-bg')) log(line);
  done(out);
}

// The tab closes once #stage says so; the worker's port hears it.
async function close() {
  await chrome.runtime.sendMessage('arm-close');
  document.getElementById('stage').textContent = 'armed';
  for (;;) {
    const log = await chrome.runtime.sendMessage('close-log');
    if (log) return done([log]);
    await wait(50);
  }
}

if (location.hash === '#multi') multi(); else if (location.hash === '#close') close(); else cases();
