// Records a chrominos-js oracle suite whose cases wait on the GPU (webgpu)
// from Chrome with its GPU, in real time: --dump-dom (js-oracle.py) dumps
// the page before GPU promises settle. Writes the suite's expected.json in
// js-oracle.py's format.
//
//   node scripts/gpu-oracle.mjs webgpu
//
// Needs Node 22+ (built-in WebSocket) and Chrome. Uses a scratch profile,
// removed afterwards.
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const suite = process.argv[2];
const dir = join(dirname(fileURLToPath(import.meta.url)), '..', 'crates', 'chrominos-js', 'tests', suite || '');
let cases;
try {
  cases = readFileSync(join(dir, 'cases.js'), 'utf8');
} catch {
  console.error('usage: node scripts/gpu-oracle.mjs SUITE   (a directory under crates/chrominos-js/tests)');
  process.exit(2);
}
// The same runner as js-oracle.py: every case at once, promises settled.
const RUNNER = `
const show = (v) => JSON.stringify(v === undefined ? '(undefined)' : v) ?? JSON.stringify('(' + typeof v + ')');
Promise.all(CASES.map((src) => {
  let v;
  try {
    v = (0, eval)(src);
  } catch (e) {
    return JSON.stringify('throws ' + e.name);
  }
  return v instanceof Promise ? v.then(show, (e) => JSON.stringify('rejects ' + (e && e.name))) : show(v);
})).then((results) => ({ ua: navigator.userAgent, results }));`;

const CHROME = ['/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', '/usr/bin/google-chrome', '/usr/bin/chromium'];
const chrome = process.env.CHROME_PATH || CHROME.find((p) => { try { return statSync(p).isFile(); } catch { return false; } }) || CHROME[0];
const profile = mkdtempSync(join(tmpdir(), 'gpu-oracle-'));
const proc = spawn(chrome, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--no-first-run', '--lang=en-US', 'about:blank'],
  { stdio: ['ignore', 'ignore', 'pipe'], env: { ...process.env, TZ: 'UTC', LANG: 'en_US.UTF-8' } });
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
  // A file page (a secure context, which WebGPU needs) in the scratch profile.
  const page = join(profile, 'page.html');
  writeFileSync(page, '<!doctype html><meta charset="utf-8"><pre id="out"></pre>');
  const { targetId } = await send('Target.createTarget', { url: 'file://' + page });
  const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
  for (let i = 0; i < 100; i++) {
    const s = await send('Runtime.evaluate', { expression: 'document.readyState', returnByValue: true }, sessionId);
    if (s.result.value === 'complete') break;
    await new Promise((r) => setTimeout(r, 100));
  }
  const r = await send('Runtime.evaluate', { expression: cases + '\n' + RUNNER, awaitPromise: true, returnByValue: true, timeout: 60000 }, sessionId);
  if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails));
  const { ua, results } = r.result.value;
  const out = { chrome: ua, results: results.map((x) => JSON.parse(x)) };
  writeFileSync(join(dir, 'expected.json'), JSON.stringify(out, null, 1) + '\n');
  console.log(`${out.results.length} results from ${ua}`);
} finally {
  ws.close();
  const exited = new Promise((r) => proc.once('exit', r));
  proc.kill();
  await exited;
  rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
}
