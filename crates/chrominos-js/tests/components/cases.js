// Web components cases for the Chrome oracle (scripts/js-oracle.py
// components): custom elements (HTML §4.13), shadow trees and slots
// (DOM §4.2.2), event retargeting (DOM §4.8), templates (HTML §4.12.3),
// constructed stylesheets and createHTMLDocument (SRS FR-JS-17).

function err(f) { try { f(); return 'ok'; } catch (e) { return e.name; } }
const log = [];
let seq = 0;
// A fresh element name per case, so definitions do not collide.
const fresh = () => 'x-c' + (seq++);
function defineLogged(name, observed) {
  class C extends HTMLElement {
    constructor() { super(); log.push('ctor ' + this.localName + ' ' + this.isConnected); }
    connectedCallback() { log.push('conn ' + this.id); }
    disconnectedCallback() { log.push('disc ' + this.id); }
    attributeChangedCallback(n, o, v) { log.push('attr ' + n + ' ' + o + '>' + v); }
    static get observedAttributes() { return observed || []; }
  }
  customElements.define(name, C);
  return C;
}
function take() { const s = log.join('; '); log.length = 0; return s; }
function host(html, mode = 'open') {
  const h = document.createElement('div');
  const r = h.attachShadow({ mode });
  r.innerHTML = html;
  return [h, r];
}
const ids = (a) => a.map((n) => n.id || n.nodeName || n.data).join();

