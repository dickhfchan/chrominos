// Platform API cases for the Chrome oracle (scripts/js-oracle.py platform):
// events laid out as Web IDL places them (members on prototypes), event
// handler content attributes, Web Crypto, the worker global, ProgressEvent
// and DOMRect. Cases may return
// promises: their settled values are compared.

function err(f) { try { f(); return 'ok'; } catch (e) { return e.name; } }
const own = (o) => Object.getOwnPropertyNames(o).sort().join();
const enc = (s) => new TextEncoder().encode(s);
const hex = (b) => [...new Uint8Array(b)].map((x) => x.toString(16).padStart(2, '0')).join('');
const hmacKey = (hash = 'SHA-256', extractable = true) => crypto.subtle.importKey('raw', enc('key'), { name: 'HMAC', hash }, extractable, ['sign', 'verify']);
const pbkdf2Key = () => crypto.subtle.importKey('raw', enc('password'), 'PBKDF2', false, ['deriveBits', 'deriveKey']);
const aesKey = (bits) => crypto.subtle.importKey('raw', new Uint8Array(bits / 8).fill(1), 'AES-GCM', true, ['encrypt', 'decrypt']);
const FOX = 'The quick brown fox jumps over the lazy dog';
// An element with handler attribute `name` set to `src`.
const withHandler = (tag, name, src) => { const e = document.createElement(tag); e.setAttribute(name, src); return e; };
// Evaluates `src` in a new dedicated worker and settles with its answer.
function inWorker(src) {
  const body = `let r; try { r = (0, eval)(${JSON.stringify(src)}); } catch (e) { r = 'throws ' + e.name; }
    Promise.resolve(r).then((v) => postMessage(v === undefined ? '(undefined)' : v), (e) => postMessage('rejects ' + (e && e.name)));`;
  return new Promise((resolve) => {
    const w = new Worker(URL.createObjectURL(new Blob([body], { type: 'text/javascript' })));
    w.onmessage = (e) => { resolve(e.data); w.terminate(); };
    w.onerror = () => resolve('worker error');
  });
}

