#!/usr/bin/env python3
"""Which CSS real pages use that Chrominos's parser drops.

For each URL, headless Chrome loads the page, and every stylesheet it
loaded is parsed again by Chrome into rules: what comes out is what Chrome
accepts. Each declaration and selector goes to the `gaps` example of
chrominos-css, which prints those that parse to nothing here.

Usage: css-gaps.py OUT_DIR URL...   (stdlib only; needs a release build of
the example: cargo build --release -p chrominos-css --example gaps)
"""
import base64, collections, json, os, socket, struct, subprocess, sys, tempfile, time, urllib.request
from urllib.parse import urlsplit

CHROME = os.environ.get('CHROME_PATH', '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome')
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PORT = 9348

class Cdp:
    def __init__(self, port, path):
        self.s = socket.create_connection(('127.0.0.1', port), timeout=90)
        key = base64.b64encode(os.urandom(16)).decode()
        self.s.sendall(f'GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n'.encode())
        self.buf = b''
        while b'\r\n\r\n' not in self.buf: self.buf += self.s.recv(4096)
        self.buf = self.buf.split(b'\r\n\r\n', 1)[1]
        self.n, self.events = 0, []
    def _send(self, obj):
        data = json.dumps(obj).encode(); mask = os.urandom(4)
        n = len(data)
        hdr = bytes([0x81]) + (bytes([0x80 | n]) if n < 126 else bytes([0xfe]) + struct.pack('>H', n) if n < 65536 else bytes([0xff]) + struct.pack('>Q', n))
        self.s.sendall(hdr + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))
    def _need(self, n):
        while len(self.buf) < n:
            more = self.s.recv(1 << 20)
            if not more: raise EOFError
            self.buf += more
    def _recv(self):
        out = b''
        while True:
            self._need(2); fin, op, b1 = self.buf[0] & 0x80, self.buf[0] & 0xf, self.buf[1] & 0x7f; off = 2
            if b1 == 126: self._need(4); n = struct.unpack('>H', self.buf[2:4])[0]; off = 4
            elif b1 == 127: self._need(10); n = struct.unpack('>Q', self.buf[2:10])[0]; off = 10
            else: n = b1
            self._need(off + n); out += self.buf[off:off + n]; self.buf = self.buf[off + n:]
            if fin and op in (0, 1): return json.loads(out)
            if fin: out = b''
    def call(self, method, params=None):
        self.n += 1; self._send({'id': self.n, 'method': method, 'params': params or {}})
        while True:
            m = self._recv()
            if m.get('id') == self.n: return m.get('result', {})
            self.events.append(m)
    def pump(self, seconds):
        end = time.time() + seconds
        self.s.settimeout(0.5)
        while time.time() < end:
            try: self.events.append(self._recv())
            except (socket.timeout, TimeoutError): pass
        self.s.settimeout(90)

# Chrome parses each sheet's text again and lists what it kept.
WALK = r'''(texts => { const D = new Map(), S = new Map(), A = new Map(); let rules = 0;
 const bump = (m, k) => m.set(k, (m.get(k) || 0) + 1);
 const split = t => { const out = []; let depth = 0, q = '', cur = ''; for (const c of t) { if (q) { if (c === q) q = ''; } else if (c === '"' || c === "'") q = c; else if (c === '(') depth++; else if (c === ')') depth--; else if (c === ';' && depth === 0) { out.push(cur); cur = ''; continue; } cur += c; } out.push(cur); return out.map(s => s.trim()).filter(Boolean); };
 const walk = list => { for (const r of list) { rules++; const name = r.constructor.name; bump(A, name);
   if (r.selectorText !== undefined && name === 'CSSStyleRule') bump(S, r.selectorText);
   if (r.style && name === 'CSSStyleRule') for (const d of split(r.style.cssText)) bump(D, d.replace(/\s*!important$/, ''));
   if (r.cssRules) walk(r.cssRules); } };
 for (const t of texts) { try { const s = new CSSStyleSheet(); s.replaceSync(t); walk(s.cssRules); } catch (e) {} }
 return JSON.stringify({ rules, at: [...A], decls: [...D], sels: [...S] }); })'''

def collect(url):
    profile = tempfile.mkdtemp(prefix='css-gaps-')
    chrome = subprocess.Popen([CHROME, '--headless=new', f'--remote-debugging-port={PORT}', f'--user-data-dir={profile}', '--no-first-run', '--window-size=1200,774', 'about:blank'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            try: tabs = json.load(urllib.request.urlopen(f'http://127.0.0.1:{PORT}/json')); break
            except OSError: time.sleep(0.1)
        tab = next(t for t in tabs if t['type'] == 'page')
        c = Cdp(PORT, '/' + tab['webSocketDebuggerUrl'].split('/', 3)[3])
        c.call('Page.enable'); c.call('DOM.enable'); c.call('CSS.enable')
        c.call('Page.navigate', {'url': url})
        c.pump(12)
        ids = [e['params']['header']['styleSheetId'] for e in c.events if e.get('method') == 'CSS.styleSheetAdded']
        texts = []
        for i in ids:
            t = c.call('CSS.getStyleSheetText', {'styleSheetId': i}).get('text')
            if t: texts.append(t)
        r = c.call('Runtime.evaluate', {'expression': WALK + '(' + json.dumps(texts) + ')', 'returnByValue': True})
        title = c.call('Runtime.evaluate', {'expression': 'location.host + location.pathname', 'returnByValue': True}).get('result', {}).get('value')
        return json.loads(r['result']['value']), len(texts), sum(map(len, texts)), title
    finally:
        chrome.terminate(); chrome.wait()

def main():
    out_dir, urls = sys.argv[1], sys.argv[2:]
    os.makedirs(out_dir, exist_ok=True)
    gaps = os.path.join(ROOT, 'target/release/examples/gaps')
    for url in urls:
        host = urlsplit(url).netloc
        try: data, sheets, size, landed = collect(url)
        except Exception as e:
            print(f'{host}: failed ({type(e).__name__})'); continue
        lines = [f'D\t{n}\t{d}' for d, n in data['decls'] if '\n' not in d] + [f'S\t{n}\t{s}' for s, n in data['sels'] if '\n' not in s]
        dropped = subprocess.run([gaps], input='\n'.join(lines), capture_output=True, text=True).stdout.splitlines()
        json.dump({'url': url, 'landed': landed, 'sheets': sheets, 'bytes': size, 'rules': data['rules'], 'at': data['at'], 'decls': len(data['decls']), 'sels': len(data['sels']),
                   'decl_uses': sum(n for _, n in data['decls']), 'dropped': dropped}, open(os.path.join(out_dir, host + '.json'), 'w'))
        dd = [l for l in dropped if l.startswith('D')]; ds = [l for l in dropped if l.startswith('S')]
        print(f'{host}: landed {landed}; {sheets} sheets, {size // 1024} KB, {data["rules"]} rules; declarations {len(data["decls"])} distinct, {len(dd)} dropped; selectors {len(data["sels"])} distinct, {len(ds)} dropped', flush=True)

main()