const CASES = [
  // ---- registry.
  "[typeof customElements, typeof CustomElementRegistry, customElements instanceof CustomElementRegistry].join()",
  "['a', 'a-', 'A-b', 'a-B', '1-a', 'font-face', 'a-b', 'a.b-c', 'a-é'].map((n) => err(() => customElements.define(n, class extends HTMLElement {}))).join()",
  "(() => { const n = fresh(); const C = class extends HTMLElement {}; customElements.define(n, C); return [customElements.get(n) === C, customElements.getName(C) === n, customElements.get('x-none'), err(() => customElements.define(n, class extends HTMLElement {})), err(() => customElements.define(fresh(), C))].join(); })()",
  "err(() => customElements.define(fresh(), () => {}))",
  "err(() => new (class extends HTMLElement {})())",
  "err(() => customElements.define(fresh(), class extends HTMLElement {}, { extends: 'x-y' }))",
  // ---- construction and reactions.
  "(() => { const n = fresh(); const C = defineLogged(n, ['a']); const e = new C(); e.id = 'e'; e.setAttribute('a', '1'); e.setAttribute('b', '2'); document.body.appendChild(e); e.remove(); return [e.localName === n, e instanceof C, e instanceof HTMLElement, take()].join(' | '); })()",
  "(() => { const n = fresh(); defineLogged(n, ['a']); const e = document.createElement(n); e.id = 'f'; document.body.append(e); e.removeAttribute('a'); e.setAttribute('a', 'x'); e.removeAttribute('a'); document.body.removeChild(e); return take(); })()",
  // Upgrades: elements parsed before the definition.
  "(() => { const n = fresh(); const d = document.createElement('div'); document.body.append(d); d.innerHTML = `<${n} id=u a=1></${n}><${n} id=v></${n}>`; const before = d.firstChild instanceof HTMLElement && d.firstChild.constructor === HTMLElement; const C = defineLogged(n, ['a']); const r = [before, d.firstChild instanceof C, take()]; d.remove(); return r.concat(take()).join(' | '); })()",
  "(() => { const n = fresh(); const d = document.createElement('div'); d.innerHTML = `<${n} id=w></${n}>`; const C = defineLogged(n); const r = [d.firstChild instanceof C, take()]; customElements.upgrade(d); r.push(d.firstChild instanceof C, take()); document.body.append(d); r.push(take()); d.remove(); r.push(take()); return r.join(' | '); })()",
  // innerHTML with a defined name upgrades at once.
  "(() => { const n = fresh(); const C = defineLogged(n); const d = document.createElement('div'); d.innerHTML = `<${n} id=p></${n}>`; const r = [d.firstChild instanceof C, take()]; document.body.append(d); r.push(take()); d.innerHTML = ''; r.push(take()); d.remove(); return r.join(' | '); })()",
  "(() => { const n = fresh(); const C = defineLogged(n); const e = new C(); take(); e.id = 'k'; const c = e.cloneNode(); return [c instanceof C, c === e, take()].join(' | '); })()",
  // Moving a connected element: disconnected then connected.
  "(() => { const n = fresh(); defineLogged(n); const a = document.createElement('div'), b = document.createElement('div'); document.body.append(a, b); const e = document.createElement(n); e.id = 'm'; a.append(e); take(); b.append(e); const r = take(); a.remove(); b.remove(); take(); return r; })()",
  "(() => { const n = fresh(); class B extends HTMLButtonElement {} customElements.define(n, B, { extends: 'button' }); const b = document.createElement('button', { is: n }); return [b instanceof B, b.localName, b.getAttribute('is')].join(); })()",
  "(() => { const n = fresh(); let threw; customElements.define(n, class extends HTMLElement { constructor() { super(); throw new Error('no'); } }); const e = document.createElement(n); return [e.localName, e instanceof HTMLElement, e.constructor === HTMLElement].join(); })()",
  // :defined.
  "(() => { const n = fresh(); const d = document.createElement('div'); d.innerHTML = `<${n}></${n}><p></p>`; const a = [d.querySelectorAll(':defined').length, d.querySelectorAll(':not(:defined)').length]; customElements.define(n, class extends HTMLElement {}); customElements.upgrade(d); return a.concat(d.querySelectorAll(':defined').length).join(); })()",
  "typeof customElements.whenDefined('x-later').then",
  "err(() => document.createElement('p').attachInternals())",
  "(() => { const n = fresh(); customElements.define(n, class extends HTMLElement {}); const e = document.createElement(n); const i = e.attachInternals(); i.states.add('on'); return [typeof i.setFormValue, i.states.has('on'), err(() => e.attachInternals())].join(); })()",
  // ---- shadow roots.
  "(() => { const [h, r] = host('<p id=a>x</p>'); return [r instanceof ShadowRoot, r instanceof DocumentFragment, r.nodeType, r.nodeName, r.mode, r.host === h, h.shadowRoot === r, r.parentNode, r.innerHTML, h.innerHTML, h.childNodes.length].join(); })()",
  "(() => { const [h, r] = host('<p id=a>x</p>', 'closed'); return [h.shadowRoot, r.mode, r.host === h].join(); })()",
  "(() => { const h = document.createElement('div'); h.attachShadow({ mode: 'open' }); return [err(() => h.attachShadow({ mode: 'open' })), err(() => document.createElement('img').attachShadow({ mode: 'open' })), err(() => document.createElement('span').attachShadow({})), err(() => document.createElement('span').attachShadow({ mode: 'open' }))].join(); })()",
  "(() => { const n = fresh(); customElements.define(n, class extends HTMLElement {}); return err(() => document.createElement(n).attachShadow({ mode: 'closed' })); })()",
  "(() => { const [h, r] = host('<p id=a><b id=b>x</b></p>'); const b = r.querySelector('#b'); document.body.append(h); const out = [b.getRootNode() === r, b.getRootNode({ composed: true }) === document, b.isConnected, r.isConnected, document.querySelector('#b'), r.getElementById ? 'gid' : 'nogid', b.ownerDocument === document, h.contains(b)]; h.remove(); out.push(b.isConnected); return out.join(); })()",
  // ---- slots.
  "(() => { const [h, r] = host('<slot id=d></slot><slot id=n name=n>fb</slot><slot id=n2 name=n></slot>'); h.innerHTML = '<i id=i1>1</i>t<b id=b1 slot=n>2</b><u id=u1 slot=zz>3</u>'; const [d, n, n2] = [...r.querySelectorAll('slot')]; return [ids(d.assignedNodes()), ids(n.assignedNodes()), ids(n2.assignedNodes()), ids(d.assignedElements()), h.querySelector('#b1').assignedSlot === n, h.querySelector('#u1').assignedSlot, h.firstChild.slot, h.querySelector('#b1').slot].join(' | '); })()",
  "(() => { const [h, r] = host('<slot id=d>f<b id=fb>x</b></slot>'); const d = r.firstChild; return [ids(d.assignedNodes()), ids(d.assignedNodes({ flatten: true })), d.name, d instanceof HTMLSlotElement].join(' | '); })()",
  "(() => { const [h, r] = host('<p id=p>x</p>', 'closed'); const p = document.createElement('p'); p.id = 'c'; h.append(p); return String(p.assignedSlot); })()",
  "(() => { const [o, or] = host('<div id=inner></div>'); const inner = or.firstChild; const ir = inner.attachShadow({ mode: 'open' }); ir.innerHTML = '<slot id=s2></slot>'; or.firstChild.innerHTML = '<slot id=s1></slot>'; o.innerHTML = '<em id=e>x</em>'; return ids(ir.firstChild.assignedNodes({ flatten: true })); })()",
  // ---- events.
  "(() => { const [h, r] = host('<p id=a><b id=b>x</b></p>'); h.id = 'h'; document.body.append(h); const seen = []; const rec = (w) => (e) => seen.push(w + ':' + (e.target.id || e.target.nodeName) + ':' + e.eventPhase); document.body.addEventListener('t', rec('body')); h.addEventListener('t', rec('host')); r.addEventListener('t', rec('root')); r.querySelector('#a').addEventListener('t', rec('a')); r.querySelector('#b').dispatchEvent(new Event('t', { bubbles: true, composed: true })); r.querySelector('#b').dispatchEvent(new Event('t', { bubbles: true })); h.remove(); return seen.join(' '); })()",
  "(() => { const [h, r] = host('<p id=a><b id=b>x</b></p>'); h.id = 'h'; document.body.append(h); let p1, p2; r.addEventListener('t', (e) => { p1 = e.composedPath().map((n) => n.id || n.nodeName || 'win').join(); }); document.body.addEventListener('t', (e) => { p2 = e.composedPath().map((n) => n.id || n.nodeName || 'win').join(); }); r.querySelector('#b').dispatchEvent(new Event('t', { bubbles: true, composed: true })); h.remove(); return p1 + ' | ' + p2; })()",
  "(() => { const [h, r] = host('<p id=a><b id=b>x</b></p>', 'closed'); h.id = 'h'; document.body.append(h); let p; document.body.addEventListener('t', (e) => { p = e.composedPath().map((n) => n.id || n.nodeName || 'win').join(); }); r.querySelector('#b').dispatchEvent(new Event('t', { bubbles: true, composed: true })); h.remove(); return p; })()",
  "(() => { const [h, r] = host('<slot></slot>'); h.innerHTML = '<i id=s>x</i>'; document.body.append(h); const seen = []; r.addEventListener('t', (e) => seen.push('root:' + e.target.id)); r.firstChild.addEventListener('t', (e) => seen.push('slot:' + e.target.id)); h.addEventListener('t', (e) => seen.push('host:' + e.target.id)); h.firstChild.dispatchEvent(new Event('t', { bubbles: true })); h.remove(); return seen.join(' '); })()",
  // ---- templates.
  "(() => { const d = document.createElement('div'); d.innerHTML = '<template id=t><p id=x>a</p><style>p{}</style></template>'; const t = d.firstChild; return [t.childNodes.length, t.content instanceof DocumentFragment, t.content.childNodes.length, t.content.firstChild.id, t.innerHTML, d.innerHTML, d.querySelector('#x'), t.content.querySelector('#x').id].join(); })()",
  "(() => { const t = document.createElement('template'); t.innerHTML = '<b>1</b>'; const c = t.cloneNode(true); const s = t.cloneNode(false); return [c.content.childNodes.length, s.content.childNodes.length, t.content === t.content, t.content.ownerDocument === document].join(); })()",
  "(() => { const n = fresh(); const C = defineLogged(n); take(); const t = document.createElement('template'); t.innerHTML = `<${n} id=tc></${n}>`; const inTemplate = t.content.firstChild instanceof C; const imported = document.importNode(t.content, true); return [inTemplate, imported.firstChild instanceof C, take()].join(' | '); })()",
  "(() => { const t = document.createElement('template'); t.innerHTML = '<tr><td>c</td></tr>'; return t.content.firstChild ? t.content.firstChild.nodeName : 'none'; })()",
  // ---- constructed stylesheets.
  "(() => { const s = new CSSStyleSheet(); s.replaceSync('p { color: red } b { color: blue }'); return [s.cssRules.length, s.cssRules[0].cssText, s.ownerNode, err(() => document.styleSheets.length && document.createElement('style') && s.replaceSync('i {}'))].join(' | '); })()",
  "(() => { const [h, r] = host('<p>x</p>'); const s = new CSSStyleSheet(); s.replaceSync('p { color: rgb(1, 2, 3) }'); r.adoptedStyleSheets = [s]; return [r.adoptedStyleSheets.length, r.adoptedStyleSheets[0] === s, Array.isArray(document.adoptedStyleSheets), err(() => { r.adoptedStyleSheets = [document.createElement('style').sheet || {}]; })].join(); })()",
  "(() => { const s = new CSSStyleSheet(); return s.replace('a{}').then ? 'promise' : 'no'; })()",
  // ---- documents.
  "(() => { const d = document.implementation.createHTMLDocument('T'); return [d instanceof Document, d.nodeType, d.title, !!d.body, !!d.head, d.documentElement.nodeName, d.body.ownerDocument === d, d !== document].join(); })()",
  "(() => { const d = document.implementation.createHTMLDocument(''); d.body.innerHTML = '<p id=z>q</p>'; return [d.getElementById('z').textContent, document.getElementById('z'), d.querySelectorAll('p').length, d.body.isConnected].join(); })()",
  // ---- members on Chrome's interfaces (polymer-resin sanitizes a binding
  // by whether the property exists on a plain element).
  "(() => { const u = document.createElement('polyresinuncustomized'); return ['text', 'href', 'src', 'value', 'name', 'type', 'disabled', 'checked', 'alt', 'rel', 'title', 'lang', 'hidden', 'onfocusin', 'ontouchstart'].map((k) => k + ':' + (k in u)).join(' '); })()",
  "(() => ['a:text', 'a:href', 'option:text', 'option:value', 'script:text', 'title:text', 'input:value', 'button:value', 'select:type', 'textarea:type', 'link:disabled', 'form:action', 'meta:content', 'div:href', 'span:value', 'li:value', 'ol:type'].map((s) => { const [t, k] = s.split(':'); return s + '=' + (k in document.createElement(t)); }).join(' '))()",
  "(() => [document.createElement('option'), document.createElement('h2'), document.createElement('td'), document.createElement('label'), document.createElement('title')].map((e) => Object.prototype.toString.call(e)).join())()",
  "(() => { const s = document.createElement('select'); const o = document.createElement('option'); o.textContent = 'Lab'; s.multiple = true; return [s.type, o.value, o.text, document.createElement('textarea').type].join(); })()",
  // ---- popovers.
  "(() => { const p = document.createElement('div'); p.popover = 'auto'; document.body.append(p); const before = [p.matches(':popover-open')]; p.showPopover(); const open = p.matches(':popover-open'); p.hidePopover(); const r = [...before, open, p.matches(':popover-open')].join(); p.remove(); return r; })()",
  // ---- document.all (HTML §2.7.2.1, [[IsHTMLDDA]]): polymer-resin tests `v !== document.all`.
  "(() => { const d = document.all; const p = document.createElement('p'); p.id = 'allp'; document.body.append(p); const r = [typeof d, !!d, d == null, d === undefined, undefined !== d, d.allp === p, d('allp') === p, d.item('allp') === p, d[0].localName, d.length === document.getElementsByTagName('*').length, Object.prototype.toString.call(d), d('nope'), d.namedItem('nope')].join(); p.remove(); return r; })()",
  // ---- Token lists with supported tokens (Google's sign-in page tests `iframe.sandbox.supports`).
  "(() => { const f = document.createElement('iframe'); const s = f.sandbox; f.sandbox = 'allow-scripts  allow-forms'; let c; try { document.body.classList.supports('x'); } catch (e) { c = e.name; } return [s instanceof DOMTokenList, s.length, f.sandbox.length, f.sandbox.value, s.supports('allow-scripts'), s.supports('ALLOW-FORMS'), s.supports('allow-bogus'), s.supports('allow-same-origin'), s.supports('allow-top-navigation-by-user-activation'), s.supports('allow-popups-to-escape-sandbox'), c, 'sandbox' in document.createElement('div')].join(); })()",
  "(() => { const l = document.createElement('link'); const a = document.createElement('a'); l.rel = 'preload stylesheet'; return [l.relList.length, l.relList.supports('stylesheet'), l.relList.supports('preload'), l.relList.supports('modulepreload'), l.relList.supports('preconnect'), l.relList.supports('dns-prefetch'), l.relList.supports('icon'), l.relList.supports('nope'), a.relList.supports('noopener'), a.relList.supports('noreferrer'), a.relList.supports('stylesheet'), 'relList' in document.createElement('form')].join(); })()",
  // ---- Constraint validation (Google's sign-in reads `validity.badInput`).
  "(() => { const f = document.createElement('form'); document.body.append(f); const mk = (h) => { f.innerHTML = h; return f.firstElementChild; }; const v = (el) => { const s = el.validity; return ['valueMissing', 'typeMismatch', 'patternMismatch', 'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError', 'valid'].filter((k) => s[k]).join('+') + '/' + el.willValidate + '/' + el.validationMessage; }; try { const out = []; for (const h of ['<input>', '<input required>', '<input required value=x>', '<input type=email value=abc>', '<input type=email value=a@b>', '<input type=email value=@b>', '<input type=email value=a@>', '<input type=url value=nope>', '<input type=url value=https://x.test/>', '<input pattern=[a-z]+ value=abc>', '<input pattern=[a-z]+ value=ABC>', '<input type=number min=2 max=5 value=1>', '<input type=number min=2 max=5 value=9>', '<input type=number value=1.5>', '<input type=number step=any value=1.5>', '<input type=number min=0.5 step=1 value=1.5>']) out.push(v(mk(h))); return out.join(' | '); } finally { f.remove(); } })()",
  "(() => { const f = document.createElement('form'); document.body.append(f); const mk = (h) => { f.innerHTML = h; return f.firstElementChild; }; const v = (el) => { const s = el.validity; return ['valueMissing', 'typeMismatch', 'patternMismatch', 'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError', 'valid'].filter((k) => s[k]).join('+') + '/' + el.willValidate + '/' + el.validationMessage; }; try { const out = []; for (const h of ['<input type=hidden required>', '<input disabled required>', '<input readonly required>', '<input type=checkbox required>', '<input type=checkbox required checked>', '<input type=radio name=r required>', '<button>b</button>', '<button type=button>b</button>', '<textarea required></textarea>', '<select required><option value=\'\'>pick</option><option>a</option></select>', '<select required><option>a</option></select>', '<fieldset></fieldset>', '<output></output>', '<input type=submit>', '<input type=reset>']) out.push(v(mk(h))); return out.join(' | '); } finally { f.remove(); } })()",
  "(() => { const f = document.createElement('form'); document.body.append(f); const mk = (h) => { f.innerHTML = h; return f.firstElementChild; }; const v = (el) => { const s = el.validity; return ['valueMissing', 'typeMismatch', 'patternMismatch', 'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError', 'valid'].filter((k) => s[k]).join('+') + '/' + el.willValidate + '/' + el.validationMessage; }; try { const i = mk('<input>'); const s = i.validity; i.setCustomValidity('nope'); const a = v(i); i.setCustomValidity(''); let n = 0; i.oninvalid = (e) => { n++; e.preventDefault(); }; i.required = true; const r = [i.checkValidity(), i.reportValidity(), f.checkValidity(), n, s === i.validity, s instanceof ValidityState, Object.prototype.toString.call(s), typeof s.badInput]; i.value = 'x'; r.push(i.checkValidity(), f.checkValidity(), n); return a + ' ' + r.join(); } finally { f.remove(); } })()",
  "(() => { const f = document.createElement('form'); document.body.append(f); const mk = (h) => { f.innerHTML = h; return f.firstElementChild; }; const v = (el) => { const s = el.validity; return ['valueMissing', 'typeMismatch', 'patternMismatch', 'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError', 'valid'].filter((k) => s[k]).join('+') + '/' + el.willValidate + '/' + el.validationMessage; }; try { const i = mk('<input required>'); let submitted = 0, invalid = 0; f.onsubmit = (e) => { submitted++; e.preventDefault(); }; i.oninvalid = () => invalid++; f.requestSubmit(); f.noValidate = true; f.setAttribute('novalidate', ''); f.requestSubmit(); return [submitted, invalid].join(); } finally { f.remove(); } })()",
];
