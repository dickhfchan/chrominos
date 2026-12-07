// Records which UI Events / Pointer Events Chrome fires for real mouse
// input (DevTools Input.dispatchMouseEvent), step by step, for the
// expectations of chrominos-js's pointer test (FR-INPUT-1).
//
//   node scripts/pointer-oracle.mjs
//
// Needs Node 22+ (built-in WebSocket) and Chrome. Prints one line of
// events per step.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CHROME = ['/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', '/usr/bin/google-chrome', '/usr/bin/chromium'];

// The same listeners as the test, over boxes at known places: #a at
// x 0–20, #b at x 20–40, both 10px high, in #p.
const PAGE = `<!doctype html><body style="margin:0">
<div id=p style="position:absolute;left:0;top:0;width:40px;height:10px"><span id=a style="position:absolute;left:0;width:20px;height:10px">a</span><span id=b style="position:absolute;left:20px;width:20px;height:10px">b</span></div>
<script>
  window.out = '';
  const [p, a, b] = ['p', 'a', 'b'].map((id) => document.getElementById(id));
  const name = (n) => (n && n.id) || (n === document.body ? 'body' : n ? n.nodeName : 'null');
  for (const t of ['pointerover', 'pointerenter', 'pointerout', 'pointerleave', 'mouseover', 'mouseenter', 'mouseout', 'mouseleave',
    'pointermove', 'mousemove', 'pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'dblclick']) {
    for (const el of [p, a, b]) el.addEventListener(t, (e) => {
      if (e.currentTarget !== e.target && !/enter|leave/.test(t)) return;
      let s = t + '@' + name(e.currentTarget);
      if (/over|out|enter|leave/.test(t)) s += '<' + name(e.relatedTarget);
      if (/move/.test(t)) s += ':' + e.buttons + ',' + e.movementX;
      if (/down|up|click/.test(t) && !/pointer/.test(t)) s += '#' + e.detail;
      if (!e.isTrusted) s += '!untrusted';
      window.out += s + ' ';
    });
  }
</script>`;

const STEPS = [
  ['move to a', [{ type: 'mouseMoved', x: 5, y: 5 }]],
  ['move to b', [{ type: 'mouseMoved', x: 25, y: 5 }]],
  ['press on b', [{ type: 'mousePressed', x: 25, y: 5, button: 'left', buttons: 1, clickCount: 1 }]],
  ['drag to a', [{ type: 'mouseMoved', x: 6, y: 5, button: 'left', buttons: 1 }]],
  ['release on a', [{ type: 'mouseReleased', x: 6, y: 5, button: 'left', buttons: 0, clickCount: 1 }]],
  ['double click on a', [
    { type: 'mousePressed', x: 6, y: 5, button: 'left', buttons: 1, clickCount: 1 },
    { type: 'mouseReleased', x: 6, y: 5, button: 'left', buttons: 0, clickCount: 1 },
    { type: 'mousePressed', x: 6, y: 5, button: 'left', buttons: 1, clickCount: 2 },
    { type: 'mouseReleased', x: 6, y: 5, button: 'left', buttons: 0, clickCount: 2 },
  ]],
];

const chrome = CHROME.find((p) => { try { return statSync(p).isFile(); } catch { return false; } }) || CHROME[0];
const profile = mkdtempSync(join(tmpdir(), 'pointer-oracle-'));
const proc = spawn(chrome, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--no-first-run', 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
const wsUrl = await new Promise((resolve, reject) => {
  let err = '';
  proc.stderr.on('data', (d) => {
    err += d;
    const m = /DevTools listening on (ws:\/\/\S+)/.exec(err);
    if (m) resolve(m[1]);
  });
  proc.on('exit', () => reject(new Error('Chrome exited: ' + err)));
});

const ws = new WebSocket(wsUrl);
await new Promise((r) => ws.addEventListener('open', r, { once: true }));
let next = 0;
const pending = new Map();
ws.addEventListener('message', (m) => {
  const msg = JSON.parse(m.data);
  if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
});
const send = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
  const id = ++next;
  pending.set(id, (msg) => (msg.error ? reject(new Error(method + ': ' + msg.error.message)) : resolve(msg.result)));
  ws.send(JSON.stringify({ id, method, params, sessionId }));
});

try {
  const { targetId } = await send('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
  await send('Page.enable', {}, sessionId);
  const { frameTree } = await send('Page.getFrameTree', {}, sessionId);
  await send('Page.setDocumentContent', { frameId: frameTree.frame.id, html: PAGE }, sessionId);
  const evalJs = async (expr) => (await send('Runtime.evaluate', { expression: expr, returnByValue: true }, sessionId)).result.value;
  for (const [label, events] of STEPS) {
    for (const e of events) await send('Input.dispatchMouseEvent', e, sessionId);
    const text = await evalJs("(() => { const t = window.out.trim(); window.out = ''; return t; })()");
    console.log(`${label}: ${text}`);
  }
} finally {
  ws.close();
  const exited = new Promise((r) => proc.once('exit', r));
  proc.kill();
  await exited;
  rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
}
