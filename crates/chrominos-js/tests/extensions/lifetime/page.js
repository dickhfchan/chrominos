// Holds the worker busy, or not, for `idle` ms at a time (Chrome: 30 s;
// the unit test shortens it) and reports what became of it. One line per
// case in #out.
async function lifetime(idle) {
  const out = [];
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  let last = await chrome.runtime.sendMessage('ping');
  const ping = async () => { const id = await chrome.runtime.sendMessage('ping'); const r = id === last ? 'same worker' : 'restarted'; last = id; return r; };
  await wait(idle * 1.2);
  out.push('idle: ' + await ping());
  let end = 'open';
  let port = chrome.runtime.connect({ name: 'hold' });
  port.onDisconnect.addListener(() => { end = 'closed:' + JSON.stringify(chrome.runtime.lastError); });
  await wait(idle * 1.3);
  out.push('port held: ' + end + ', ' + await ping());
  let hang = 'pending';
  chrome.runtime.sendMessage('hang').then((r) => { hang = 'resolved'; }, (e) => { hang = 'rejected:' + e.message; });
  await wait(idle * 1.3);
  out.push('message unanswered: ' + hang + ', ' + await ping());
  end = 'open';
  port = chrome.runtime.connect({ name: 'chat' });
  port.onDisconnect.addListener(() => { end = 'closed'; });
  const t = setInterval(() => port.postMessage('x'), idle / 3);
  await wait(idle * 1.5);
  clearInterval(t);
  out.push('port chatting: ' + end + ', ' + await ping());
  port.disconnect();
  return out;
}

// As a page of its own (`page.html#<idle ms>`), the cases run at once.
if (typeof document !== 'undefined' && location.pathname.endsWith('/page.html')) {
  addEventListener('DOMContentLoaded', () => lifetime(Number(location.hash.slice(1)) || 30000).then((out) => { document.getElementById('out').textContent = out.join('\n'); }));
}
