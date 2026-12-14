// WebSocket (WebSockets Standard, SRS FR-NET-16) and EventSource (HTML §9.2,
// FR-NET-17) for the Chrome oracle, against the test server on
// 127.0.0.1:47123 (tests/common/ws_server.rs; recorded with
// `cargo run -p chrominos-js --example ws-test-server` running and
// `node scripts/gpu-oracle.mjs websocket`).

const WS = 'ws://127.0.0.1:47123';
const HTTP = 'http://127.0.0.1:47123';
function err(f) { try { f(); return 'ok'; } catch (e) { return e.name + ': ' + e.message; } }
const own = (o) => Object.getOwnPropertyNames(o).sort().join();
const tag = (v) => Object.prototype.toString.call(v);
// Connection cases run one after another: Chrome lets one connection per
// host be in the CONNECTING state at a time (RFC 6455 §4.1).
let queue = Promise.resolve();
const serial = (f) => { const p = queue.then(f); queue = p.catch(() => {}); return p; };
// Opens a socket, runs `steps` on it, and settles with what happened.
function socket(url, protocols, steps = {}, wait = 6000) {
  return serial(() => new Promise((resolve) => {
    const log = [];
    let ws;
    try { ws = protocols === undefined ? new WebSocket(url) : new WebSocket(url, protocols); } catch (e) { resolve('throws ' + e.name); return; }
    const done = () => { clearTimeout(t); resolve(log.join(' | ')); };
    const t = setTimeout(() => { log.push('timeout rs=' + ws.readyState); resolve(log.join(' | ')); }, wait);
    ws.onopen = () => { log.push(`open rs=${ws.readyState} p=${ws.protocol} x=${ws.extensions}`); if (steps.open) steps.open(ws, log); };
    ws.onmessage = async (e) => {
      let d = e.data;
      if (d instanceof ArrayBuffer) d = 'ab[' + [...new Uint8Array(d)] + ']';
      else if (d instanceof Blob) d = 'blob(' + d.size + ')[' + [...new Uint8Array(await d.arrayBuffer())] + ']';
      log.push(`message ${JSON.stringify(d)}`);
      if (steps.message) steps.message(ws, log, e);
    };
    ws.onerror = (e) => log.push(`error ${tag(e)} rs=${ws.readyState}`);
    ws.onclose = (e) => { log.push(`close ${tag(e)} ${e.code} ${JSON.stringify(e.reason)} clean=${e.wasClean} rs=${ws.readyState}`); done(); };
    if (steps.now) steps.now(ws, log);
  }));
}
// Opens an EventSource and settles with its events, until `until` says.
function source(url, until, wait = 4000) {
  return new Promise((resolve) => {
    const log = [];
    const es = new EventSource(url);
    const done = () => { es.close(); clearTimeout(t); resolve(log.join(' | ')); };
    const t = setTimeout(() => { log.push('timeout rs=' + es.readyState); done(); }, wait);
    es.onopen = () => log.push('open rs=' + es.readyState);
    es.onmessage = (e) => { log.push(`message ${JSON.stringify(e.data)} id=${e.lastEventId}`); if (until(e, log)) done(); };
    es.addEventListener('custom', (e) => log.push(`custom ${JSON.stringify(e.data)} id=${e.lastEventId}`));
    es.onerror = () => { log.push('error rs=' + es.readyState); if (until(null, log, es)) done(); };
  });
}