const CASES = [
  // ---- Events: members are prototype accessors; isTrusted is the instance's own.
  "own(Event.prototype)", "own(new Event('x'))", "own(CustomEvent.prototype)", "own(MessageEvent.prototype)", "own(UIEvent.prototype)",
  "own(ErrorEvent.prototype)", "own(ProgressEvent.prototype)", "own(PromiseRejectionEvent.prototype)", "own(FocusEvent.prototype)",
  "[Event.NONE, Event.CAPTURING_PHASE, Event.AT_TARGET, Event.BUBBLING_PHASE, Event.prototype.AT_TARGET].join()",
  "typeof Object.getOwnPropertyDescriptor(Event.prototype, 'type').get", "typeof Object.getOwnPropertyDescriptor(Event.prototype, 'type').set",
  "typeof Object.getOwnPropertyDescriptor(Event.prototype, 'returnValue').set", "typeof Object.getOwnPropertyDescriptor(new Event('x'), 'isTrusted').get",
  "err(() => Event.prototype.type)", "err(() => Event.prototype.bubbles)", "Object.prototype.toString.call(new Event('x'))",
  "(() => { const e = new Event('x'); e.target = 5; e.type = 'y'; return [e.target, e.type].join(); })()",
  "(() => { const e = new Event('x'); return [e.eventPhase, e.composed, e.srcElement, e.composedPath().length, e.returnValue, e.cancelBubble, e.timeStamp >= 0, e.isTrusted].join(); })()",
  "(() => { const e = new Event('x', {cancelable: true}); e.returnValue = false; return [e.defaultPrevented, e.returnValue].join(); })()",
  "(() => { const e = new Event('x'); e.returnValue = false; return [e.defaultPrevented, e.returnValue].join(); })()",
  "(() => { const e = new Event('x'); e.cancelBubble = true; return e.cancelBubble; })()",
  "(() => { const e = new Event('x', {composed: true}); return e.composed; })()",
  "(() => { const e = new Event('x'); e.initEvent('y', true, true); return [e.type, e.bubbles, e.cancelable].join(); })()",
  "(() => { const e = new Event('x'); e.initEvent('y'); return [e.type, e.bubbles, e.cancelable].join(); })()",
  "(() => { const d = document.createElement('div'), s = document.createElement('span'); d.append(s); const r = [];"
    + " d.addEventListener('x', (e) => r.push('d' + e.eventPhase + (e.currentTarget === d) + (e.target === s) + e.composedPath().length + (e.srcElement === s)));"
    + " d.addEventListener('x', (e) => r.push('dc' + e.eventPhase), true); s.addEventListener('x', (e) => r.push('s' + e.eventPhase));"
    + " s.dispatchEvent(new Event('x', {bubbles: true})); return r.join(); })()",
  "(() => { const e = new Event('x'); document.dispatchEvent(e); return [e.eventPhase, e.currentTarget, e.target === document, e.composedPath().length].join(); })()",
  "(() => { const d = document.createElement('div'); let n = 0; d.addEventListener('x', (e) => { e.cancelBubble = true; n++; }); d.addEventListener('x', () => n++); d.dispatchEvent(new Event('x')); return n; })()",
  "(() => { const d = document.createElement('div'); let v; d.addEventListener('x', (e) => { e.preventDefault(); v = e.returnValue; }); return [d.dispatchEvent(new Event('x', {cancelable: true})), v].join(); })()",
  "(() => { const e = new MessageEvent('message', {data: 1, origin: 'o', lastEventId: 'l'}); return [e.data, e.origin, e.lastEventId, e.source, e.ports.length, Array.isArray(e.ports), Object.isFrozen(e.ports)].join(); })()",
  "(() => { const e = new MessageEvent('m'); return [e.data, e.origin, e.lastEventId, e.source, e.ports.length].join('|'); })()",
  "(() => { const e = new MessageEvent('m'); e.initMessageEvent('n', true, true, 2, 'o2', 'id', null, []); return [e.type, e.bubbles, e.data, e.origin, e.lastEventId].join(); })()",
  "(() => { const e = new MessageEvent('m'); return e.ports === e.ports; })()",
  "(() => { const e = new ProgressEvent('progress', {loaded: 5, total: 10, lengthComputable: true}); return [e.type, e.loaded, e.total, e.lengthComputable].join(); })()",
  "(() => { const e = new ProgressEvent('p'); return [e.loaded, e.total, e.lengthComputable, e instanceof Event].join(); })()",
  "(() => { const e = new ErrorEvent('error', {message: 'm', filename: 'f', lineno: 3, colno: 4}); return [e.message, e.filename, e.lineno, e.colno, e.error].join(); })()",
  "(() => { const e = new ErrorEvent('error'); return [e.message, e.filename, e.lineno, e.colno, e.error].join('|'); })()",
  "(() => { const e = new CustomEvent('c'); e.initCustomEvent('d', true, false, 7); return [e.type, e.bubbles, e.detail].join(); })()",
  "(() => { const e = new CustomEvent('c'); return e.detail; })()",
  "(() => { const e = new UIEvent('u', {detail: 3}); return [e.detail, e.view, e.which].join(); })()",
  "(() => { const e = new FocusEvent('focus'); return [e.relatedTarget, e.detail].join(); })()",
  "(() => { const p = Promise.reject(1); p.catch(() => {}); const e = new PromiseRejectionEvent('unhandledrejection', {promise: p, reason: 2}); return [e.promise === p, e.reason].join(); })()",
  "err(() => new PromiseRejectionEvent('x'))", "err(() => new Event())", "err(() => Event('x'))",
  "(() => { const xhr = new XMLHttpRequest(); return [typeof xhr.upload, Object.prototype.toString.call(xhr.upload)].join(); })()",

  // ---- Event handler content attributes (HTML §8.1.8.1)
  "typeof withHandler('div', 'onclick', 'return 1').onclick", "withHandler('div', 'onclick', 'return 1').onclick.name",
  "String(withHandler('div', 'onclick', 'return 1').onclick)", "withHandler('div', 'onclick', 'return 1').onclick.length",
  "(() => { const d = withHandler('div', 'onclick', 'return 1'); return d.onclick === d.onclick; })()",
  "(() => { const d = withHandler('div', 'onclick', 'return 1'); const f = d.onclick; d.setAttribute('onclick', 'return 2'); return [f === d.onclick, d.onclick()].join(); })()",
  "(() => { const d = withHandler('div', 'onclick', 'return 1'); d.removeAttribute('onclick'); return d.onclick; })()",
  "(() => { const d = withHandler('div', 'onclick', 'return 1'); d.onclick = () => 5; return d.onclick() + ' ' + d.getAttribute('onclick'); })()",
  "(() => { const d = withHandler('div', 'onclick', 'return 1'); d.onclick = () => 5; d.setAttribute('onclick', 'return 3'); return d.onclick(); })()",
  "(() => { const d = withHandler('div', 'onclick', 'return 1'); d.onclick = null; return d.onclick; })()",
  "(() => { const d = document.createElement('div'); d.onclick = () => 5; d.setAttribute('onclick', 'return 3'); d.removeAttribute('onclick'); return d.onclick; })()",
  "(() => { let r; const old = window.onerror; window.onerror = () => { r = 'reported'; return true; }; const v = withHandler('div', 'onclick', '}{').onclick; window.onerror = old; return v + ' ' + r; })()",
  "(() => { const d = withHandler('div', 'onclick', 'return [this.id, event.type, typeof getElementById, typeof querySelector, id].join()'); d.id = 'x'; return d.dispatchEvent(new Event('click')) + ' ' + d.onclick(new Event('t')); })()",
  "(() => { const f = document.createElement('form'); f.id = 'F'; const i = withHandler('input', 'onclick', 'return [this.localName, form.id, value, typeof getElementById].join()'); i.value = 'v'; f.append(i); return i.onclick(); })()",
  "(() => { const i = withHandler('input', 'onclick', 'return [typeof form, form].join()'); return i.onclick(); })()",
  "(() => { globalThis.__n = 0; const d = withHandler('div', 'onclick', '__n++'); d.click(); d.click(); return __n; })()",
  "(() => { const a = withHandler('a', 'onclick', 'return false'); const e = new MouseEvent('click', {cancelable: true}); a.dispatchEvent(e); return e.defaultPrevented; })()",
  "(() => { const a = withHandler('a', 'onclick', 'return true'); const e = new MouseEvent('click', {cancelable: true}); a.dispatchEvent(e); return e.defaultPrevented; })()",
  "(() => { const r = []; const d = withHandler('div', 'onclick', 'r.push(1)'); globalThis.r = r; d.addEventListener('click', () => r.push(2)); d.click(); return r.join(); })()",
  "(() => { const f = () => 1; document.body.onload = f; const r = [window.onload === f, document.body.onload === f, document.body.hasAttribute('onload')]; window.onload = null; return r.join(); })()",
  "(() => { document.body.setAttribute('onresize', 'return this === window'); const r = [typeof window.onresize, window.onresize && window.onresize.call(window), String(document.body.onresize === window.onresize)]; document.body.removeAttribute('onresize'); return r.join() + ' ' + window.onresize; })()",
  "(() => { document.body.setAttribute('onerror', 'return 1'); const s = String(window.onerror); document.body.removeAttribute('onerror'); return s; })()",
  "(() => { const d = withHandler('div', 'onload', 'return 1'); return typeof d.onload + ' ' + typeof window.onload; })()",
  "(() => { const d = withHandler('div', 'onfoo', 'return 1'); return typeof d.onfoo; })()",

  // ---- Document collections
  "[document.scripts.length, document.images.length, document.links.length, document.forms.length, document.anchors.length, document.embeds.length, document.plugins.length, document.applets.length].join()",
  "(() => { const d = document.createElement('div'); d.innerHTML = '<form id=f name=n></form><a name=x></a><a href=#y></a><img><embed>'; document.body.append(d); const r = [document.forms.length, document.anchors.length, document.links.length, document.images.length, document.embeds.length, document.forms.namedItem('n') === document.forms[0], document.forms.item(0).id, document.scripts[0].localName]; d.remove(); return r.join(); })()",
  "typeof document.scripts.item + typeof document.scripts.namedItem",
  "(() => { const d = document.createElement('div'); d.innerHTML = '<meta name=greyEnv content=1><p id=p class=c></p><i name=n></i>'; return [d.getElementsByTagName('meta').namedItem('greyEnv').content, d.children.item(1).id, d.children.namedItem('p').localName, d.getElementsByClassName('c').namedItem('p').id, d.children.namedItem('n'), d.children.namedItem('')].join('|'); })()",
  "typeof document.querySelectorAll('p').namedItem",
  "[document, document.body, document.createElement('div'), document.createElement('x-y'), document.createTextNode(''), document.createComment(''), document.createDocumentFragment(), new Headers(), new URLSearchParams(), new Blob([]), new TextEncoder(), new AbortController(), new MessageChannel()].map((o) => Object.prototype.toString.call(o)).join()",

  // ---- Bodies keep their bytes (Fetch §5.2 "extract a body")
  "new Response(new Uint8Array([0, 255, 128, 65])).arrayBuffer().then((b) => [...new Uint8Array(b)].join('.'))",
  "new Response(new Uint8Array([0xc3, 0x28])).text().then((t) => [...t].map((c) => c.charCodeAt(0)).join('.'))",
  "new Response(new Blob([new Uint8Array([1, 254])], {type: 'a/b'})).blob().then((b) => b.size + ' ' + b.type + ' ' + Object.prototype.toString.call(b))",
  "new Response(new Uint8Array([5, 250])).bytes().then((b) => b.constructor.name + ' ' + [...b].join('.'))",
  "[new Response('x'), new Response(new Uint8Array(1)), new Response(new Blob([], {type: 'q/r'})), new Response(new URLSearchParams('a=1'))].map((r) => r.headers.get('content-type')).join()",
  "new Response('é').arrayBuffer().then((b) => [...new Uint8Array(b)].join('.'))",
  "new Response(new Uint8Array([0xef, 0xbb, 0xbf, 0x68])).text().then((t) => t.length + t)",
  "new Response(new Uint8Array([0xef, 0xbb, 0xbf, 0x68])).arrayBuffer().then((b) => b.byteLength)",
  "new Request('https://example.com/', {method: 'POST', body: new Uint8Array([0, 200])}).arrayBuffer().then((b) => [...new Uint8Array(b)].join('.'))",

  // ---- FormData (XHR §5, HTML §4.10.21)
  "(() => { const f = new FormData(); f.append('a', 1); f.append('a', 'x'); f.append('b', 'y'); f.set('a', 'z'); f.append(2, true); return JSON.stringify([...f]) + f.get('a') + f.getAll('a').length + f.has('b') + f.get('q'); })()",
  "(() => { const f = new FormData(); f.append('f', new Blob(['hi'], {type: 't/x'})); f.append('g', new File(['x'], 'n.txt'), 'o.txt'); f.append('h', new Blob([])); const a = f.get('f'), b = f.get('g'), c = f.get('h'); return [a instanceof File, a.name, a.type, a.size, b.name, c.name, c.type].join(); })()",
  "(() => { const f = new FormData(); f.append('a', '1'); f.append('b', '2'); f.append('a', '3'); f.delete('a'); const r = []; f.forEach((v, k, t) => r.push(k + '=' + v + (t === f))); return r.join() + '|' + [...f.keys()] + '|' + [...f.values()]; })()",
  "(() => { const r = []; for (const f of [() => new FormData(document.body), () => new FormData().append('a'), () => new FormData().append('a', 'b', 'c'), () => FormData.prototype.get.call({}, 'a')]) { try { f(); r.push('ok'); } catch (e) { r.push(e.name); } } return r.join(); })()",
  "[Object.prototype.toString.call(new FormData()), typeof FormData.prototype[Symbol.iterator], FormData.prototype[Symbol.iterator] === FormData.prototype.entries, Object.keys(FormData.prototype).join()].join('|')",
  "(() => { const d = document.createElement('div'); d.innerHTML = '<form id=ff><input name=t value=v1><input name=d value=no disabled><input type=checkbox name=c><input type=checkbox name=c2 checked><input type=checkbox name=c3 value=yes checked><input type=radio name=r value=r1><input type=radio name=r value=r2 checked><select name=s><option>o1<option selected value=v2>o2</select><select name=m multiple><option selected>a<option selected>b</select><textarea name=ta>line</textarea><button name=b value=bv>go</button><input type=submit name=sub value=s><input name=\'\' value=x><input type=file name=fi><fieldset disabled><input name=fd value=1></fieldset></form><input form=ff name=outside value=o>'; document.body.append(d); const f = new FormData(d.firstChild); const r = [...f].map(([k, v]) => k + '=' + (typeof v === 'string' ? v : 'File:' + v.name + ':' + v.type)).join('&'); const sub = [...new FormData(d.firstChild, d.querySelector('button'))].map(([k]) => k).join(); d.remove(); return r + '|' + sub; })()",
  "(() => { const f = new FormData(); f.append('a', 'x\\ny\\rz'); f.append('q\"n', '1'); f.append('f', new File(['ab'], 'a\"b.txt', {type: 'text/plain'})); f.append('g', new Blob([new Uint8Array([0, 255])])); const r = new Response(f); const t = r.headers.get('content-type'); const b = t.split('boundary=')[1]; return r.arrayBuffer().then((buf) => [t.replace(b, 'B'), /^----WebKitFormBoundary[A-Za-z0-9]{16}$/.test(b), [...new Uint8Array(buf)].map((c) => c < 32 || c > 126 ? '<' + c + '>' : String.fromCharCode(c)).join('').split(b).join('B')].join('|')); })()",
  "new URLSearchParams(Object.assign(new FormData(), {}) instanceof FormData ? (() => { const f = new FormData(); f.append('a', 'b c'); f.append('d', 'e'); return f; })() : []).toString()",
  "inWorker('typeof FormData')",

  // ---- TextDecoder (Encoding §9.1.1)
  "(() => { const d = new TextDecoder(); return [[0xf0, 0x9f, 0x98], [0xc0, 0xaf], [0xed, 0xa0, 0x80], [0xf4, 0x90, 0x80, 0x80], [0xe2, 0x82, 0x41], [0xef, 0xbb, 0xbf, 0xef, 0xbb, 0xbf, 0x41]].map((b) => [...d.decode(new Uint8Array(b))].map((c) => c.codePointAt(0).toString(16)).join(' ')).join('|'); })()",
  "(() => { const d = new TextDecoder(); return d.decode(new Uint8Array([0xe2, 0x82]), {stream: true}) + '/' + d.decode(new Uint8Array([0xac])) + '/' + d.decode(new Uint8Array([0xe2]), {stream: true}).length + d.decode().length; })()",
  "(() => { try { new TextDecoder('utf-8', {fatal: true}).decode(new Uint8Array([0xff])); return 'no'; } catch (e) { return e.name; } })()",
  "(() => { const d = new TextDecoder('utf-8', {ignoreBOM: true}); return [d.fatal, d.ignoreBOM, d.decode(new Uint8Array([0xef, 0xbb, 0xbf, 0x41])).length, new TextDecoder().fatal].join(); })()",

  // ---- Web Crypto
  "Object.prototype.toString.call(crypto)", "crypto instanceof Crypto", "own(Crypto.prototype)", "own(SubtleCrypto.prototype)", "own(CryptoKey.prototype)",
  "crypto.subtle instanceof SubtleCrypto", "crypto.subtle === crypto.subtle", "Object.prototype.toString.call(crypto.subtle)",
  "err(() => new Crypto())", "err(() => new SubtleCrypto())", "err(() => new CryptoKey())", "Object.keys(crypto).length",
  "err(() => crypto.getRandomValues(new Float32Array(1)))", "err(() => crypto.getRandomValues(new Uint8Array(65537)))",
  "crypto.getRandomValues(new Uint8Array(65536)).length", "/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(crypto.randomUUID())",
  "crypto.subtle.digest('SHA-256', enc('abc')).then(hex)", "crypto.subtle.digest('SHA-1', enc('abc')).then(hex)",
  "crypto.subtle.digest('sha-384', enc('abc')).then(hex)", "crypto.subtle.digest({name: 'SHA-512'}, enc('abc')).then(hex)",
  "crypto.subtle.digest('SHA-256', new Uint8Array(0)).then(hex)", "crypto.subtle.digest('SHA-256', new Uint8Array(enc('xabcx').buffer, 1, 3)).then(hex)",
  "crypto.subtle.digest('SHA-256', new DataView(enc('abc').buffer)).then(hex)", "crypto.subtle.digest('SHA-256', enc('abc').buffer).then((b) => b instanceof ArrayBuffer)",
  "crypto.subtle.digest('MD5', enc('a'))", "crypto.subtle.digest('SHA-256', 'abc')", "crypto.subtle.digest({}, enc('a'))", "crypto.subtle.digest('SHA-256')",
  "hmacKey().then((k) => [k.type, k.extractable, k.usages.join(), JSON.stringify(k.algorithm), Object.prototype.toString.call(k), k.algorithm === k.algorithm, k.usages === k.usages].join('|'))",
  "hmacKey().then((k) => crypto.subtle.sign('HMAC', k, enc(FOX))).then(hex)",
  "hmacKey('SHA-1').then((k) => crypto.subtle.sign({name: 'HMAC'}, k, enc(FOX))).then(hex)",
  "hmacKey('SHA-512').then((k) => crypto.subtle.sign('hmac', k, enc(FOX))).then(hex)",
  "hmacKey().then((k) => crypto.subtle.sign('HMAC', k, enc(FOX)).then((s) => crypto.subtle.verify('HMAC', k, s, enc(FOX))))",
  "hmacKey().then((k) => crypto.subtle.verify('HMAC', k, new Uint8Array(32), enc(FOX)))",
  "hmacKey().then((k) => crypto.subtle.exportKey('raw', k)).then(hex)",
  "hmacKey().then((k) => crypto.subtle.exportKey('jwk', k)).then((j) => JSON.stringify(j))",
  "hmacKey('SHA-256', false).then((k) => crypto.subtle.exportKey('raw', k))",
  "crypto.subtle.importKey('raw', enc('key'), {name: 'HMAC', hash: 'SHA-256'}, true, ['encrypt'])",
  "crypto.subtle.importKey('raw', enc('key'), {name: 'HMAC', hash: 'SHA-256'}, true, [])",
  "crypto.subtle.importKey('raw', enc('key'), {name: 'HMAC'}, true, ['sign'])",
  "crypto.subtle.importKey('raw', new Uint8Array(0), {name: 'HMAC', hash: 'SHA-256'}, true, ['sign'])",
  "crypto.subtle.importKey('spki', enc('key'), {name: 'HMAC', hash: 'SHA-256'}, true, ['sign'])",
  "crypto.subtle.importKey('raw', enc('key'), {name: 'RSA-PSS'}, true, ['sign'])",
  "crypto.subtle.importKey('jwk', {kty: 'oct', k: 'a2V5', alg: 'HS256'}, {name: 'HMAC', hash: 'SHA-256'}, true, ['sign']).then((k) => crypto.subtle.sign('HMAC', k, enc(FOX))).then(hex)",
  "crypto.subtle.importKey('raw', enc('key'), {name: 'HMAC', hash: 'SHA-256'}, true, ['verify', 'sign']).then((k) => k.usages.join())",
  "crypto.subtle.importKey('raw', enc('key'), {name: 'HMAC', hash: 'SHA-256'}, true, ['verify']).then((k) => crypto.subtle.sign('HMAC', k, enc(FOX)))",
  "crypto.subtle.importKey('raw', enc('key'), {name: 'HMAC', hash: {name: 'sha-1'}, length: 24}, true, ['sign']).then((k) => JSON.stringify(k.algorithm))",
  "crypto.subtle.generateKey({name: 'HMAC', hash: 'SHA-512'}, true, ['sign']).then((k) => JSON.stringify(k.algorithm) + ' ' + k.type)",
  "crypto.subtle.generateKey({name: 'HMAC', hash: 'SHA-256'}, true, ['sign']).then((k) => crypto.subtle.exportKey('raw', k)).then((b) => b.byteLength)",
  "aesKey(128).then((k) => [k.type, k.usages.join(), JSON.stringify(k.algorithm)].join('|'))",
  "aesKey(128).then((k) => crypto.subtle.encrypt({name: 'AES-GCM', iv: new Uint8Array(12)}, k, enc('hello'))).then(hex)",
  "aesKey(256).then((k) => crypto.subtle.encrypt({name: 'AES-GCM', iv: new Uint8Array(12).fill(2), additionalData: enc('ad')}, k, enc('hello'))).then(hex)",
  "aesKey(256).then((k) => crypto.subtle.encrypt({name: 'AES-GCM', iv: new Uint8Array(12)}, k, enc(FOX)).then((c) => crypto.subtle.decrypt({name: 'AES-GCM', iv: new Uint8Array(12)}, k, c))).then((p) => new TextDecoder().decode(p))",
  "aesKey(128).then((k) => crypto.subtle.encrypt({name: 'AES-GCM', iv: new Uint8Array(12)}, k, enc('hello')).then((c) => { const b = new Uint8Array(c); b[0] ^= 1; return crypto.subtle.decrypt({name: 'AES-GCM', iv: new Uint8Array(12)}, k, b); }))",
  "aesKey(128).then((k) => crypto.subtle.encrypt({name: 'AES-GCM'}, k, enc('hello')))",
  "aesKey(128).then((k) => crypto.subtle.exportKey('jwk', k)).then((j) => JSON.stringify(j))",
  "crypto.subtle.importKey('raw', new Uint8Array(24), 'AES-GCM', true, ['encrypt'])",
  "crypto.subtle.importKey('raw', new Uint8Array(10), 'AES-GCM', true, ['encrypt'])",
  "crypto.subtle.importKey('raw', new Uint8Array(16), 'AES-GCM', true, ['sign'])",
  "crypto.subtle.importKey('raw', new Uint8Array(16), 'AES-GCM', true, ['decrypt', 'encrypt', 'unwrapKey', 'wrapKey']).then((k) => k.usages.join())",
  "crypto.subtle.generateKey({name: 'AES-GCM', length: 256}, false, ['encrypt']).then((k) => JSON.stringify(k.algorithm) + ' ' + k.extractable)",
  "crypto.subtle.generateKey({name: 'AES-GCM', length: 100}, false, ['encrypt'])",
  "hmacKey().then((k) => crypto.subtle.encrypt({name: 'AES-GCM', iv: new Uint8Array(12)}, k, enc('x')))",
  "pbkdf2Key().then((k) => [k.type, k.extractable, k.usages.join(), JSON.stringify(k.algorithm)].join('|'))",
  "pbkdf2Key().then((k) => crypto.subtle.deriveBits({name: 'PBKDF2', salt: enc('salt'), iterations: 2, hash: 'SHA-1'}, k, 160)).then(hex)",
  "pbkdf2Key().then((k) => crypto.subtle.deriveBits({name: 'pbkdf2', salt: enc('salt'), iterations: 4096, hash: {name: 'SHA-256'}}, k, 256)).then(hex)",
  "pbkdf2Key().then((k) => crypto.subtle.deriveBits({name: 'PBKDF2', salt: new Uint8Array(0), iterations: 1, hash: 'SHA-512'}, k, 8)).then(hex)",
  "pbkdf2Key().then((k) => crypto.subtle.deriveBits({name: 'PBKDF2', salt: enc('s'), iterations: 0, hash: 'SHA-256'}, k, 256))",
  "pbkdf2Key().then((k) => crypto.subtle.deriveBits({name: 'PBKDF2', salt: enc('s'), iterations: 1, hash: 'SHA-256'}, k, 12))",
  "pbkdf2Key().then((k) => crypto.subtle.deriveBits({name: 'PBKDF2', salt: enc('s'), iterations: 1, hash: 'SHA-256'}, k, null))",
  "pbkdf2Key().then((k) => crypto.subtle.deriveBits({name: 'PBKDF2', salt: enc('s'), iterations: 1, hash: 'SHA-256'}, k))",
  "pbkdf2Key().then((k) => crypto.subtle.deriveBits({name: 'PBKDF2', salt: enc('s'), iterations: 1}, k, 256))",
  "pbkdf2Key().then((k) => crypto.subtle.deriveBits({name: 'PBKDF2', salt: enc('s'), iterations: 1, hash: 'MD5'}, k, 256))",
  "pbkdf2Key().then((k) => crypto.subtle.deriveBits({name: 'HKDF', salt: enc('s'), info: enc('i'), hash: 'SHA-256'}, k, 256))",
  "pbkdf2Key().then((k) => crypto.subtle.deriveKey({name: 'PBKDF2', salt: enc('salt'), iterations: 1000, hash: 'SHA-256'}, k, {name: 'AES-GCM', length: 256}, true, ['encrypt']).then((d) => crypto.subtle.exportKey('raw', d))).then(hex)",
  "pbkdf2Key().then((k) => crypto.subtle.deriveKey({name: 'PBKDF2', salt: enc('salt'), iterations: 1000, hash: 'SHA-256'}, k, {name: 'HMAC', hash: 'SHA-384'}, true, ['sign']).then((d) => JSON.stringify(d.algorithm)))",
  "pbkdf2Key().then((k) => crypto.subtle.deriveKey({name: 'PBKDF2', salt: enc('salt'), iterations: 1000, hash: 'SHA-256'}, k, {name: 'AES-GCM', length: 100}, true, ['encrypt']))",
  "pbkdf2Key().then((k) => crypto.subtle.deriveKey({name: 'PBKDF2', salt: enc('salt'), iterations: 1, hash: 'SHA-256'}, k, {name: 'AES-CBC', length: 128}, false, ['sign']))",
  "crypto.subtle.importKey('raw', enc('password'), 'PBKDF2', false, ['deriveBits']).then((k) => crypto.subtle.deriveKey({name: 'PBKDF2', salt: enc('s'), iterations: 1, hash: 'SHA-256'}, k, {name: 'AES-GCM', length: 128}, true, ['encrypt']))",
  "crypto.subtle.importKey('raw', enc('password'), 'PBKDF2', true, ['deriveBits'])",
  "crypto.subtle.importKey('raw', enc('password'), 'PBKDF2', false, ['sign'])",
  "crypto.subtle.importKey('raw', enc('password'), 'PBKDF2', false, [])",
  "crypto.subtle.importKey('jwk', {kty: 'oct', k: 'a2V5'}, 'PBKDF2', false, ['deriveBits'])",
  "pbkdf2Key().then((k) => crypto.subtle.exportKey('raw', k))",
  "pbkdf2Key().then((k) => crypto.subtle.sign('HMAC', k, enc('x')))",
  "crypto.subtle.importKey('raw', new Uint8Array(22).fill(11), 'HKDF', false, ['deriveBits']).then((k) => crypto.subtle.deriveBits({name: 'HKDF', hash: 'SHA-256', salt: new Uint8Array([0,1,2,3,4,5,6,7,8,9,10,11,12]), info: new Uint8Array([240,241,242,243,244,245,246,247,248,249])}, k, 336)).then(hex)",
  "crypto.subtle.importKey('raw', enc('ikm'), 'HKDF', false, ['deriveKey']).then((k) => [JSON.stringify(k.algorithm), k.usages.join()].join('|'))",
  "crypto.subtle.importKey('raw', enc('ikm'), 'HKDF', false, ['deriveBits']).then((k) => crypto.subtle.deriveBits({name: 'HKDF', hash: 'SHA-1', salt: new Uint8Array(0), info: new Uint8Array(0)}, k, 0)).then(hex)",
  "crypto.subtle.importKey('raw', enc('ikm'), 'HKDF', false, ['deriveBits']).then((k) => crypto.subtle.deriveBits({name: 'HKDF', hash: 'SHA-256', salt: enc('s'), info: enc('i')}, k, 256 * 255 + 8))",
  "crypto.subtle.importKey('raw', enc('ikm'), 'HKDF', false, ['deriveBits']).then((k) => crypto.subtle.deriveBits({name: 'HKDF', hash: 'SHA-256', salt: enc('s')}, k, 256))",
  "crypto.subtle.importKey('raw', enc('ikm'), 'HKDF', false, ['deriveKey']).then((k) => crypto.subtle.deriveKey({name: 'HKDF', hash: 'SHA-512', salt: enc('s'), info: enc('i')}, k, {name: 'HMAC', hash: 'SHA-256', length: 64}, true, ['sign']).then((d) => crypto.subtle.exportKey('raw', d))).then(hex)",
  "crypto.subtle.importKey('raw', enc('ikm'), 'HKDF', false, ['deriveKey']).then((k) => crypto.subtle.deriveKey({name: 'HKDF', hash: 'SHA-256', salt: enc('s'), info: enc('i')}, k, 'PBKDF2', false, ['deriveBits']))",
  "crypto.subtle.importKey('raw', new Uint8Array(16).fill(3), 'AES-CBC', true, ['encrypt', 'decrypt']).then((k) => crypto.subtle.encrypt({name: 'AES-CBC', iv: new Uint8Array(16)}, k, enc(FOX))).then(hex)",
  "crypto.subtle.importKey('raw', new Uint8Array(32).fill(3), 'AES-CBC', true, ['encrypt', 'decrypt']).then((k) => crypto.subtle.encrypt({name: 'AES-CBC', iv: new Uint8Array(16).fill(9)}, k, new Uint8Array(0)).then((c) => crypto.subtle.decrypt({name: 'AES-CBC', iv: new Uint8Array(16).fill(9)}, k, c).then((p) => hex(c) + ' ' + p.byteLength)))",
  "crypto.subtle.importKey('raw', new Uint8Array(16).fill(3), 'AES-CBC', true, ['decrypt']).then((k) => crypto.subtle.decrypt({name: 'AES-CBC', iv: new Uint8Array(16)}, k, new Uint8Array(16)))",
  "crypto.subtle.importKey('raw', new Uint8Array(16).fill(3), 'AES-CBC', true, ['encrypt']).then((k) => crypto.subtle.encrypt({name: 'AES-CBC', iv: new Uint8Array(8)}, k, enc('x')))",
  "crypto.subtle.importKey('raw', new Uint8Array(16).fill(3), 'AES-CBC', true, ['encrypt']).then((k) => crypto.subtle.encrypt({name: 'AES-CBC'}, k, enc('x')))",
  "crypto.subtle.importKey('raw', new Uint8Array(16).fill(3), 'AES-CBC', true, ['encrypt']).then((k) => crypto.subtle.exportKey('jwk', k)).then((j) => j.alg + ' ' + JSON.stringify(k => 0))",
  "crypto.subtle.generateKey({name: 'AES-CBC', length: 128}, true, ['encrypt']).then((k) => JSON.stringify(k.algorithm))",
  "crypto.subtle.importKey('raw', new Uint8Array(16).fill(3), 'AES-CTR', true, ['encrypt', 'decrypt']).then((k) => crypto.subtle.encrypt({name: 'AES-CTR', counter: new Uint8Array(16).fill(255), length: 8}, k, enc(FOX))).then(hex)",
  "crypto.subtle.importKey('raw', new Uint8Array(16).fill(3), 'AES-CTR', true, ['encrypt']).then((k) => crypto.subtle.encrypt({name: 'AES-CTR', counter: new Uint8Array(16), length: 0}, k, enc('x')))",
  "crypto.subtle.importKey('raw', new Uint8Array(16).fill(3), 'AES-CTR', true, ['encrypt']).then((k) => crypto.subtle.encrypt({name: 'AES-CTR', counter: new Uint8Array(16)}, k, enc('x')))",
  "crypto.subtle.importKey('raw', new Uint8Array(16).fill(3), 'AES-CTR', true, ['encrypt']).then((k) => crypto.subtle.exportKey('jwk', k)).then((j) => j.alg)",
  "aesKey(128).then((k) => crypto.subtle.sign('HMAC', k, enc('x')))",

  // ---- DOMRect
  "own(DOMRectReadOnly.prototype)", "own(DOMRect.prototype)", "Object.getPrototypeOf(DOMRect.prototype) === DOMRectReadOnly.prototype",
  "(() => { const r = new DOMRect(1, 2, 3, 4); return [r.x, r.y, r.width, r.height, r.top, r.right, r.bottom, r.left].join(); })()",
  "(() => { const r = new DOMRect(5, 5, -2, -3); return [r.top, r.right, r.bottom, r.left].join(); })()",
  "(() => { const r = new DOMRect(); r.x = 3; r.width = 2; return [r.x, r.right, JSON.stringify(r)].join(' '); })()",
  "(() => { const r = new DOMRectReadOnly(1, 2, 3, 4); r.x = 9; return r.x; })()",
  "JSON.stringify(DOMRect.fromRect({x: 1, width: 2}))", "DOMRect.fromRect() instanceof DOMRect", "DOMRectReadOnly.fromRect() instanceof DOMRect",
  "document.body.getBoundingClientRect() instanceof DOMRect", "Object.prototype.toString.call(document.body.getBoundingClientRect())",
  "document.body.getClientRects()[0] instanceof DOMRect",

  // ---- The worker global
  "inWorker('Object.prototype.toString.call(self)')", "inWorker('Object.prototype.toString.call(navigator)')",
  "inWorker('Object.prototype.toString.call(location)')", "inWorker('navigator instanceof WorkerNavigator && location instanceof WorkerLocation')",
  "inWorker('Object.getOwnPropertyNames(WorkerLocation.prototype).sort().join()')", "inWorker('location.protocol')",
  "inWorker('[\"userAgent\", \"language\", \"languages\", \"onLine\", \"hardwareConcurrency\", \"platform\", \"appVersion\", \"product\", \"appName\", \"appCodeName\", \"deviceMemory\", \"userAgentData\"].map((k) => k in navigator).join()')",
  "inWorker('navigator.userAgent === ' + JSON.stringify(navigator.userAgent))",
  "inWorker('err => 0; [Object.getPrototypeOf(self) === DedicatedWorkerGlobalScope.prototype, Object.getPrototypeOf(DedicatedWorkerGlobalScope.prototype) === WorkerGlobalScope.prototype, Object.getPrototypeOf(WorkerGlobalScope.prototype) === EventTarget.prototype].join()')",
  "inWorker('[\"setTimeout\", \"atob\", \"fetch\", \"importScripts\", \"crypto\", \"navigator\", \"location\", \"self\", \"onerror\", \"performance\", \"postMessage\", \"close\", \"name\", \"onmessage\"].map((k) => k + \":\" + self.hasOwnProperty(k) + WorkerGlobalScope.prototype.hasOwnProperty(k) + DedicatedWorkerGlobalScope.prototype.hasOwnProperty(k)).join()')",
  "inWorker('self instanceof WorkerGlobalScope && self instanceof EventTarget')", "inWorker('typeof WorkerGlobalScope + typeof DedicatedWorkerGlobalScope')",
  "inWorker('[typeof crypto.subtle, typeof Crypto, typeof CryptoKey, typeof ProgressEvent, typeof DOMRect, typeof MessageEvent, typeof Event].join()')",
  "inWorker('crypto.subtle.digest(\"SHA-256\", new TextEncoder().encode(\"abc\")).then((b) => new Uint8Array(b)[0])')",
  "inWorker('Object.prototype.toString.call(new MessageEvent(\"m\")) + typeof new Event(\"x\").composedPath')",
  "inWorker('[self.self === self, globalThis === self, typeof window, typeof document].join()')",
  "Object.prototype.toString.call(window) + ' ' + (window instanceof Window)",

  // ---- Chrome's members pages look for (found by CHROMINOS_API_LOG).
  // window.chrome.
  "typeof chrome", "Object.keys(chrome).sort().join()", "typeof chrome.loadTimes + typeof chrome.csi", "Object.keys(chrome.app).sort().join()",
  "[chrome.app.isInstalled, typeof chrome.app.getDetails, typeof chrome.app.InstallState, chrome.app.InstallState && chrome.app.InstallState.INSTALLED].join()",
  "Object.keys(chrome.loadTimes()).sort().join()", "Object.keys(chrome.csi()).sort().join()",
  // Navigator as an interface: members on the prototype.
  "typeof Navigator", "navigator instanceof Navigator", "Object.prototype.toString.call(navigator)", "Object.keys(navigator).length",
  "['userAgent', 'webdriver', 'plugins', 'languages', 'javaEnabled', 'sendBeacon', 'permissions', 'connection', 'getBattery', 'storage'].map((k) => k + ':' + Navigator.prototype.hasOwnProperty(k)).join()",
  "typeof Object.getOwnPropertyDescriptor(Navigator.prototype, 'userAgent').get", "err(() => new Navigator())", "err(() => Navigator.prototype.userAgent)",
  "navigator.webdriver", "navigator.vendor",
  // Permissions.
  "typeof Permissions + typeof PermissionStatus", "navigator.permissions instanceof Permissions", "Object.prototype.toString.call(navigator.permissions)",
  "navigator.permissions.query({ name: 'geolocation' }).then((s) => [s instanceof PermissionStatus, s instanceof EventTarget, s.name, typeof s.state, s.onchange].join())",
  "navigator.permissions.query({ name: 'bogus' }).then(() => 'resolved', (e) => e.name)", "navigator.permissions.query().then(() => 'resolved', (e) => e.name)",
  // Network information, battery, storage.
  "typeof NetworkInformation", "navigator.connection instanceof NetworkInformation && navigator.connection instanceof EventTarget",
  "['effectiveType', 'rtt', 'downlink', 'saveData'].map((k) => typeof navigator.connection[k]).join()",
  "typeof BatteryManager", "navigator.getBattery().then((b) => [b instanceof BatteryManager, typeof b.level, typeof b.charging, typeof b.chargingTime, typeof b.dischargingTime].join())",
  "navigator.getBattery().then((b) => navigator.getBattery().then((c) => b === c))",
  "typeof StorageManager", "navigator.storage instanceof StorageManager", "navigator.storage.estimate().then((e) => typeof e.quota + typeof e.usage)",
  "navigator.storage.persisted().then((v) => typeof v)",
  // PerformanceObserver.
  "typeof PerformanceObserver", "Array.isArray(PerformanceObserver.supportedEntryTypes) && PerformanceObserver.supportedEntryTypes.includes('mark')",
  "err(() => new PerformanceObserver())", "err(() => PerformanceObserver())", "(() => { const o = new PerformanceObserver(() => {}); return [typeof o.observe, typeof o.disconnect, o.takeRecords().length].join(); })()",
  "err(() => new PerformanceObserver(() => {}).observe())", "err(() => new PerformanceObserver(() => {}).observe({ entryTypes: ['mark'] }))",
  "new Promise((r) => { new PerformanceObserver((l, o) => { r(l.getEntries().map((e) => e.name).join() + ':' + (o instanceof PerformanceObserver)); o.disconnect(); }).observe({ type: 'mark' }); performance.mark('m1'); })",
  // Trusted Types.
  "typeof trustedTypes + typeof TrustedTypePolicyFactory + typeof TrustedHTML + typeof TrustedScript + typeof TrustedScriptURL",
  "trustedTypes instanceof TrustedTypePolicyFactory",
  "(() => { const p = trustedTypes.createPolicy('t1', { createHTML: (s) => s + '!', createScriptURL: (s) => s }); const h = p.createHTML('a'); return [p.name, String(h), h instanceof TrustedHTML, trustedTypes.isHTML(h), trustedTypes.isHTML('a'), err(() => p.createScript('x')), String(p.createScriptURL('u')), JSON.stringify(h)].join(); })()",
  "(() => { const p = trustedTypes.createPolicy('t2', {}); return err(() => p.createHTML('x')); })()",
  "[trustedTypes.emptyHTML instanceof TrustedHTML, String(trustedTypes.emptyHTML), String(trustedTypes.emptyScript), trustedTypes.defaultPolicy].join()",
  "(() => { const d = document.createElement('div'); d.innerHTML = trustedTypes.createPolicy('t3', { createHTML: (s) => s }).createHTML('<b>x</b>'); return d.firstChild.nodeName; })()",
  // Document members.
  "(() => { const f = document.createElement('div'); f.innerHTML = '<input name=nm1><a name=nm1></a><b name=nm2></b>'; document.body.append(f); const r = document.getElementsByName('nm1'); const out = [r.length, r instanceof NodeList, r[0].nodeName].join(); f.remove(); return out + ',' + r.length; })()",
  "document.contentType", "document.prerendering", "typeof document.hasStorageAccess", "document.hasStorageAccess() instanceof Promise",
  // Element members.
  "['div', 'a', 'button', 'input', 'select', 'textarea', 'iframe', 'span', 'summary'].map((t) => document.createElement(t).tabIndex).join()",
  "(() => { const a = document.createElement('a'); a.href = '#'; const d = document.createElement('div'); d.setAttribute('tabindex', '3'); const e = document.createElement('div'); e.tabIndex = -2; const x = document.createElement('div'); x.setAttribute('tabindex', 'z'); return [a.tabIndex, d.tabIndex, e.getAttribute('tabindex'), x.tabIndex].join(); })()",
  "['tabIndex', 'nonce', 'autofocus', 'inert'].map((k) => k + ':' + HTMLElement.prototype.hasOwnProperty(k)).join()",
  "(() => { const d = document.createElement('div'); const a = d.nonce; d.nonce = 'n1'; return [a, d.nonce, d.getAttribute('nonce')].join(); })()",
  "(() => { const i = document.createElement('input'); const f = document.createElement('form'); const a = [i.autocomplete, f.autocomplete]; i.setAttribute('autocomplete', 'OFF'); f.setAttribute('autocomplete', 'bogus'); return a.concat([i.autocomplete, f.autocomplete]).join(); })()",
  "['HTMLInputElement', 'HTMLFormElement', 'HTMLSelectElement', 'HTMLTextAreaElement'].map((c) => window[c].prototype.hasOwnProperty('autocomplete')).join()",
  // Screen.
  "typeof Screen + ' ' + (screen instanceof Screen) + ' ' + Object.prototype.toString.call(screen)",
  "['availLeft', 'availTop', 'availWidth', 'width', 'colorDepth', 'pixelDepth', 'orientation', 'isExtended'].map((k) => typeof screen[k]).join()",
  "[screen.availLeft, screen.availTop, screen.isExtended, Object.keys(screen).length].join()",
  "typeof ScreenOrientation + ' ' + (screen.orientation instanceof ScreenOrientation) + ' ' + screen.orientation.angle",
  // WebKitCSSMatrix: an alias of DOMMatrix.
  "typeof WebKitCSSMatrix + ' ' + (WebKitCSSMatrix === DOMMatrix)",
  // ---- WHATWG Streams.
  "(() => { const log = []; const rs = new ReadableStream({ start(c) { c.enqueue('a'); c.enqueue('b'); c.close(); } }); const r = rs.getReader(); log.push(rs.locked); return r.read().then((x) => { log.push(JSON.stringify(x)); return r.read(); }).then((x) => { log.push(JSON.stringify(x)); return r.read(); }).then((x) => { log.push(JSON.stringify(x)); return log.join(' '); }); })()",
  "(() => { let n = 0; const rs = new ReadableStream({ pull(c) { n++; if (n > 3) c.close(); else c.enqueue(n); } }, { highWaterMark: 0 }); const out = []; const r = rs.getReader(); const step = () => r.read().then(({ value, done }) => { if (done) return out.join() + ' pulls=' + n; out.push(value); return step(); }); return step(); })()",
  "(() => { const rs = new ReadableStream({ start(c) { c.error(new TypeError('boom')); } }); return rs.getReader().read().then(() => 'no', (e) => e.name + ':' + e.message); })()",
  "(() => { const rs = new ReadableStream(); const r = rs.getReader(); let e1; try { rs.getReader(); } catch (e) { e1 = e.name; } r.releaseLock(); return [e1, rs.locked, typeof rs.getReader().read].join(); })()",
  "(() => { const ts = new TransformStream({ transform(ch, c) { c.enqueue(ch.toUpperCase()); }, flush(c) { c.enqueue('!'); } }); const w = ts.writable.getWriter(); w.write('a'); w.write('b'); w.close(); const r = ts.readable.getReader(); const out = []; const step = () => r.read().then(({ value, done }) => done ? out.join('') : (out.push(value), step())); return step(); })()",
  "(() => { const got = []; const ws = new WritableStream({ write(ch) { got.push(ch); }, close() { got.push('closed'); } }); return new ReadableStream({ start(c) { c.enqueue(1); c.enqueue(2); c.close(); } }).pipeTo(ws).then(() => got.join()); })()",
  "(() => new Response(new ReadableStream({ start(c) { c.enqueue(new TextEncoder().encode('he')); c.enqueue(new TextEncoder().encode('llo')); c.close(); } })).text())()",
  "(() => { const r = new Response('xyz'); const b = r.body; return [b instanceof ReadableStream, r.bodyUsed, new Response(null).body].join() + '|' + b.getReader().read().then ? 'ok' : ''; })()",
  "(() => { const r = new Response('xyz'); const rd = r.body.getReader(); return rd.read().then(({ value }) => [value instanceof Uint8Array, value.length, r.bodyUsed].join()); })()",
  "(() => { const rs = new ReadableStream({ start(c) { c.enqueue(new Uint8Array([104, 105, 0xe2, 0x82])); c.enqueue(new Uint8Array([0xac])); c.close(); } }); const out = []; return rs.pipeThrough(new TextDecoderStream()).pipeTo(new WritableStream({ write(s) { out.push(s); } })).then(() => out.join('|')); })()",
  "(() => { const [a, b] = new ReadableStream({ start(c) { c.enqueue('x'); c.enqueue('y'); c.close(); } }).tee(); const all = (s) => { const r = s.getReader(); const o = []; const st = () => r.read().then(({ value, done }) => done ? o.join('') : (o.push(value), st())); return st(); }; return Promise.all([all(a), all(b)]).then((v) => v.join()); })()",
  "(async () => { const out = []; const rs = new ReadableStream({ start(c) { for (const v of 'pqr') c.enqueue(v); c.close(); } }); for await (const v of rs) out.push(v); return out.join() + ' ' + rs.locked + ' ' + typeof ReadableStream.from; })()",
  "(() => { const ws = new WritableStream({}, new CountQueuingStrategy({ highWaterMark: 2 })); const w = ws.getWriter(); const a = w.desiredSize; w.write(1); return [a, w.desiredSize, new ByteLengthQueuingStrategy({ highWaterMark: 8 }).size(new Uint8Array(5)), Object.prototype.toString.call(new ReadableStream())].join(); })()",
  "(() => { const c = new AbortController(); const ws = new WritableStream({ abort(r) { this.r = r; } }); const p = new ReadableStream({ pull() {} }).pipeTo(ws, { signal: c.signal }); c.abort(new Error('stop')); return p.then(() => 'no', (e) => e.message); })()",
  // ---- Compression Streams.
  "(() => { const all = (rs) => new Response(rs).arrayBuffer().then((b) => new Uint8Array(b)); const data = new TextEncoder().encode('hello hello hello hello compression streams'); return Promise.all(['gzip', 'deflate', 'deflate-raw'].map((f) => all(new Blob([data]).stream().pipeThrough(new CompressionStream(f))).then((z) => all(new Blob([z]).stream().pipeThrough(new DecompressionStream(f)))).then((u) => f + ':' + new TextDecoder().decode(u)))).then((r) => r.join('|')); })()",
  "(() => { const all = (rs) => new Response(rs).arrayBuffer().then((b) => [...new Uint8Array(b)]); return all(new Blob([new Uint8Array([1, 2, 3])]).stream().pipeThrough(new CompressionStream('gzip'))).then((z) => [z[0], z[1], z[2], z.length > 18].join()); })()",
  "(() => { let e1, e2; try { new CompressionStream('br'); } catch (e) { e1 = e.name + ': ' + e.message; } try { new DecompressionStream(); } catch (e) { e2 = e.name; } return [e1, e2, typeof CompressionStream.prototype.readable, Object.prototype.toString.call(new CompressionStream('gzip'))].join(' | '); })()",
  "(() => { const w = new DecompressionStream('gzip'); const wr = w.writable.getWriter(); wr.write(new Uint8Array([1, 2, 3, 4])).catch(() => {}); wr.close().catch(() => {}); return new Response(w.readable).arrayBuffer().then(() => 'ok', (e) => e.name); })()",
  // ---- DOMStringMap (dataset): Facebook's bootloader checks `el.dataset instanceof DOMStringMap`.
  "(() => { const d = document.createElement('div'); d.setAttribute('data-foo-bar', 'x'); const r = [d.dataset instanceof DOMStringMap, d.dataset === d.dataset, Object.prototype.toString.call(d.dataset), DOMStringMap.name, DOMStringMap.length, Object.keys(window).includes('DOMStringMap'), Object.keys(d.dataset).join(), 'fooBar' in d.dataset]; try { new DOMStringMap(); } catch (e) { r.push(e.name + ': ' + e.message); } d.dataset.newKey = 5; r.push(d.getAttribute('data-new-key'), JSON.stringify(d.dataset), delete d.dataset.fooBar, d.hasAttribute('data-foo-bar')); return r.join(' | '); })()",
  // ---- A blank <iframe>: a same-origin window at once, with built-ins of its own.
  "(() => { const f = document.createElement('iframe'); const before = [f.contentWindow, f.contentDocument].join(); document.body.appendChild(f); const w = f.contentWindow, d = f.contentDocument; const r = [before, typeof w, d === w.document, w.window === w, w.self === w, w.parent === window, w.top === window, w.frameElement === f, d.defaultView === w, w.Array !== Array, [] instanceof w.Array, w.eval('[] instanceof Array'), w.Function('return this')() === w, typeof w.eval, Object.prototype.toString.call(w), d.documentElement.outerHTML, d.URL, w.location.href, d.readyState, d.title]; f.remove(); r.push(f.contentWindow); return r.join(' '); })()",
  "(() => { window.__pageVar = 1; const f = document.createElement('iframe'); document.body.appendChild(f); const w = f.contentWindow; const r = [typeof w.__pageVar, w.eval('typeof __pageVar + typeof document + typeof setTimeout + typeof fetch + typeof XMLHttpRequest + typeof JSON'), w.JSON !== JSON, w.Object !== Object, w.JSON.stringify({ a: [1] }), new w.Array(3).length, w.Function.prototype.toString.call(w.fetch), w.eval('String(function q(){})')]; const div = w.document.createElement('div'); div.innerHTML = '<b>x</b>'; w.document.body.appendChild(div); r.push(w.document.body.innerHTML, w.document.querySelector('b').textContent, document.querySelectorAll('b').length); f.remove(); delete window.__pageVar; return r.join(' '); })()",
  // ---- Platform functions print as native code; nodes carry no properties of ours.
  "[document.createElement, fetch, HTMLElement, Object.getOwnPropertyDescriptor(Document.prototype, 'cookie').get, setTimeout, navigator.sendBeacon, Function.prototype.toString, Array.prototype.push, addEventListener, XMLHttpRequest.prototype.open, Node.prototype.appendChild, Event, matchMedia].map((f) => Function.prototype.toString.call(f).replace(/\\s+/g, ' ')).join(' | ')",
  "[String(function foo(a) { return a + 1; }), String(() => 1), String(class A {}), (() => { const o = XMLHttpRequest.prototype.open; XMLHttpRequest.prototype.open = function () { return o.apply(this, arguments); }; const r = /native code/.test(XMLHttpRequest.prototype.open); XMLHttpRequest.prototype.open = o; return r; })(), (() => { try { Function.prototype.toString.call({}); return 'ok'; } catch (e) { return e.name; } })()].join(' | ')",
  "[Object.getOwnPropertyNames(document.createElement('div')), Object.getOwnPropertyNames(document.createTextNode('x')), Object.getOwnPropertyNames(document), Object.getOwnPropertySymbols(document.body).length, Object.keys(document.createElement('a')).length, document.createElement.length, document.createElement.name].join('|')",
  // ---- Prototype chains of the document and the window.
  "(() => { const chain = (o, f) => { const r = []; while ((o = Object.getPrototypeOf(o))) r.push(f(o)); return r.join('>'); }; return [chain(document, (o) => o.constructor.name), chain(window, (o) => Object.prototype.toString.call(o)), Object.prototype.toString.call(document), document instanceof HTMLDocument, document instanceof Document, HTMLDocument !== Document, Object.prototype.toString.call(document.implementation.createHTMLDocument('')), typeof Object.getOwnPropertyDescriptor(window, 'location').set, typeof Object.getOwnPropertyDescriptor(document, 'location').get, typeof Object.getOwnPropertyDescriptor(Document.prototype, 'readyState').get, document.readyState, Object.isFrozen(navigator.languages)].join(' '); })()",
  // ---- matchMedia(): a MediaQueryList evaluated against the viewport.
  "(() => { const m = matchMedia('(min-width: 1px)'); return [m.matches, matchMedia('(max-width: 1px)').matches, matchMedia('screen').matches, matchMedia('print').matches, matchMedia('(orientation: landscape)').matches === innerWidth > innerHeight, matchMedia('(prefers-reduced-motion: reduce)').matches, m.media, Object.prototype.toString.call(m), m instanceof MediaQueryList, m instanceof EventTarget, typeof m.addListener, typeof m.removeListener, m.onchange, typeof MediaQueryListEvent, (() => { try { new MediaQueryList(); return 'ok'; } catch (e) { return e.name; } })(), (() => { try { matchMedia(); return 'ok'; } catch (e) { return e.name; } })()].join(' '); })()",
  // ---- :scope in DOM queries is the element the query is called on.
  "(() => { const d = document.createElement('div'); d.innerHTML = '<ul class=l id=u><li class=i>a</li><li class=i><ul class=l><li class=i id=n>b</li></ul></li></ul><p class=i>c</p>'; document.body.appendChild(d); const u = d.querySelector('#u'); const r = [u.querySelectorAll('.i').length, u.querySelectorAll(':scope .l .i').length, u.querySelectorAll(':scope > .i').length, d.querySelectorAll(':scope > .i').length, d.querySelectorAll(':scope .i').length, u.querySelector(':scope .l .i').id, u.matches(':scope'), u.matches(':scope > li'), d.querySelectorAll(':scope').length, document.querySelectorAll(':scope').length, document.querySelector(':scope') === document.documentElement, document.querySelectorAll(':scope > body').length, u.closest(':scope') === u]; d.remove(); return r.join(' '); })()",
  // ---- An inline script inserted by script runs before the insertion returns.
  "(() => { const r = []; const add = (text, where, attrs) => { const s = document.createElement('script'); for (const k in (attrs || {})) s.setAttribute(k, attrs[k]); s.textContent = text; (where || document.head).appendChild(s); return s; }; window.__ins = []; const a = add('__ins.push(\"a\", document.currentScript === document.head.lastChild)'); r.push(__ins.join(), document.currentScript === null || document.currentScript.nodeName); add('var __insVar = 5; this.__insThis = 6; __ins.push(\"nest\"); const n = document.createElement(\"script\"); n.text = \"__ins.push(\\\\\"inner\\\\\")\"; document.head.appendChild(n); __ins.push(\"after\")'); r.push(__ins.join(), window.__insVar, window.__insThis); const e = document.createElement('script'); document.head.appendChild(e); e.appendChild(document.createTextNode('__ins.push(\"late\")')); r.push(__ins[__ins.length - 1]); const d = document.createElement('div'); const ds = add('__ins.push(\"detached\")', d); r.push(__ins[__ins.length - 1]); document.body.appendChild(d); r.push(__ins[__ins.length - 1]); d.remove(); document.body.appendChild(d); r.push(__ins.filter((x) => x === 'detached').length); const h = document.createElement('div'); h.innerHTML = '<script>__ins.push(\"html\")<\\/script>'; document.body.appendChild(h); r.push(__ins.includes('html')); add('__ins.push(\"json\")', null, { type: 'application/json' }); r.push(__ins.includes('json')); let caught = 'none'; const old = window.onerror; window.onerror = (m) => { caught = String(m); return true; }; add('throw new RangeError(\"boom\")'); add('syntax error here('); window.onerror = old; r.push(/SyntaxError/.test(caught), __ins.length); a.textContent = '__ins.push(\"again\")'; r.push(__ins.includes('again')); for (const x of [h, d]) x.remove(); delete window.__ins; return r.join(' | '); })()",
  // ---- <base href> is what relative URLs resolve against.
  "(() => { const r = []; const a = document.createElement('a'); a.setAttribute('href', './web/x?i=0'); const img = document.createElement('img'); img.setAttribute('src', 'p.png'); const f = document.createElement('form'); f.setAttribute('action', 'go'); const before = a.href; const b = document.createElement('base'); b.setAttribute('href', 'https://example.org/dir/page'); document.head.appendChild(b); r.push(a.href, a.pathname, a.origin, img.src, f.action, document.baseURI, b.href, a.getAttribute('href'), before !== a.href); const b2 = document.createElement('base'); b2.href = 'https://other.example/'; document.head.appendChild(b2); r.push(a.href); b.setAttribute('href', '/root/'); r.push(a.href === new URL('/root/web/x?i=0', location.href).href); b.remove(); r.push(a.href); b2.remove(); r.push(a.href === before, document.baseURI === location.href); return r.join(' | '); })()",
  // ---- History is an interface: members on its prototype (sites wrap
  // History.prototype.pushState), none on `history` (last: it pushes a URL).
  "(() => { const orig = History.prototype.pushState; let seen = 0; History.prototype.pushState = function (...a) { seen++; return orig.apply(this, a); }; try { history.pushState({a: 1}, '', '?x=1'); } finally { History.prototype.pushState = orig; } return [typeof History, history instanceof History, Object.getOwnPropertyNames(history).length, Object.prototype.toString.call(history), seen, history.state.a, location.search, Object.keys(History.prototype).join('/'), (() => { try { new History(); return 'made'; } catch (e) { return e.name; } })(), (history.scrollRestoration = 'bogus', history.scrollRestoration), (history.scrollRestoration = 'manual', history.scrollRestoration), 'History' in window, Object.keys(window).includes('History')].join(','); })()",
  // ---- EventTarget methods called on nothing work on the global (Web IDL
  // §3.7.6): Dexie calls a bare addEventListener in workers.
  "inWorker('(() => { \"use strict\"; let n = 0; const add = addEventListener; add(\"x\", () => n++); EventTarget.prototype.addEventListener.call(undefined, \"x\", () => n++); (0, dispatchEvent)(new Event(\"x\")); EventTarget.prototype.dispatchEvent.call(null, new Event(\"x\")); return n; })()')",
  "(() => { 'use strict'; let n = 0; const f = () => n++; EventTarget.prototype.addEventListener.call(undefined, 'y', f); window.dispatchEvent(new Event('y')); EventTarget.prototype.removeEventListener.call(null, 'y', f); window.dispatchEvent(new Event('y')); return n; })()",
  // ---- TextDecoder's UTF-16 decoders (Encoding §14.2) and labels (§4.2)
  "(() => ['utf-16', 'UTF-16LE', ' unicode ', 'ucs-2', 'csunicode', 'unicodefeff', 'utf-16be', 'unicodefffe', 'utf8', 'unicode20utf8', '\\vutf-8', 'utf-32', 'latin1x'].map((l) => { try { return new TextDecoder(l).encoding; } catch (e) { return e.name; } }).join())()",
  "(() => { const cps = (s) => [...s].map((c) => c.codePointAt(0).toString(16)).join(' '); const le = new TextDecoder('utf-16le'), be = new TextDecoder('utf-16be'); return [cps(le.decode(new Uint8Array([0xff, 0xfe, 0x41, 0x00, 0x3d, 0xd8, 0x00, 0xde]))), cps(be.decode(new Uint8Array([0xfe, 0xff, 0x00, 0x41, 0xd8, 0x3d, 0xde, 0x00]))), cps(le.decode(new Uint8Array([0x00, 0xdc, 0x41, 0x00]))), cps(le.decode(new Uint8Array([0x3d, 0xd8, 0x41, 0x00]))), cps(le.decode(new Uint8Array([0x41, 0x00, 0x42]))), cps(new TextDecoder('utf-16le', {ignoreBOM: true}).decode(new Uint8Array([0xff, 0xfe, 0x41, 0x00]))), cps(be.decode(new Uint8Array([0xff, 0xfe])))].join('|'); })()",
  "(() => { const d = new TextDecoder('utf-16le'); const parts = [[0x3d], [0xd8, 0x00], [0xde, 0x41], [0x00]].map((b) => d.decode(new Uint8Array(b), {stream: true})); return parts.map((p) => p.length).join() + '/' + parts.join('').codePointAt(0).toString(16) + '/' + d.decode(new Uint8Array([0x3d]), {stream: true}).length + '/' + [...d.decode()].map((c) => c.codePointAt(0).toString(16)).join(' '); })()",
  "(() => { try { new TextDecoder('utf-16le', {fatal: true}).decode(new Uint8Array([0x00, 0xdc])); return 'no'; } catch (e) { return e.name; } })()",
  "inWorker(\"new TextDecoder('utf-16le').encoding + ' ' + new TextDecoder('utf-16le').decode(new Uint8Array([0x68, 0, 0x69, 0]))\")",
  // ---- Only timers are clamped (HTML §8.6 step 5): messages and posted
  // tasks are not, however deep the chain. React yields every 5 ms and
  // goes on in a MessageChannel task; a clamp made each slice wait 4 ms.
  // A 30-deep setTimeout(0) chain is clamped from its fifth level, so
  // takes 100 ms or more; 50 messages or posted tasks end well before.
  "new Promise((done) => { const ch = new MessageChannel(); let n = 0, depth = 0; const t0 = performance.now(); ch.port1.onmessage = () => { if (++n < 50) ch.port2.postMessage(0); }; ch.port2.postMessage(0); const nest = () => { if (++depth < 30) setTimeout(nest, 0); else done([n, performance.now() - t0 >= 90].join(' ')); }; setTimeout(nest, 0); })",
  "new Promise((done) => { let n = 0, depth = 0; const step = () => { if (++n < 50) scheduler.postTask(step); }; scheduler.postTask(step); const nest = () => { if (++depth < 30) setTimeout(nest, 0); else done(n); }; setTimeout(nest, 0); })",
  // A message chain started from deep in a timer chain is not clamped.
  "new Promise((done) => { let depth = 0; const nest = () => { if (++depth < 10) { setTimeout(nest, 0); return; } const ch = new MessageChannel(); let n = 0, d2 = 0; ch.port1.onmessage = () => { if (++n < 50) ch.port2.postMessage(0); }; ch.port2.postMessage(0); const more = () => { if (++d2 < 30) setTimeout(more, 0); else done(n); }; setTimeout(more, 0); }; setTimeout(nest, 0); })",
  // navigator.webkitTemporaryStorage / webkitPersistentStorage (Chrome's
  // DeprecatedStorageQuota): usage and quota through callbacks.
  "[typeof navigator.webkitTemporaryStorage, Object.prototype.toString.call(navigator.webkitTemporaryStorage), typeof DeprecatedStorageQuota, navigator.webkitTemporaryStorage === navigator.webkitTemporaryStorage, navigator.webkitTemporaryStorage === navigator.webkitPersistentStorage, Object.getPrototypeOf(navigator.webkitTemporaryStorage) === Object.getPrototypeOf(navigator.webkitPersistentStorage)].join(' | ')",
  "(() => { const p = Object.getPrototypeOf(navigator.webkitTemporaryStorage); return Object.getOwnPropertyNames(p).sort().map((k) => k + ':' + typeof p[k] + ':' + (typeof p[k] === 'function' ? p[k].length : '') + ':' + Object.getOwnPropertyDescriptor(p, k).enumerable).join(' ') + ' | ' + Object.keys(navigator.webkitTemporaryStorage).length + ' | ' + p.constructor.name; })()",
  "new Promise((r) => { let sync = true; const ret = navigator.webkitTemporaryStorage.queryUsageAndQuota((u, q, ...more) => r([typeof u, typeof q, u <= q, q > 0, Number.isInteger(u), Number.isInteger(q), more.length, sync, ret].join(' '))); sync = false; })",
  "new Promise((r) => navigator.storage.estimate().then((e) => navigator.webkitTemporaryStorage.queryUsageAndQuota((u, q) => r(q === e.quota))))",
  "new Promise((r) => navigator.storage.estimate().then((e) => navigator.webkitPersistentStorage.queryUsageAndQuota((u, q) => r((u === e.usage) + ' ' + (q === e.quota)), (x) => r('error ' + x.name))))",
  "new Promise((r) => { const ret = navigator.webkitTemporaryStorage.requestQuota(1024, (g, ...more) => r([typeof g, g > 0, more.length, ret].join(' ')), (e) => r('error ' + e.name)); })",
  "new Promise((r) => navigator.webkitPersistentStorage.requestQuota(1024, (g) => r(String(g)), (e) => r('error ' + e.name)))",
  "(() => { const out = []; for (const f of [() => navigator.webkitTemporaryStorage.queryUsageAndQuota(), () => navigator.webkitTemporaryStorage.queryUsageAndQuota(1), () => navigator.webkitTemporaryStorage.requestQuota(), () => navigator.webkitTemporaryStorage.requestQuota(1), () => navigator.webkitTemporaryStorage.requestQuota(1, null, null), () => Object.getPrototypeOf(navigator.webkitTemporaryStorage).queryUsageAndQuota.call({}, () => {})]) { try { out.push(String(f())); } catch (e) { out.push(e.name + ': ' + e.message); } } return out.join(' | '); })()",
  // Nodes a page constructs (DOM §4.5, §4.7, §4.11, §4.14). claude.ai's app
  // starts with `appendChild(new Text)`.
  "[new Text, new Text(), new Text(undefined), new Text(null), new Text(5), new Text('a<b')].map((t) => [t.data, typeof t.data, t.nodeType, t.nodeName, t.ownerDocument === document, t.isConnected].join()).join(' ')",
  "[new Comment, new Comment(7)].map((t) => [t.data, t.nodeType, t.nodeName, t.ownerDocument === document].join()).join(' ')",
  "(() => { const s = document.createElement('span'); const t = s.appendChild(new Text); t.data = 'hi'; return [s.innerHTML, s.firstChild === t, t.parentNode === s].join(); })()",
  "(() => { const f = new DocumentFragment; const t = new Text('b'); f.append('a', t); const d = document.createElement('p'); d.append(f, new Comment('c')); return [d.innerHTML, d.childNodes[1] === t, f.childNodes.length].join(); })()",
  "(() => { class X extends Text {} const x = new X('q'); const d = document.createElement('p'); d.append(x); return [x.data, x instanceof X, d.firstChild === x].join(); })()",
  "(() => { try { new Text(Symbol()); } catch (e) { return e.name + ': ' + e.message; } })()",
  "[Text.length, Comment.length, DocumentFragment.length].join()",
  // Preload links fire load and error (HTML §4.6.7.12, §4.6.7.17).
  "new Promise((r) => { const l = document.createElement('link'); l.onload = () => r('load'); l.onerror = () => r('error'); Object.assign(l, { rel: 'modulepreload', crossOrigin: '', href: 'data:text/javascript,1' }); document.head.append(l); setTimeout(() => r('none'), 300); })",
  "new Promise((r) => { const l = document.createElement('link'); l.onload = () => r('load'); l.onerror = () => r('error'); Object.assign(l, { rel: 'modulepreload', href: 'data:text/css,b{}' }); document.head.append(l); setTimeout(() => r('none'), 300); })",
  "new Promise((r) => { const l = document.createElement('link'); l.onload = () => r('load'); l.onerror = () => r('error'); Object.assign(l, { rel: 'modulepreload', as: 'style', href: 'data:text/css,b{}' }); document.head.append(l); setTimeout(() => r('none'), 300); })",
  "new Promise((r) => { const l = document.createElement('link'); l.onload = () => r('load'); l.onerror = () => r('error'); Object.assign(l, { rel: 'modulepreload', as: 'image', href: 'data:text/javascript,1' }); document.head.append(l); setTimeout(() => r('none'), 300); })",
  "new Promise((r) => { const l = document.createElement('link'); l.onload = () => r('load'); l.onerror = () => r('error'); Object.assign(l, { rel: 'preload', as: 'script', href: 'data:text/javascript,1' }); document.head.append(l); setTimeout(() => r('none'), 300); })",
  "new Promise((r) => { const l = document.createElement('link'); l.onload = () => r('load'); l.onerror = () => r('error'); Object.assign(l, { rel: 'preload', as: 'style', href: 'data:text/css,b{}' }); document.head.append(l); setTimeout(() => r('none'), 300); })",
  "new Promise((r) => { const l = document.createElement('link'); l.onload = () => r('load'); l.onerror = () => r('error'); Object.assign(l, { rel: 'preload', as: 'fetch', href: 'data:text/css,b{}' }); document.head.append(l); setTimeout(() => r('none'), 300); })",
  "new Promise((r) => { const l = document.createElement('link'); l.onload = () => r('load'); l.onerror = () => r('error'); Object.assign(l, { rel: 'preload', href: 'data:text/javascript,1' }); document.head.append(l); setTimeout(() => r('none'), 300); })",
  "new Promise((r) => { const l = document.createElement('link'); l.onload = () => r('load'); l.onerror = () => r('error'); Object.assign(l, { rel: 'preload', as: 'bogus', href: 'data:text/javascript,1' }); document.head.append(l); setTimeout(() => r('none'), 300); })",
  "new Promise((r) => { const l = document.createElement('link'); l.onload = () => r('load'); l.onerror = () => r('error'); Object.assign(l, { rel: 'preload', as: 'style', media: 'print', href: 'data:text/css,b{}' }); document.head.append(l); setTimeout(() => r('none'), 300); })",
  "new Promise((r) => { const l = document.createElement('link'); l.onload = () => r('load'); l.onerror = () => r('error'); Object.assign(l, { rel: 'preload', as: 'style', type: 'text/bogus', href: 'data:text/css,b{}' }); document.head.append(l); setTimeout(() => r('none'), 300); })",
  "new Promise((r) => { const l = document.createElement('link'); l.rel = 'preload'; l.as = 'style'; l.href = 'data:text/css,i{}'; l.onload = () => { l.onload = () => { r('sheet ' + !!l.sheet); l.remove(); }; l.rel = 'stylesheet'; }; document.head.append(l); })",
  // The link element's reflected attributes (HTML §4.2.4).
  "['as', 'crossOrigin', 'fetchPriority', 'referrerPolicy', 'integrity', 'hreflang', 'imageSrcset', 'imageSizes', 'target', 'charset', 'rev', 'blocking', 'sizes'].map((a) => { const l = document.createElement('link'); const out = [String(l[a])]; for (const v of ['SCRIPT', 'Bogus', 'High', 'no-referrer', 'use-credentials', 'worker', '']) { l[a] = v; out.push(String(l[a])); } return a + ' ' + out.join('|') + ' ' + l.outerHTML; }).join('\\n')",
  // The navigation entry is named by the document's URL (Navigation Timing §4.1).
  "(() => { const [e, ...more] = performance.getEntriesByType('navigation'); return [e.name !== '', new URL(e.name).href === e.name, more.length].join(); })()",
  // TextEncoder.encodeInto (Encoding §8.3.2): whole characters only.
  "[['abc', 5], ['abc', 2], ['é€😀z', 10], ['é€😀z', 8], ['é€😀z', 4], ['\\ud800x', 4], ['', 3], ['a', 0], [null, 9], [12, 9]].map(([s, n]) => { const d = new Uint8Array(n); const r = new TextEncoder().encodeInto(s, d); return r.read + ',' + r.written + ',' + [...d].join('.'); }).join(' ')",
  "(() => { const d = new Uint8Array(8); const r = new TextEncoder().encodeInto('hi', d.subarray(3)); return JSON.stringify(r) + [...d].join(); })()",
  "[() => new TextEncoder().encodeInto('a'), () => new TextEncoder().encodeInto('a', [1]), () => new TextEncoder().encodeInto('a', new Uint8ClampedArray(2)), () => TextEncoder.prototype.encodeInto.length].map((f) => { try { return String(f()); } catch (e) { return e.name + ': ' + e.message; } }).join('|')",
  // BroadcastChannel (HTML §9.6): every other channel of the name and origin, in this context or another, gets the message.
  "own(BroadcastChannel.prototype)",
  "(() => { const a = new BroadcastChannel(12); const r = [a.name, String(a), a.onmessage, a.onmessageerror, BroadcastChannel.length]; a.close(); a.close(); return r.join(); })()",
  "[() => new BroadcastChannel(), () => BroadcastChannel('x'), () => { const a = new BroadcastChannel('x'); a.close(); a.postMessage(1); }, () => { const a = new BroadcastChannel('x'); try { a.postMessage(() => 1); } finally { a.close(); } }, () => new BroadcastChannel('x').postMessage()].map((f) => { try { f(); return 'ok'; } catch (e) { return e.name + ': ' + e.message; } }).join('|')",
  "new Promise((r) => { const a = new BroadcastChannel('bc1'), b = new BroadcastChannel('bc1'), c = new BroadcastChannel('bc1'), other = new BroadcastChannel('bc2'), seen = []; const log = (n) => (e) => seen.push(n + ' ' + JSON.stringify(e.data) + ' ' + [e.constructor.name, typeof e.origin, e.source, e.ports.length, e.lastEventId === '', e.isTrusted, e.target === (n === 'b' ? b : n === 'c' ? c : a), e.bubbles, e.cancelable].join()); a.onmessage = log('a'); b.onmessage = log('b'); c.addEventListener('message', log('c')); other.onmessage = log('other'); const obj = { k: [1, 2], d: new Date(0) }; a.postMessage(obj); obj.k.push(3); c.close(); a.postMessage('two'); b.postMessage('from b'); setTimeout(() => { for (const x of [a, b, other]) x.close(); r(seen.join(' | ')); }, 100); })",
  "new Promise((r) => { const a = new BroadcastChannel('bc3'), b = new BroadcastChannel('bc3'), seen = []; b.onmessage = (e) => seen.push(e.data); a.postMessage(1); b.close(); setTimeout(() => { a.close(); r('after close: ' + seen.length); }, 50); })",
  "new Promise((done) => { const p = new BroadcastChannel('bcw'), seen = []; let worker = ''; const body = \"const c = new BroadcastChannel('bcw'); c.onmessage = (e) => { c.postMessage('pong ' + e.data); postMessage('worker got ' + e.data + ' ' + (typeof e.origin) + ' ' + Object.prototype.toString.call(c)); }; c.postMessage('ready');\"; const w = new Worker(URL.createObjectURL(new Blob([body], { type: 'text/javascript' }))); const finish = () => { if (!worker || seen.length < 2) return; p.close(); w.terminate(); done(worker + ' | page got ' + seen.join()); }; w.onmessage = (e) => { worker = e.data; finish(); }; p.onmessage = (e) => { seen.push(e.data); if (e.data === 'ready') p.postMessage('ping'); finish(); }; setTimeout(() => done('timeout ' + worker + ' | ' + seen.join()), 3000); })",
  // StaticRange and AbstractRange (DOM §5.3, §5.4).
  "own(StaticRange.prototype) + ' | ' + own(AbstractRange.prototype)",
  "(() => { const t = document.createTextNode('abc'); const r = new StaticRange({ startContainer: t, startOffset: 1, endContainer: t, endOffset: 9 }); return [r.startContainer === t, r.startOffset, r.endOffset, r.collapsed, String(r), r instanceof AbstractRange, new Range() instanceof AbstractRange, Object.getPrototypeOf(Range) === AbstractRange, StaticRange.length].join(); })()",
  "[() => new AbstractRange(), () => StaticRange({}), () => new StaticRange(), () => new StaticRange({}), () => new StaticRange({ startContainer: document, startOffset: 0, endContainer: document.doctype, endOffset: 0 }), () => new StaticRange({ startContainer: 1, startOffset: 0, endContainer: document, endOffset: 0 }), () => Object.getOwnPropertyDescriptor(AbstractRange.prototype, 'collapsed').get.call({})].map((f) => { try { f(); return 'ok'; } catch (e) { return e.name + ': ' + e.message; } }).join('|')",
  // document.title strips and collapses ASCII whitespace only (HTML §3.1.3).
  "(() => { const old = document.title; document.title = '  a \\t\\n b\\u00a0\\u00a0c\\u3000 '; const r = JSON.stringify(document.title); document.title = old; return r; })()",
  // CharacterData's methods replace the data directly (DOM §4.10): a page's own textContent, nodeValue or data accessors are not called.
  "(() => { const seen = []; const d = Object.getOwnPropertyDescriptor(Node.prototype, 'textContent'), v = Object.getOwnPropertyDescriptor(Node.prototype, 'nodeValue'), cd = Object.getOwnPropertyDescriptor(CharacterData.prototype, 'data'); Object.defineProperty(Text.prototype, 'textContent', { configurable: true, get() { seen.push('get tc'); return d.get.call(this); }, set(x) { seen.push('set tc'); this.replaceData(0, this.length, x); } }); Object.defineProperty(Text.prototype, 'nodeValue', { configurable: true, get() { seen.push('get nv'); return v.get.call(this); }, set(x) { seen.push('set nv'); v.set.call(this, x); } }); Object.defineProperty(Text.prototype, 'data', { configurable: true, get() { seen.push('get data'); return cd.get.call(this); }, set(x) { seen.push('set data'); cd.set.call(this, x); } }); try { const t = document.createTextNode('hello'); const out = []; t.textContent = 'abc'; out.push(cd.get.call(t)); t.appendData('d'); t.insertData(0, 'z'); t.deleteData(1, 1); t.replaceData(0, 1, 'yy'); out.push(cd.get.call(t), t.substringData(1, 2), String(t.splitText(2).length), cd.get.call(t), t.wholeText, String(t.length)); cd.set.call(t, null); out.push(JSON.stringify(cd.get.call(t))); v.set.call(t, null); out.push(JSON.stringify(cd.get.call(t))); return out.join(' ') + ' | ' + seen.join(','); } finally { delete Text.prototype.textContent; delete Text.prototype.nodeValue; delete Text.prototype.data; } })()",
  // Selection.deleteFromDocument (Selection API §4): the range's contents go; with no range, nothing happens.
  "(() => { const d = document.createElement('div'); d.innerHTML = '<p>ab<b>cd</b>ef</p>'; document.body.append(d); const s = getSelection(); const t = d.querySelector('p').firstChild; const r = document.createRange(); r.setStart(t, 1); r.setEnd(d.querySelector('b').firstChild, 1); s.removeAllRanges(); s.addRange(r); s.deleteFromDocument(); const out = [d.innerHTML, s.rangeCount, s.isCollapsed, s.anchorNode === t, s.anchorOffset, s.getRangeAt(0) === r]; s.removeAllRanges(); s.deleteFromDocument(); out.push(s.rangeCount); d.remove(); return out.join(); })()",
  // Performance entries are instances of their interfaces (Performance Timeline §5, Navigation Timing §7): marks can be made, the rest cannot.
  "(() => { const n = performance.getEntriesByType('navigation')[0]; const m = new PerformanceMark('pm', { detail: { a: 1 } }); const mm = new PerformanceMark('pm2', { startTime: 5 }); const err = (f) => { try { f(); return 'ok'; } catch (e) { return e.name + ': ' + e.message; } }; const r = [n instanceof PerformanceNavigationTiming, n instanceof PerformanceResourceTiming, n instanceof PerformanceEntry, String(n), Object.keys(n.toJSON()).sort().join(' '), typeof n.navigationId, n.type, n.initiatorType, m instanceof PerformanceMark, JSON.stringify(m.detail), Object.keys(m.toJSON()).sort().join(' '), mm.startTime, mm.entryType, typeof PerformanceMeasure, performance.getEntriesByName('pm').length, performance.timing instanceof PerformanceTiming, Object.keys(performance.timing.toJSON()).length, performance.navigation instanceof PerformanceNavigation, performance.navigation.type, PerformanceNavigation.TYPE_RESERVED, err(() => new PerformanceEntry()), err(() => new PerformanceNavigationTiming()), err(() => new PerformanceMark()), err(() => new PerformanceMark('x', { startTime: -1 })), err(() => PerformanceEntry.prototype.name), typeof PerformanceEventTiming, typeof PerformancePaintTiming]; return r.join(' | '); })()",
  // An iframe that loads no URL gets load as it is connected, before the insertion returns, each time (HTML §4.8.5); a detached one does not.
  "(() => { const log = []; const f = document.createElement('iframe'); f.onload = (e) => log.push('load ' + f.contentDocument.URL + ' ' + e.isTrusted + ' ' + e.bubbles); log.push('before'); document.body.appendChild(f); log.push('after'); f.remove(); document.body.appendChild(f); log.push('again'); const d = document.createElement('div'); d.innerHTML = '<p><iframe></iframe></p>'; d.querySelector('iframe').onload = () => log.push('nested'); document.body.appendChild(d); log.push('div'); const g = document.createElement('iframe'); g.src = 'about:blank'; g.onload = () => log.push('blank src'); document.body.appendChild(g); log.push('g'); const det = document.createElement('div'); const h = document.createElement('iframe'); h.onload = () => log.push('detached'); det.appendChild(h); log.push('end'); for (const x of [f, d, g]) x.remove(); return log.join(); })()",
  // windows-1252 (Encoding §9): one code point a byte, with its labels; no byte is an error, and no BOM is dropped.
  "(() => { const b = Uint8Array.from({ length: 256 }, (_, i) => i); const d = new TextDecoder('latin1', { fatal: true }); return [d.encoding, d.fatal, d.ignoreBOM, [...d.decode(b)].map((c) => c.charCodeAt(0).toString(16)).join(' '), JSON.stringify(d.decode(new Uint8Array([0xef, 0xbb, 0xbf, 0x80]))), d.decode(new Uint8Array([0xc3]), { stream: true }) + d.decode(new Uint8Array([0xa9])), d.decode().length, d.decode(new Uint8Array(20001).fill(0xe9)).length].join('|'); })()",
  "['ansi_x3.4-1968', 'ascii', 'cp1252', 'cp819', 'csisolatin1', 'ibm819', 'iso-8859-1', 'iso-ir-100', 'iso8859-1', 'iso88591', 'iso_8859-1', 'iso_8859-1:1987', 'l1', ' Latin1 ', 'US-ASCII', 'windows-1252', 'x-cp1252', 'latin-1'].map((l) => { try { return new TextDecoder(l).encoding; } catch (e) { return e.name + ': ' + e.message; } }).join()",
  // A compiled WebAssembly module is serializable (WebAssembly Web API §6): a worker instantiates the one it is sent, twice in one message is one object, and storage refuses it.
  "(async () => { const m = new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 127, 3, 2, 1, 0, 7, 5, 1, 1, 102, 0, 0, 10, 6, 1, 4, 0, 65, 42, 11])); const src = `onmessage = async (e) => { const { m, again, n } = e.data; const i = await WebAssembly.instantiate(m, {}); postMessage([m instanceof WebAssembly.Module, m === again, n, i.exports.f(), JSON.stringify(WebAssembly.Module.exports(m))].join()); }`; const w = new Worker(URL.createObjectURL(new Blob([src], { type: 'text/javascript' }))); const got = await new Promise((done) => { w.onmessage = (e) => done(e.data); w.onerror = (e) => done('error ' + e.message); w.postMessage({ m, again: m, n: 5 }); }); w.terminate(); const c = structuredClone({ m }).m; return [got, c instanceof WebAssembly.Module, c === m, new WebAssembly.Instance(c).exports.f(), new WebAssembly.Instance(m).exports.f()].join('|'); })()",
  // The browser's own message events are trusted: a window's, a port's, a worker's at both ends; a script's is not.
  "(async () => { const got = []; const once = (t, go) => new Promise((done) => { t.addEventListener('message', (e) => { got.push(e.isTrusted + ':' + JSON.stringify(e.data)); done(); }, { once: true }); go(); }); await once(window, () => window.postMessage('self', '*')); const c = new MessageChannel(); c.port1.start(); await once(c.port1, () => c.port2.postMessage('port')); const w = new Worker(URL.createObjectURL(new Blob(['onmessage = (e) => postMessage([e.isTrusted, e.data])'], { type: 'text/javascript' }))); await once(w, () => w.postMessage('worker')); w.terminate(); await once(window, () => window.dispatchEvent(new MessageEvent('message', { data: 'made' }))); return got.join(); })()",
];