const CASES = [
  // ---- WebSocket's shape.
  "typeof WebSocket", "WebSocket.length", "own(WebSocket.prototype)", "own(WebSocket)",
  "[WebSocket.CONNECTING, WebSocket.OPEN, WebSocket.CLOSING, WebSocket.CLOSED, WebSocket.prototype.CLOSED].join()",
  "tag(WebSocket.prototype)", "Object.getPrototypeOf(WebSocket.prototype) === EventTarget.prototype",
  "(() => { const d = Object.getOwnPropertyDescriptor(WebSocket.prototype, 'url'); return [typeof d.get, d.set, d.enumerable, d.configurable].join(); })()",
  "err(() => WebSocket.prototype.url)",
  // ---- The constructor.
  "err(() => new WebSocket())",
  "err(() => new WebSocket('ftp://127.0.0.1/'))",
  "err(() => new WebSocket('ws://127.0.0.1:47123/#frag'))",
  "err(() => new WebSocket('ws://127.0.0.1:47123/#'))",
  "err(() => new WebSocket('ws://[bad'))",
  "err(() => new WebSocket(WS + '/echo', ['a', 'a']))",
  "err(() => new WebSocket(WS + '/echo', 'a b'))",
  "err(() => new WebSocket(WS + '/echo', ''))",
  "err(() => new WebSocket(WS + '/echo', ['a', 'b c']))",
  "(() => { const w = new WebSocket(HTTP + '/echo?x=1'); w.close(); return w.url; })()",
  "(() => { const w = new WebSocket('https://127.0.0.1:47124/x'); w.close(); return w.url; })()",
  "(() => { const w = new WebSocket(WS + '/echo'); const r = [w.readyState, w.bufferedAmount, w.binaryType, w.protocol, w.extensions].join(); w.close(); return r; })()",
  "(() => { const w = new WebSocket(WS + '/echo'); w.binaryType = 'bogus'; const a = w.binaryType; w.binaryType = 'arraybuffer'; const b = w.binaryType; w.close(); return a + ',' + b; })()",
  "(() => { const w = new WebSocket(WS + '/echo'); const r = err(() => w.send('x')); w.close(); return r; })()",
  "(() => { const w = new WebSocket(WS + '/echo'); const r = err(() => w.send()); w.close(); return r; })()",
  "(() => { const w = new WebSocket(WS + '/echo'); const r = [err(() => w.close(1001)), err(() => w.close(0)), err(() => w.close(70000)), err(() => w.close(2999)), err(() => w.close(5000)), err(() => w.close(1000, 'x'.repeat(124)))]; w.close(); return r.join(' / '); })()",
  "(() => { const w = new WebSocket(WS + '/echo'); const r = err(() => w.close(3000.6, 'é'.repeat(61))); return r + ' rs=' + w.readyState; })()",
  // ---- CloseEvent.
  "tag(new CloseEvent('close'))", "own(CloseEvent.prototype)",
  "(() => { const e = new CloseEvent('close'); return [e.wasClean, e.code, JSON.stringify(e.reason)].join(); })()",
  "(() => { const e = new CloseEvent('x', { wasClean: true, code: 4000, reason: 'r' }); return [e.type, e.wasClean, e.code, e.reason].join(); })()",
  // ---- Connections.
  "socket(WS + '/echo', undefined, { open: (w) => w.send('héllo'), message: (w) => w.close(1000, 'bye') })",
  "socket(WS + '/echo', undefined, { open: (w, log) => { w.send('héllo'); log.push('buffered=' + w.bufferedAmount); }, message: (w, log) => { log.push('buffered=' + w.bufferedAmount); w.close(); } })",
  "socket(WS + '/echo', undefined, { open: (w) => { w.binaryType = 'arraybuffer'; w.send(new Uint8Array([1, 2, 255])); }, message: (w) => w.close(3000) })",
  "socket(WS + '/echo', undefined, { open: (w) => w.send(new Uint8Array([7, 8]).buffer), message: (w) => w.close(4999, 'r') })",
  "socket(WS + '/echo', undefined, { open: (w) => w.send(new Blob(['ab'])), message: (w) => w.close() })",
  "socket(WS + '/echo', undefined, { open: (w) => w.send(new DataView(new Uint8Array([9, 10, 11]).buffer, 1)), message: (w) => w.close() })",
  "socket(WS + '/echo', undefined, { open: (w) => { w.send('a'); w.send('b'); w.send('c'); }, message: (w, log) => { if (log.length === 4) w.close(); } })",
  "socket(WS + '/echo', undefined, { open: (w, log) => { w.close(); log.push('after close rs=' + w.readyState); w.send('late'); log.push('buffered=' + w.bufferedAmount + ' ' + err(() => w.send('x'))); } })",
  "socket(WS + '/close?code=4001&reason=bye%20now')",
  "socket(WS + '/close?code=1000&reason=')",
  "socket(WS + '/drop')",
  "socket(WS + '/reject')",
  "socket(WS + '/bad-accept')",
  "socket('ws://127.0.0.1:1/')",
  "socket(WS + '/proto', ['chat', 'superchat'], { open: (w) => w.close() })",
  "socket(WS + '/proto', 'chat', { open: (w) => w.close() })",
  "socket(WS + '/echo', ['chat'])",
  "socket(WS + '/deflate')",
  "socket(WS + '/ping', undefined, { message: (w) => w.close() })",
  "socket(WS + '/headers', undefined, { message: (w) => w.close() })",
  "socket(WS + '/echo', undefined, { now: (w, log) => { w.close(); log.push('closed while connecting rs=' + w.readyState); } })",
  "socket(WS + '/echo', undefined, { open: (w, log) => { w.close(); w.close(4000); log.push('twice rs=' + w.readyState); } })",
  "serial(() => new Promise((resolve) => { const w = new WebSocket(WS + '/echo'); w.addEventListener('open', () => { w.send('x'); }); w.addEventListener('message', (e) => { resolve([tag(e), e.origin, e.lastEventId, e.source, e.ports.length].join()); w.close(); }); }))",
  // ---- EventSource's shape.
  "typeof EventSource", "EventSource.length", "own(EventSource.prototype)",
  "[EventSource.CONNECTING, EventSource.OPEN, EventSource.CLOSED, EventSource.prototype.CLOSED].join()",
  "err(() => new EventSource())",
  "err(() => new EventSource('http://[bad'))",
  "(() => { const s = new EventSource(HTTP + '/sse-404', { withCredentials: true }); const r = [s.url, s.withCredentials, s.readyState].join(); s.close(); return r + ',' + s.readyState; })()",
  // ---- EventSource streams.
  "source(HTTP + '/sse', (e) => e && /resumed/.test(e.data))",
  "source(HTTP + '/sse-404', (e, log, es) => !e)",
  "source(HTTP + '/sse-plain', (e, log, es) => !e)",
  "source(HTTP + '/sse-utf8', () => true)",
  "new Promise((resolve) => { const s = new EventSource(HTTP + '/sse'); s.onmessage = (e) => { resolve([tag(e), e.origin, e.type, s.readyState].join()); s.close(); }; })",
];
