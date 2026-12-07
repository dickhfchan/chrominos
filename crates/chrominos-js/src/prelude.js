// Chrominos DOM bindings, written in JavaScript on top of the single host
// function `__host(op, ...args)` (ADR-0010). Nodes are numeric ids on the
// host side; this file gives them identity-stable wrapper objects.
//
// Scope (milestone 1, see SRS FR-JS-*): Node/Element/Document basics,
// classList, style, dataset, events (no capture phase), virtual-time timers.
(function (g) {
  'use strict';
  const H = g.__host;
  delete g.__host;
  // Platform APIs return native promises even after a page replaces the
  // global `Promise` (core-js does); `then` is captured too, since
  // polyfills may patch the native prototype.
  const Promise = g.Promise;
  const nativeThen = Promise.prototype.then;
  const resolvedPromise = Promise.resolve();

  // ---- wrappers -----------------------------------------------------------
  const cache = new Map();
  function wrap(id) {
    if (id === null || id === undefined) return null;
    let w = cache.get(id);
    if (w) return w;
    const t = H('type', id);
    if (t === 1) w = new (elementClasses[H('name', id)] || HTMLElement)(id);
    else if (t === 3) w = new Text(id);
    else if (t === 8) w = new Comment(id);
    else if (t === 11) w = new DocumentFragment(id);
    else if (t === 10) w = new DocumentType(id);
    else w = new Node(id);
    cache.set(id, w);
    return w;
  }
  const list = (ids) => {
    const a = (ids || []).map(wrap);
    a.item = (i) => a[i] || null;
    return a;
  };
  const idOf = (n) => {
    if (n === null || n === undefined || typeof n.__id !== 'number') throw new TypeError('parameter is not of type \'Node\'');
    return n.__id;
  };
  const toNode = (v) => (v instanceof Node ? v : new Text(H('text', String(v))));
  function domError(name, msg) {
    const e = new Error(msg);
    e.name = name;
    return e;
  }
  // ---- MutationObserver (DOM §4.3) -------------------------------------------
  // Every DOM change made through this prelude queues a record for the
  // observers registered on the node or (with `subtree`) an ancestor; the
  // records are delivered in a microtask. Free when nothing observes.
  const moRegs = []; // { mo, node, o }
  const moPending = new Set();
  let moScheduled = false;
  class MutationRecord {
    constructor(type, target, f, old) {
      const nl = (a) => { a = a || []; a.item = (i) => a[i] || null; return a; };
      this.type = type;
      this.target = target;
      this.addedNodes = nl(f.addedNodes);
      this.removedNodes = nl(f.removedNodes);
      this.previousSibling = f.previousSibling || null;
      this.nextSibling = f.nextSibling || null;
      this.attributeName = f.attributeName === undefined ? null : f.attributeName;
      this.attributeNamespace = null;
      this.oldValue = old && f.oldValue !== undefined ? f.oldValue : null;
    }
  }
  function moQueue(type, target, f) {
    const hit = new Map(); // observer -> wants the old value
    for (let n = target, self = true; n; n = n.parentNode, self = false) {
      for (const r of moRegs) {
        if (r.node.__id !== n.__id || (!self && !r.o.subtree)) continue;
        const o = r.o;
        if (type === 'childList' && !o.childList) continue;
        if (type === 'characterData' && !o.characterData) continue;
        if (type === 'attributes' && (!o.attributes || (o.attributeFilter && !o.attributeFilter.includes(f.attributeName)))) continue;
        const old = type === 'attributes' ? !!o.attributeOldValue : type === 'characterData' ? !!o.characterDataOldValue : false;
        hit.set(r.mo, hit.get(r.mo) || old);
      }
    }
    for (const [mo, old] of hit) {
      mo.__records.push(new MutationRecord(type, target, f, old));
      moPending.add(mo);
    }
    if (hit.size && !moScheduled) {
      moScheduled = true;
      Promise.resolve().then(moDeliver);
    }
  }
  function moDeliver() {
    moScheduled = false;
    const list = [...moPending];
    moPending.clear();
    for (const mo of list) {
      const recs = mo.takeRecords();
      if (recs.length) {
        try { mo.__cb.call(mo, recs, mo); } catch (e) { reportError(e); }
      }
    }
  }
  const moRemoval = (parent, child) =>
    moQueue('childList', parent, { removedNodes: [child], previousSibling: child.previousSibling, nextSibling: child.nextSibling });
  // Records a replacement of `node`'s children done by `change()`.
  function moReplaceChildren(node, change) {
    if (!moRegs.length) return change();
    const removed = node.childNodes.slice();
    const r = change();
    const added = node.childNodes.slice();
    if (removed.length || added.length) moQueue('childList', node, { addedNodes: added, removedNodes: removed });
    return r;
  }
  class MutationObserver {
    constructor(cb) {
      if (typeof cb !== 'function') throw new TypeError("Failed to construct 'MutationObserver': parameter 1 is not of type 'Function'.");
      this.__cb = cb;
      this.__records = [];
    }
    observe(node, options) {
      idOf(node);
      const o = Object.assign({}, options || {});
      if ((o.attributeOldValue || o.attributeFilter) && o.attributes === undefined) o.attributes = true;
      if (o.characterDataOldValue && o.characterData === undefined) o.characterData = true;
      if (!o.childList && !o.attributes && !o.characterData) {
        throw new TypeError("Failed to execute 'observe' on 'MutationObserver': The options object must set at least one of 'attributes', 'characterData', or 'childList' to true.");
      }
      if (o.attributeFilter) o.attributeFilter = [...o.attributeFilter].map((a) => String(a).toLowerCase());
      const r = moRegs.find((x) => x.mo === this && x.node.__id === node.__id);
      if (r) r.o = o; else moRegs.push({ mo: this, node, o });
    }
    disconnect() {
      for (let i = moRegs.length - 1; i >= 0; i--) if (moRegs[i].mo === this) moRegs.splice(i, 1);
      this.__records = [];
    }
    takeRecords() {
      const r = this.__records;
      this.__records = [];
      return r;
    }
  }

  function insert(parent, child, ref) {
    let added = null;
    if (moRegs.length) {
      added = child.nodeType === 11 ? child.childNodes.slice() : [child];
      const old = child.nodeType === 11 ? null : child.parentNode;
      if (old) moRemoval(old, child);
    }
    if (!H('insert', parent.__id, idOf(child), ref ? idOf(ref) : null)) {
      throw domError('HierarchyRequestError', 'The new child element contains the parent.');
    }
    if (added && added.length) {
      moQueue('childList', parent, { addedNodes: added, previousSibling: added[0].previousSibling, nextSibling: added[added.length - 1].nextSibling });
    }
    startLinkLoads(child.nodeType === 11 ? parent : child);
    return child;
  }
  function qsa(scope, sel) {
    const r = H('qsa', scope.__id, String(sel));
    if (r === null) throw domError('SyntaxError', `'${sel}' is not a valid selector.`);
    return list(r);
  }

  // ---- events ---------------------------------------------------------------
  class Event {
    constructor(type, init) {
      init = init || {};
      this.type = String(type);
      this.bubbles = !!init.bubbles;
      this.cancelable = !!init.cancelable;
      this.defaultPrevented = false;
      this.target = null;
      this.currentTarget = null;
      this.timeStamp = vnow;
      this.isTrusted = false;
      this.__stop = false;
    }
    preventDefault() { if (this.cancelable) this.defaultPrevented = true; }
    stopPropagation() { this.__stop = true; }
    stopImmediatePropagation() { this.__stop = true; this.__stopNow = true; }
  }
  class CustomEvent extends Event {
    constructor(type, init) { super(type, init); this.detail = init && init.detail !== undefined ? init.detail : null; }
  }
  // UI Events: the classes user input is delivered with.
  class UIEvent extends Event {
    constructor(type, init) { super(type, init); init = init || {}; this.view = init.view || null; this.detail = init.detail || 0; }
  }
  const modifierInit = (e, init) => {
    for (const k of ['ctrlKey', 'shiftKey', 'altKey', 'metaKey']) e[k] = !!init[k];
  };
  class MouseEvent extends UIEvent {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      for (const k of ['screenX', 'screenY', 'clientX', 'clientY', 'button', 'buttons', 'movementX', 'movementY']) this[k] = init[k] || 0;
      this.pageX = this.x = this.offsetX = this.clientX;
      this.pageY = this.y = this.offsetY = this.clientY;
      this.relatedTarget = init.relatedTarget || null;
      modifierInit(this, init);
      this.which = this.button + 1;
    }
    getModifierState(k) { return !!this[k.toLowerCase() + 'Key']; }
  }
  class PointerEvent extends MouseEvent {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.pointerId = init.pointerId || 1;
      this.pointerType = init.pointerType || 'mouse';
      this.isPrimary = init.isPrimary !== undefined ? !!init.isPrimary : true;
      this.width = this.height = 1;
      this.pressure = init.pressure || 0;
    }
  }
  class KeyboardEvent extends UIEvent {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.key = init.key || '';
      this.code = init.code || '';
      this.location = init.location || 0;
      this.repeat = !!init.repeat;
      this.isComposing = !!init.isComposing;
      modifierInit(this, init);
      // Legacy codes (UI Events Key Codes Appendix): what pages still read.
      this.keyCode = this.which = init.keyCode || legacyKeyCode(this.key);
      this.charCode = type === 'keypress' ? this.keyCode : 0;
    }
    getModifierState(k) { return !!this[k.toLowerCase() + 'Key']; }
  }
  KeyboardEvent.DOM_KEY_LOCATION_STANDARD = 0;
  function legacyKeyCode(key) {
    const named = { Enter: 13, Tab: 9, Backspace: 8, Escape: 27, ' ': 32, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, Delete: 46, Home: 36, End: 35, Shift: 16, Control: 17, Alt: 18, Meta: 91 };
    if (key in named) return named[key];
    if (key.length === 1) {
      const c = key.toUpperCase().charCodeAt(0);
      return c < 128 ? c : 229; // 229: input method composition
    }
    return 0;
  }
  class InputEvent extends UIEvent {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.data = init.data === undefined ? null : init.data;
      this.inputType = init.inputType || '';
      this.isComposing = !!init.isComposing;
    }
  }
  class FocusEvent extends UIEvent {
    constructor(type, init) { super(type, init); this.relatedTarget = (init && init.relatedTarget) || null; }
  }
  // The focused element (HTML §6.6.3), shared with the host's focus.
  let active = null;
  function moveFocus(to) {
    const prev = active;
    if (prev === to) return;
    active = to;
    if (prev) {
      prev.dispatchEvent(new FocusEvent('blur', { relatedTarget: to }));
      prev.dispatchEvent(new FocusEvent('focusout', { bubbles: true, relatedTarget: to }));
    }
    if (to) {
      to.dispatchEvent(new FocusEvent('focus', { relatedTarget: prev }));
      to.dispatchEvent(new FocusEvent('focusin', { bubbles: true, relatedTarget: prev }));
    }
  }
  function isFocusable(el) {
    const n = el.localName;
    if (el.hasAttribute('disabled') && /^(input|textarea|select|button)$/.test(n)) return false;
    return /^(input|textarea|select|button|iframe)$/.test(n) || (n === 'a' && el.hasAttribute('href'))
      || el.hasAttribute('tabindex') || el.getAttribute('contenteditable') === 'true' || el.getAttribute('contenteditable') === '';
  }
  // Activation behaviour of a script-clicked element: links navigate,
  // submit buttons submit their form.
  function activate(el) {
    for (let n = el; n; n = n.parentNode) {
      if (!(n instanceof Element)) break;
      if (n.localName === 'a' && n.hasAttribute('href')) { navigate(n.getAttribute('href')); return; }
      const type = (n.getAttribute('type') || '').toLowerCase();
      if ((n.localName === 'button' && type !== 'button' && type !== 'reset') || (n.localName === 'input' && (type === 'submit' || type === 'image'))) {
        const form = n.closest('form');
        if (form) form.requestSubmit(n);
        return;
      }
    }
  }
  // Navigation requested by script; the embedder performs it after the
  // current task (HTML §7.4.2: navigation is asynchronous).
  function navigate(u) {
    const r = H('resolve', String(u));
    if (!r) return;
    if (H('fullStacks')) H('log', 'info', `navigate to ${r} from ${new Error().stack.replace(/\s+/g, ' ')}`);
    H('navigate', r);
  }
  // HTML §8.1.7.3: constructible, so feature detection (core-js keeps
  // the native Promise only when it exists) sees a Chrome-like browser.
  // `unhandledrejection` itself is not dispatched yet.
  class PromiseRejectionEvent extends Event {
    constructor(type, init) {
      super(type, init);
      if (!init || !('promise' in init)) throw new TypeError("Failed to construct 'PromiseRejectionEvent': required member promise is undefined.");
      this.promise = init.promise;
      this.reason = init.reason;
    }
  }
  // Reports an exception (HTML §8.1.4.6 "report an exception"): an
  // `error` event at the global (window.onerror gets its five arguments),
  // then, unless a handler cancelled it, the console.
  let reportingError = false;
  function reportError(e) {
    let where = '';
    let frames = [];
    if (e && typeof e.stack === 'string') {
      frames = e.stack.split('\n').map((l) => l.trim()).filter((l) => l.startsWith('at '));
      if (frames.length) where = ` (${H('fullStacks') ? frames.join(' | ') : frames[0]})`;
    }
    let cancelled = false;
    if (!reportingError && typeof ErrorEvent === 'function') {
      reportingError = true;
      try {
        let text;
        try { text = String(e); } catch (x) { text = Object.prototype.toString.call(e); }
        const pos = frames.length ? /\(?([^()\s]+?):(\d+)(?::(\d+))?\)?$/.exec(frames[0]) : null;
        const filename = pos && /^(https?|file|blob):/.test(pos[1]) ? pos[1] : location.href;
        const ev = new ErrorEvent('error', { message: 'Uncaught ' + text, filename, lineno: pos ? Number(pos[2]) : 1, colno: pos && pos[3] ? Number(pos[3]) : 1, error: e, cancelable: true });
        cancelled = !ET.dispatchEvent.call(g, ev);
      } catch (x) { /* a failing handler must not hide the original error */ } finally { reportingError = false; }
    }
    if (!cancelled) H('log', 'error', 'Uncaught ' + (e && e.stack ? `${e.name}: ${e.message}${where}` : String(e)));
  }
  // The event being dispatched (`window.event`, HTML §8.1.8.4).
  let currentEvent;
  const ET = {
    addEventListener(type, fn, opts) {
      if (!fn) return;
      const l = this.__l || (this.__l = Object.create(null));
      const a = l[type] || (l[type] = []);
      if (!a.some((x) => x.fn === fn)) a.push({ fn, once: !!(opts && typeof opts === 'object' && opts.once) });
    },
    removeEventListener(type, fn) {
      const a = this.__l && this.__l[type];
      if (!a) return;
      const i = a.findIndex((x) => x.fn === fn);
      if (i >= 0) a.splice(i, 1);
    },
    dispatchEvent(ev) {
      ev.target = this;
      const path = [];
      for (let n = this; n; n = n === g ? null : n.parentNode || (n === document ? g : null)) {
        path.push(n);
        if (!ev.bubbles) break;
      }
      const outer = currentEvent;
      currentEvent = ev;
      try {
      for (const t of path) {
        ev.currentTarget = t;
        const a = t.__l && t.__l[ev.type];
        if (a) {
          for (const x of a.slice()) {
            if (x.once) t.removeEventListener(ev.type, x.fn);
            try {
              if (typeof x.fn === 'function') x.fn.call(t, ev);
              else if (x.fn && typeof x.fn.handleEvent === 'function') x.fn.handleEvent(ev);
            } catch (e) { reportError(e); }
            if (ev.__stopNow) break;
          }
        }
        const h = t['on' + ev.type];
        if (typeof h === 'function') {
          try {
            // window.onerror is called (message, source, lineno, colno, error)
            // and cancels the event by returning true.
            if (t === g && ev.type === 'error' && ev instanceof ErrorEvent) {
              if (h.call(t, ev.message, ev.filename, ev.lineno, ev.colno, ev.error) === true) ev.preventDefault();
            } else h.call(t, ev);
          } catch (e) { reportError(e); }
        }
        if (ev.__stop) break;
      }
      } finally { currentEvent = outer; }
      return !ev.defaultPrevented;
    },
  };
  class EventTarget {}
  Object.assign(EventTarget.prototype, ET);

  // ---- nodes ----------------------------------------------------------------
  class Node extends EventTarget {
    constructor(id) { super(); Object.defineProperty(this, '__id', { value: id }); }
    get nodeType() { return H('type', this.__id); }
    get nodeName() { return this.nodeType === 3 ? '#text' : this.nodeType === 8 ? '#comment' : '#node'; }
    get parentNode() { return wrap(H('parent', this.__id)); }
    get parentElement() { const p = this.parentNode; return p && p.nodeType === 1 ? p : null; }
    get childNodes() { return list(H('children', this.__id)); }
    get firstChild() { return this.childNodes[0] || null; }
    get lastChild() { const c = this.childNodes; return c[c.length - 1] || null; }
    get nextSibling() { return sibling(this, 1, false); }
    get previousSibling() { return sibling(this, -1, false); }
    get ownerDocument() { return this === document ? null : document; }
    get isConnected() { let n = this; while (n.parentNode) n = n.parentNode; return n === document; }
    get textContent() { return H('textContent', this.__id); }
    set textContent(v) {
      v = v === null ? '' : String(v);
      if (this.nodeType === 3 || this.nodeType === 8) { this.nodeValue = v; return; }
      moReplaceChildren(this, () => H('setTextContent', this.__id, v));
    }
    get nodeValue() { return this.nodeType === 3 || this.nodeType === 8 ? H('textContent', this.__id) : null; }
    set nodeValue(v) {
      if (this.nodeType !== 3 && this.nodeType !== 8) return;
      const old = moRegs.length ? H('textContent', this.__id) : null;
      H('setTextContent', this.__id, String(v));
      if (moRegs.length) moQueue('characterData', this, { oldValue: old });
    }
    hasChildNodes() { return this.childNodes.length > 0; }
    appendChild(c) { return insert(this, c, null); }
    insertBefore(c, ref) { return insert(this, c, ref || null); }
    removeChild(c) {
      if (!c || c.parentNode !== this) throw domError('NotFoundError', 'The node to be removed is not a child of this node.');
      if (moRegs.length) moRemoval(this, c);
      H('remove', c.__id);
      return c;
    }
    replaceChild(n, old) { insert(this, n, old); return this.removeChild(old); }
    contains(o) { for (let n = o; n; n = n.parentNode) if (n === this) return true; return false; }
    cloneNode(deep) { return wrap(H('clone', this.__id, !!deep)); }
    getRootNode() { let n = this; while (n.parentNode) n = n.parentNode; return n; }
    compareDocumentPosition() { return 0; }
    isEqualNode(o) { return o === this; }
    isSameNode(o) { return o === this; }
  }
  function sibling(node, dir, elementsOnly) {
    const p = node.parentNode;
    if (!p) return null;
    const c = p.childNodes;
    for (let i = c.indexOf(node) + dir; i >= 0 && i < c.length; i += dir) {
      if (!elementsOnly || c[i].nodeType === 1) return c[i];
    }
    return null;
  }
  class CharacterData extends Node {
    get data() { return this.textContent; }
    set data(v) { this.textContent = v; }
    get length() { return this.data.length; }
    remove() { const p = this.parentNode; if (p) p.removeChild(this); }
  }
  class Text extends CharacterData { get nodeName() { return '#text'; } get wholeText() { return this.data; } }
  class Comment extends CharacterData { get nodeName() { return '#comment'; } }
  class DocumentType extends Node { get nodeName() { return H('name', this.__id); } get name() { return this.nodeName; } }

  // Mixin: ParentNode / ChildNode.
  const parentNodeMixin = {
    get children() { return this.childNodes.filter((n) => n.nodeType === 1); },
    get firstElementChild() { return this.children[0] || null; },
    get lastElementChild() { const c = this.children; return c[c.length - 1] || null; },
    get childElementCount() { return this.children.length; },
    querySelector(s) { return qsa(this, s)[0] || null; },
    querySelectorAll(s) { return qsa(this, s); },
    getElementsByTagName(t) { return t === '*' ? qsa(this, '*') : qsa(this, String(t).replace(/[^\w-]/g, '')); },
    getElementsByClassName(c) {
      const names = String(c).trim().split(/\s+/).filter(Boolean);
      return names.length ? qsa(this, names.map((n) => '.' + CSS.escape(n)).join('')) : list([]);
    },
    append(...nodes) { for (const n of nodes) insert(this, toNode(n), null); },
    prepend(...nodes) { const f = this.firstChild; for (const n of nodes) insert(this, toNode(n), f); },
    replaceChildren(...nodes) { this.textContent = ''; this.append(...nodes); },
  };
  class DocumentFragment extends Node {
    get nodeName() { return '#document-fragment'; }
    getElementById(id) { return this.querySelector('#' + CSS.escape(String(id))); }
  }
  defineMixin(DocumentFragment, parentNodeMixin);

  function defineMixin(cls, mixin) {
    for (const k of Object.getOwnPropertyNames(mixin)) {
      Object.defineProperty(cls.prototype, k, Object.getOwnPropertyDescriptor(mixin, k));
    }
  }

  // ---- elements -------------------------------------------------------------
  const kebab = (p) => (p === 'cssFloat' ? 'float' : p.startsWith('--') ? p
    : p.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase()).replace(/^(webkit|moz|ms)-/, '-$1-'));
  function parseStyle(el) {
    const m = new Map();
    for (const d of (el.getAttribute('style') || '').split(';')) {
      const i = d.indexOf(':');
      if (i > 0) m.set(d.slice(0, i).trim().toLowerCase(), d.slice(i + 1).trim());
    }
    return m;
  }
  function writeStyle(el, m) {
    const s = [...m].map(([k, v]) => `${k}: ${v};`).join(' ');
    if (s) el.setAttribute('style', s); else el.removeAttribute('style');
  }
  function styleFor(el) {
    // Its target only gives it CSSStyleDeclaration's prototype (instanceof).
    return new Proxy(Object.create(CSSStyleDeclaration.prototype), {
      get(t, p) {
        if (typeof p !== 'string' || (p in Object.prototype && p !== 'constructor')) return t[p];
        switch (p) {
          case 'setProperty': return (k, v, prio) => {
            const m = parseStyle(el);
            k = String(k).toLowerCase();
            if (v === null || v === undefined || v === '') m.delete(k);
            else m.set(k, String(v) + (prio === 'important' ? ' !important' : ''));
            writeStyle(el, m);
          };
          case 'getPropertyValue': return (k) => parseStyle(el).get(String(k).toLowerCase()) || '';
          case 'getPropertyPriority': return () => '';
          case 'removeProperty': return (k) => {
            const m = parseStyle(el); k = String(k).toLowerCase();
            const v = m.get(k) || ''; m.delete(k); writeStyle(el, m); return v;
          };
          case 'cssText': return el.getAttribute('style') || '';
          case 'length': return parseStyle(el).size;
          case 'item': return (i) => [...parseStyle(el).keys()][i] || '';
          default: return parseStyle(el).get(kebab(p)) || '';
        }
      },
      set(_, p, v) {
        if (typeof p !== 'string') return true;
        if (p === 'cssText') { el.setAttribute('style', String(v)); return true; }
        const m = parseStyle(el);
        const k = kebab(p);
        if (v === null || v === undefined || v === '') m.delete(k); else m.set(k, String(v));
        writeStyle(el, m);
        return true;
      },
    });
  }
  class DOMTokenList {
    constructor(el, attr) { this.__el = el; this.__attr = attr; }
    __get() { return (this.__el.getAttribute(this.__attr) || '').split(/\s+/).filter(Boolean); }
    __set(a) { this.__el.setAttribute(this.__attr, a.join(' ')); }
    get length() { return this.__get().length; }
    get value() { return this.__el.getAttribute(this.__attr) || ''; }
    set value(v) { this.__el.setAttribute(this.__attr, String(v)); }
    item(i) { return this.__get()[i] || null; }
    contains(t) { return this.__get().includes(String(t)); }
    add(...ts) { const a = this.__get(); for (const t of ts) if (!a.includes(String(t))) a.push(String(t)); this.__set(a); }
    remove(...ts) { const r = ts.map(String); this.__set(this.__get().filter((x) => !r.includes(x))); }
    toggle(t, force) {
      t = String(t);
      const has = this.contains(t);
      const want = force === undefined ? !has : !!force;
      if (want && !has) this.add(t); else if (!want && has) this.remove(t);
      return want;
    }
    replace(a, b) { const l = this.__get(); const i = l.indexOf(String(a)); if (i < 0) return false; l[i] = String(b); this.__set(l); return true; }
    forEach(f, self) { this.__get().forEach(f, self); }
    toString() { return this.value; }
    [Symbol.iterator]() { return this.__get()[Symbol.iterator](); }
  }
  // Attributes that (re)start an image load or reset a canvas.
  function mediaAttr(el, n) {
    n = String(n).toLowerCase();
    if (n !== 'src' && n !== 'crossorigin' && n !== 'width' && n !== 'height') return;
    const name = H('name', el.__id);
    if (name === 'img' && (n === 'src' || n === 'crossorigin')) imageLoad(el);
    else if (name === 'canvas' && (n === 'width' || n === 'height')) canvasResized(el);
    else if ((name === 'video' || name === 'audio') && n === 'src') mediaLoad(el);
  }
  const camelToData = (p) => 'data-' + p.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
  const dataToCamel = (a) => a.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());

  class Element extends Node {
    get nodeName() { return this.tagName; }
    get tagName() { return H('name', this.__id).toUpperCase(); }
    get localName() { return H('name', this.__id); }
    get namespaceURI() { return 'http://www.w3.org/1999/xhtml'; }
    getAttribute(n) { return H('getAttr', this.__id, String(n)); }
    setAttribute(n, v) {
      const old = moRegs.length ? this.getAttribute(n) : null;
      H('setAttr', this.__id, String(n), String(v));
      if (moRegs.length) moQueue('attributes', this, { attributeName: String(n).toLowerCase(), oldValue: old });
      if (/^(href|rel)$/i.test(n)) startLinkLoad(this);
      mediaAttr(this, n);
    }
    removeAttribute(n) {
      const old = moRegs.length ? this.getAttribute(n) : null;
      H('removeAttr', this.__id, String(n));
      mediaAttr(this, n);
      if (old !== null) moQueue('attributes', this, { attributeName: String(n).toLowerCase(), oldValue: old });
    }
    hasAttribute(n) { return this.getAttribute(n) !== null; }
    toggleAttribute(n, force) {
      const want = force === undefined ? !this.hasAttribute(n) : !!force;
      if (want) this.setAttribute(n, ''); else this.removeAttribute(n);
      return want;
    }
    getAttributeNS(_, n) { return this.getAttribute(n); }
    setAttributeNS(_, n, v) { this.setAttribute(n, v); }
    getAttributeNames() { return this.attributes.map((a) => a.name); }
    get attributes() {
      const a = H('attrs', this.__id) || [];
      const out = [];
      for (let i = 0; i < a.length; i += 2) out.push({ name: a[i], value: a[i + 1], nodeName: a[i], nodeValue: a[i + 1] });
      out.item = (i) => out[i] || null;
      out.getNamedItem = (n) => out.find((x) => x.name === String(n).toLowerCase()) || null;
      return out;
    }
    get id() { return this.getAttribute('id') || ''; }
    set id(v) { this.setAttribute('id', v); }
    get className() { return this.getAttribute('class') || ''; }
    set className(v) { this.setAttribute('class', v); }
    get classList() { return new DOMTokenList(this, 'class'); }
    get innerHTML() { return H('innerHTML', this.__id); }
    set innerHTML(v) { moReplaceChildren(this, () => H('setInnerHTML', this.__id, v === null ? '' : String(v))); startLinkLoads(this); }
    get outerHTML() { return H('outerHTML', this.__id); }
    set outerHTML(v) { const p = this.parentNode; if (p) { insert(p, wrap(H('parseFragment', String(v))), this); p.removeChild(this); } }
    insertAdjacentHTML(pos, html) { this.insertAdjacentElement(pos, wrap(H('parseFragment', String(html)))); }
    insertAdjacentText(pos, text) { this.insertAdjacentElement(pos, new Text(H('text', String(text)))); }
    insertAdjacentElement(pos, el) {
      switch (String(pos).toLowerCase()) {
        case 'beforebegin': if (this.parentNode) insert(this.parentNode, el, this); break;
        case 'afterbegin': insert(this, el, this.firstChild); break;
        case 'beforeend': insert(this, el, null); break;
        case 'afterend': if (this.parentNode) insert(this.parentNode, el, this.nextSibling); break;
        default: throw domError('SyntaxError', `'${pos}' is not a valid position.`);
      }
      return el;
    }
    get nextElementSibling() { return sibling(this, 1, true); }
    get previousElementSibling() { return sibling(this, -1, true); }
    matches(s) {
      const r = H('matches', this.__id, String(s));
      if (r === null) throw domError('SyntaxError', `'${s}' is not a valid selector.`);
      return r;
    }
    webkitMatchesSelector(s) { return this.matches(s); }
    closest(s) { for (let n = this; n && n.nodeType === 1; n = n.parentNode) if (n.matches(s)) return n; return null; }
    remove() { const p = this.parentNode; if (p) p.removeChild(this); }
    before(...nodes) { const p = this.parentNode; if (p) for (const n of nodes) insert(p, toNode(n), this); }
    after(...nodes) { const p = this.parentNode; if (p) { const r = this.nextSibling; for (const n of nodes) insert(p, toNode(n), r); } }
    replaceWith(...nodes) { const p = this.parentNode; if (p) { this.before(...nodes); p.removeChild(this); } }
    get style() { return styleFor(this); }
    set style(v) { this.setAttribute('style', String(v)); }
    get dataset() {
      const el = this;
      return new Proxy({}, {
        get(_, p) { if (typeof p !== 'string') return undefined; const v = el.getAttribute(camelToData(p)); return v === null ? undefined : v; },
        set(_, p, v) { el.setAttribute(camelToData(String(p)), String(v)); return true; },
        deleteProperty(_, p) { el.removeAttribute(camelToData(String(p))); return true; },
        has(_, p) { return el.hasAttribute(camelToData(String(p))); },
        ownKeys() { return el.getAttributeNames().filter((n) => n.startsWith('data-')).map(dataToCamel); },
        getOwnPropertyDescriptor(_, p) {
          const v = el.getAttribute(camelToData(String(p)));
          return v === null ? undefined : { value: v, enumerable: true, configurable: true, writable: true };
        },
      });
    }
    get hidden() { return this.hasAttribute('hidden'); }
    set hidden(v) { this.toggleAttribute('hidden', !!v); }
    // Layout is not available to scripts yet (FR-JS-5).
    getBoundingClientRect() { return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 }; }
    getClientRects() { return []; }
    focus() {
      if (!this.isConnected) return;
      moveFocus(this);
      H('focus', this.__id);
    }
    blur() {
      if (active !== this) return;
      moveFocus(null);
      H('focus', null);
    }
    // Script-initiated click (HTML §6.4.3): fires `click`, then the
    // element's activation behaviour unless cancelled.
    click() {
      if (this.disabled) return;
      if (this.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, view: g, detail: 1 }))) activate(this);
    }
  }
  defineMixin(Element, parentNodeMixin);
  class HTMLElement extends Element {}

  // Reflected attributes (HTML §2.6.1), on HTMLElement for simplicity.
  for (const a of ['title', 'lang', 'dir', 'name', 'type', 'alt', 'placeholder', 'rel', 'target', 'action', 'method', 'content', 'charset', 'media']) {
    Object.defineProperty(HTMLElement.prototype, a, {
      get() { return this.getAttribute(a) || ''; },
      set(v) { this.setAttribute(a, v); },
      configurable: true,
    });
  }
  for (const a of ['src', 'href']) {
    Object.defineProperty(HTMLElement.prototype, a, {
      get() { const v = this.getAttribute(a); return v === null ? '' : H('resolve', v) || v; },
      set(v) { this.setAttribute(a, v); },
      configurable: true,
    });
  }
  for (const a of ['disabled', 'checked', 'selected', 'required', 'readOnly', 'multiple', 'async', 'defer', 'noModule']) {
    const attr = a.toLowerCase();
    Object.defineProperty(HTMLElement.prototype, a, {
      get() { return this.hasAttribute(attr); },
      set(v) { this.toggleAttribute(attr, !!v); },
      configurable: true,
    });
  }
  Object.defineProperty(HTMLElement.prototype, 'value', {
    get() { return this.localName === 'textarea' ? this.textContent : this.getAttribute('value') || ''; },
    set(v) { if (this.localName === 'textarea') this.textContent = v; else this.setAttribute('value', v); },
    configurable: true,
  });
  Object.defineProperty(HTMLElement.prototype, 'text', {
    get() { return this.textContent; },
    set(v) { this.textContent = v; },
    configurable: true,
  });
  Object.defineProperty(HTMLElement.prototype, 'innerText', {
    get() { return this.textContent; },
    set(v) { this.textContent = v; },
    configurable: true,
  });

  // Interface objects pages test with `instanceof` or feature-detect.
  const elementClasses = Object.create(null);
  for (const [name, tags] of Object.entries({
    HTMLDivElement: ['div'], HTMLSpanElement: ['span'], HTMLAnchorElement: ['a'], HTMLImageElement: ['img'],
    HTMLScriptElement: ['script'], HTMLStyleElement: ['style'], HTMLLinkElement: ['link'], HTMLInputElement: ['input'],
    HTMLButtonElement: ['button'], HTMLFormElement: ['form'], HTMLTextAreaElement: ['textarea'], HTMLSelectElement: ['select'],
    HTMLParagraphElement: ['p'], HTMLBodyElement: ['body'], HTMLHeadElement: ['head'], HTMLHtmlElement: ['html'],
    HTMLIFrameElement: ['iframe'], HTMLCanvasElement: ['canvas'], HTMLVideoElement: ['video'], HTMLTemplateElement: ['template'],
    HTMLMetaElement: ['meta'], HTMLUListElement: ['ul'], HTMLLIElement: ['li'], HTMLTableElement: ['table'],
    HTMLAreaElement: ['area'], HTMLAudioElement: ['audio'], HTMLSourceElement: ['source'],
  })) {
    const cls = { [name]: class extends HTMLElement {} }[name];
    g[name] = cls;
    for (const t of tags) elementClasses[t] = cls;
  }
  // Text control selection (HTML §4.10.20): tracked per element; the
  // embedder's caret is not mirrored, so it defaults to the value's end.
  for (const cls of [g.HTMLInputElement, g.HTMLTextAreaElement]) {
    const sel = (el) => {
      const n = el.value.length;
      const s = el.__sel || [n, n, 'none'];
      return [Math.min(s[0], n), Math.min(s[1], n), s[2]];
    };
    Object.defineProperties(cls.prototype, {
      selectionStart: { get() { return sel(this)[0]; }, set(v) { const s = sel(this); this.__sel = [v >>> 0, Math.max(v >>> 0, s[1]), s[2]]; }, configurable: true },
      selectionEnd: { get() { return sel(this)[1]; }, set(v) { const s = sel(this); this.__sel = [Math.min(s[0], v >>> 0), v >>> 0, s[2]]; }, configurable: true },
      selectionDirection: { get() { return sel(this)[2]; }, set(v) { const s = sel(this); this.__sel = [s[0], s[1], String(v)]; }, configurable: true },
    });
    Object.assign(cls.prototype, {
      setSelectionRange(a, b, dir) { a >>>= 0; b >>>= 0; this.__sel = [Math.min(a, b), b, dir || 'none']; },
      select() { this.__sel = [0, this.value.length, 'none']; },
      setRangeText(text, start, end) {
        const [s0, e0] = sel(this);
        const a = start === undefined ? s0 : start, b = end === undefined ? e0 : end;
        const v = this.value;
        this.value = v.slice(0, a) + text + v.slice(b);
        this.__sel = [a + String(text).length, a + String(text).length, 'none'];
      },
    });
  }
  // ---- <img> loading (HTML §4.8.4.3) ------------------------------------------------
  // An image loads when its `src` is set by script (`new Image()`,
  // `img.src = …`), or when script first looks at a parsed image (its
  // `complete`/`naturalWidth`, `decode()`, an `onload`/`load` listener):
  // the host fetches and decodes it, then `load` or `error` fires in a
  // task. The decoded pixels stay in the host for `drawImage`
  // (FR-CANVAS-1). The page's own rendering of images is the engine's.
  const imgStates = new WeakMap(); // <img> → { src, status, w, h, url, waiters }
  function imageLoad(el) {
    const src = el.getAttribute('src');
    const old = imgStates.get(el);
    const cors = el.getAttribute('crossorigin') !== null;
    if (old && old.src === src && old.cors === cors) return old;
    const st = { src, cors, status: 'none', w: 0, h: 0, url: '', waiters: [] };
    imgStates.set(el, st);
    H('imgDrop', el.__id);
    const finish = (r) => {
      if (imgStates.get(el) !== st) return; // superseded by a new src
      if (r) { st.status = 'ok'; st.w = r[0]; st.h = r[1]; } else st.status = 'error';
      const waiters = st.waiters.splice(0);
      el.dispatchEvent(new Event(r ? 'load' : 'error'));
      for (const w of waiters) w(st);
    };
    if (src === null) return st;
    let u = null;
    try { const abs = src.trim() === '' ? null : H('resolve', src); u = abs === null ? null : new URL(abs); } catch (e) { u = null; }
    st.status = 'loading';
    if (u === null) { addTimer(() => finish(null), 0, [], false); return st; }
    st.url = u.href;
    if (u.protocol === 'blob:') {
      const b = blobUrls.get(u.href);
      addTimer(() => finish(b ? H('imgBytes', el.__id, bytesToStr(b.__bytes)) : null), 0, [], false);
      return st;
    }
    const id = H('imgStart', u.href, cors);
    whenArrived(id, () => finish(id === null ? null : H('imgTake', el.__id, id)));
    return st;
  }
  // For canvas.js: the state of an image, starting its load if needed.
  const imageState = (el) => imgStates.get(el) || imageLoad(el);
  const imgProto = g.HTMLImageElement.prototype;
  const imgNatural = (el, i) => { const st = imageState(el); return st.status === 'ok' ? (i ? st.h : st.w) : 0; };
  const imgSize = (el, attr, i) => {
    const v = parseInt(el.getAttribute(attr), 10);
    return Number.isFinite(v) && v >= 0 ? v : imgNatural(el, i);
  };
  Object.defineProperties(imgProto, {
    complete: { get() { const s = imageState(this).status; return s !== 'loading'; }, configurable: true, enumerable: true },
    naturalWidth: { get() { return imgNatural(this, 0); }, configurable: true, enumerable: true },
    naturalHeight: { get() { return imgNatural(this, 1); }, configurable: true, enumerable: true },
    width: { get() { return imgSize(this, 'width', 0); }, set(v) { this.setAttribute('width', String(v >>> 0)); }, configurable: true, enumerable: true },
    height: { get() { return imgSize(this, 'height', 1); }, set(v) { this.setAttribute('height', String(v >>> 0)); }, configurable: true, enumerable: true },
    currentSrc: { get() { const st = imageState(this); return st.status === 'ok' ? st.url : ''; }, configurable: true, enumerable: true },
    crossOrigin: {
      get() { const v = this.getAttribute('crossorigin'); return v === null ? null : v.toLowerCase() === 'use-credentials' ? 'use-credentials' : 'anonymous'; },
      set(v) { if (v === null || v === undefined) this.removeAttribute('crossorigin'); else this.setAttribute('crossorigin', v); },
      configurable: true, enumerable: true,
    },
    x: { get() { return 0; }, configurable: true, enumerable: true },
    y: { get() { return 0; }, configurable: true, enumerable: true },
  });
  for (const a of ['srcset', 'sizes', 'loading', 'decoding', 'referrerPolicy', 'useMap', 'fetchPriority']) {
    const attr = a.toLowerCase();
    Object.defineProperty(imgProto, a, { get() { return this.getAttribute(attr) || (a === 'decoding' || a === 'loading' || a === 'fetchPriority' ? 'auto' : ''); }, set(v) { this.setAttribute(attr, v); }, configurable: true, enumerable: true });
  }
  Object.defineProperty(imgProto, 'isMap', { get() { return this.hasAttribute('ismap'); }, set(v) { this.toggleAttribute('ismap', !!v); }, configurable: true, enumerable: true });
  imgProto.decode = function decode() {
    const st = imageState(this);
    const settle = (s, ok, no) => (s.status === 'ok' ? ok() : no(domError('EncodingError', 'The source image cannot be decoded.')));
    return new Promise((resolve, reject) => {
      if (st.status === 'loading') st.waiters.push((s) => settle(s, resolve, reject));
      else if (st.status === 'none') reject(domError('EncodingError', 'The source image cannot be decoded.'));
      else settle(st, resolve, reject);
    });
  };
  // Listening for an image's load starts loading a parsed image.
  imgProto.addEventListener = function addEventListener(type, fn, opts) {
    if (type === 'load' || type === 'error') imageState(this);
    return ET.addEventListener.call(this, type, fn, opts);
  };
  for (const n of ['load', 'error']) {
    Object.defineProperty(imgProto, 'on' + n, {
      get() { return this.__h && this.__h[n] || null; },
      set(f) { (this.__h || (this.__h = Object.create(null)))[n] = typeof f === 'function' ? f : null; if (f) imageState(this); },
      configurable: true,
      enumerable: true,
    });
  }

  // ---- <video> and <audio> (HTML §4.8.11) ----------------------------------------------
  // Chrominos decodes no media: `canPlayType` answers "" and every source
  // fails as unsupported, as in a browser without the format: the load
  // algorithm runs (loadstart, then error with MEDIA_ERR_SRC_NOT_SUPPORTED)
  // and `play()` rejects with NotSupportedError. Pages fall back to their
  // poster or static content.
  class MediaError {
    get code() { return this.__code; }
    get message() { return this.__msg; }
  }
  Object.assign(MediaError, { MEDIA_ERR_ABORTED: 1, MEDIA_ERR_NETWORK: 2, MEDIA_ERR_DECODE: 3, MEDIA_ERR_SRC_NOT_SUPPORTED: 4 });
  for (const [k, v] of Object.entries(MediaError)) Object.defineProperty(MediaError.prototype, k, { value: v });
  class TimeRanges {
    get length() { return 0; }
    start(i) { throw domError('IndexSizeError', `Failed to execute 'start' on 'TimeRanges': The index provided (${i >>> 0}) is greater than or equal to the maximum bound (0).`); }
    end(i) { throw domError('IndexSizeError', `Failed to execute 'end' on 'TimeRanges': The index provided (${i >>> 0}) is greater than or equal to the maximum bound (0).`); }
  }
  const HTMLMediaElement = class HTMLMediaElement extends HTMLElement {};
  const MEDIA_CONST = { NETWORK_EMPTY: 0, NETWORK_IDLE: 1, NETWORK_LOADING: 2, NETWORK_NO_SOURCE: 3, HAVE_NOTHING: 0, HAVE_METADATA: 1, HAVE_CURRENT_DATA: 2, HAVE_FUTURE_DATA: 3, HAVE_ENOUGH_DATA: 4 };
  for (const [k, v] of Object.entries(MEDIA_CONST)) {
    Object.defineProperty(HTMLMediaElement, k, { value: v, enumerable: true });
    Object.defineProperty(HTMLMediaElement.prototype, k, { value: v, enumerable: true });
  }
  for (const C of [g.HTMLVideoElement, g.HTMLAudioElement]) {
    Object.setPrototypeOf(C, HTMLMediaElement);
    Object.setPrototypeOf(C.prototype, HTMLMediaElement.prototype);
  }
  for (const C of [HTMLMediaElement, MediaError, TimeRanges, g.HTMLVideoElement, g.HTMLAudioElement, g.HTMLSourceElement]) {
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    Object.defineProperty(g, C.name, { value: C, writable: true, configurable: true, enumerable: false });
  }
  const mediaStates = new WeakMap();
  // Sticky user activation (HTML §6.4.1): set by the first trusted click
  // or key press.
  let stickyActivation = false;
  function mediaState(el) {
    let st = mediaStates.get(el);
    if (!st) {
      st = { network: 0, error: null, paused: true, time: 0, volume: 1, muted: el.hasAttribute('muted'), rate: 1, defaultRate: 1, pending: [], gen: 0, currentSrc: '' };
      mediaStates.set(el, st);
    }
    return st;
  }
  const fireMedia = (el, type) => el.dispatchEvent(new Event(type));
  // The media element load algorithm (§4.8.11.5) and resource selection,
  // ending in failure: nothing is fetched, as nothing could be decoded.
  function mediaLoad(el) {
    const st = mediaState(el);
    const gen = ++st.gen;
    for (const p of st.pending.splice(0)) p.reject(domError('AbortError', 'The play() request was interrupted by a new load request.'));
    if (st.network === 2 || st.network === 1) addTimer(() => fireMedia(el, 'abort'), 0, [], false);
    if (st.network !== 0) {
      addTimer(() => fireMedia(el, 'emptied'), 0, [], false);
      st.time = 0;
    }
    st.error = null;
    st.paused = true;
    st.network = 3; // NETWORK_NO_SOURCE until a source is chosen
    const srcAttr = el.getAttribute('src');
    const source = srcAttr === null ? Array.from(el.children).find((c) => H('name', c.__id) === 'source' && c.getAttribute('src')) : null;
    if (srcAttr === null && !source) {
      // No source: NETWORK_NO_SOURCE until the stable state, then empty.
      nativeThen.call(resolvedPromise, () => { if (st.gen === gen) st.network = 0; });
      return;
    }
    const raw = srcAttr !== null ? srcAttr : source.getAttribute('src');
    nativeThen.call(resolvedPromise, () => {
      if (st.gen !== gen) return;
      let abs = '';
      try { abs = raw === '' ? '' : String(H('resolve', raw) || ''); } catch (e) { abs = ''; }
      st.currentSrc = abs;
      st.network = 2;
      addTimer(() => {
        if (st.gen !== gen) return;
        fireMedia(el, 'loadstart');
        addTimer(() => {
          if (st.gen !== gen) return;
          const err = Object.create(MediaError.prototype);
          Object.defineProperties(err, { __code: { value: 4 }, __msg: { value: abs ? 'MEDIA_ELEMENT_ERROR: Format error' : 'MEDIA_ELEMENT_ERROR: Empty src attribute' } });
          st.error = err;
          st.network = 3;
          for (const p of st.pending.splice(0)) p.reject(domError('NotSupportedError', 'The element has no supported sources.'));
          // With <source> children the error goes to the <source> element.
          fireMedia(srcAttr !== null ? el : source, 'error');
        }, 0, [], false);
      }, 0, [], false);
    });
  }
  const mediaProto = HTMLMediaElement.prototype;
  const boolAttr = (proto, prop, attr) => Object.defineProperty(proto, prop, {
    get() { return this.hasAttribute(attr); },
    set(v) { if (v) this.setAttribute(attr, ''); else this.removeAttribute(attr); },
    configurable: true, enumerable: true,
  });
  for (const [prop, attr] of [['autoplay', 'autoplay'], ['loop', 'loop'], ['controls', 'controls'], ['defaultMuted', 'muted']]) boolAttr(mediaProto, prop, attr);
  boolAttr(g.HTMLVideoElement.prototype, 'playsInline', 'playsinline');
  boolAttr(g.HTMLVideoElement.prototype, 'disablePictureInPicture', 'disablepictureinpicture');
  const urlAttr = (proto, prop) => Object.defineProperty(proto, prop, {
    get() { const v = this.getAttribute(prop); if (v === null) return ''; try { return String(H('resolve', v) || v); } catch (e) { return v; } },
    set(v) { this.setAttribute(prop, String(v)); },
    configurable: true, enumerable: true,
  });
  urlAttr(mediaProto, 'src');
  urlAttr(g.HTMLVideoElement.prototype, 'poster');
  urlAttr(g.HTMLSourceElement.prototype, 'src');
  for (const k of ['type', 'media', 'srcset', 'sizes']) {
    Object.defineProperty(g.HTMLSourceElement.prototype, k, { get() { return this.getAttribute(k) || ''; }, set(v) { this.setAttribute(k, String(v)); }, configurable: true, enumerable: true });
  }
  Object.defineProperties(mediaProto, {
    preload: {
      get() { const v = (this.getAttribute('preload') || '').toLowerCase(); return ['none', 'metadata', 'auto'].includes(v) ? v : v === '' && this.hasAttribute('preload') ? 'auto' : 'metadata'; },
      set(v) { this.setAttribute('preload', String(v)); }, configurable: true, enumerable: true,
    },
    crossOrigin: {
      get() { const v = this.getAttribute('crossorigin'); return v === null ? null : v.toLowerCase() === 'use-credentials' ? 'use-credentials' : 'anonymous'; },
      set(v) { if (v === null) this.removeAttribute('crossorigin'); else this.setAttribute('crossorigin', String(v)); }, configurable: true, enumerable: true,
    },
    currentSrc: { get() { return mediaState(this).currentSrc; }, configurable: true, enumerable: true },
    networkState: { get() { return mediaState(this).network; }, configurable: true, enumerable: true },
    readyState: { get() { return 0; }, configurable: true, enumerable: true },
    error: { get() { return mediaState(this).error; }, configurable: true, enumerable: true },
    paused: { get() { return mediaState(this).paused; }, configurable: true, enumerable: true },
    ended: { get() { return false; }, configurable: true, enumerable: true },
    seeking: { get() { return false; }, configurable: true, enumerable: true },
    duration: { get() { return NaN; }, configurable: true, enumerable: true },
    currentTime: {
      get() { return mediaState(this).time; },
      set(v) {
        v = Number(v);
        if (!Number.isFinite(v)) throw new TypeError("Failed to set the 'currentTime' property on 'HTMLMediaElement': The provided double value is non-finite.");
        mediaState(this).time = v;
      }, configurable: true, enumerable: true,
    },
    volume: {
      get() { return mediaState(this).volume; },
      set(v) {
        v = Number(v);
        if (!Number.isFinite(v)) throw new TypeError("Failed to set the 'volume' property on 'HTMLMediaElement': The provided double value is non-finite.");
        if (v < 0 || v > 1) throw domError('IndexSizeError', `Failed to set the 'volume' property on 'HTMLMediaElement': The volume provided (${v}) is outside the range [0, 1].`);
        if (v !== mediaState(this).volume) { mediaState(this).volume = v; addTimer(() => fireMedia(this, 'volumechange'), 0, [], false); }
      }, configurable: true, enumerable: true,
    },
    muted: {
      get() { return mediaState(this).muted; },
      set(v) { v = !!v; if (v !== this.muted) { mediaState(this).muted = v; addTimer(() => fireMedia(this, 'volumechange'), 0, [], false); } }, configurable: true, enumerable: true,
    },
    playbackRate: { get() { return mediaState(this).rate; }, set(v) { mediaState(this).rate = Number(v); }, configurable: true, enumerable: true },
    defaultPlaybackRate: { get() { return mediaState(this).defaultRate; }, set(v) { mediaState(this).defaultRate = Number(v); }, configurable: true, enumerable: true },
    buffered: { get() { return Object.create(TimeRanges.prototype); }, configurable: true, enumerable: true },
    played: { get() { return Object.create(TimeRanges.prototype); }, configurable: true, enumerable: true },
    seekable: { get() { return Object.create(TimeRanges.prototype); }, configurable: true, enumerable: true },
    textTracks: { get() { return Object.assign(Object.create(null), { length: 0 }); }, configurable: true, enumerable: true },
  });
  Object.assign(mediaProto, {
    load() { mediaLoad(this); },
    canPlayType(type) { void type; return ''; },
    play() {
      const st = mediaState(this);
      return new Promise((resolve, reject) => {
        // Autoplay policy: sound needs a user gesture first.
        if (!this.muted && !stickyActivation) {
          reject(domError('NotAllowedError', "play() failed because the user didn't interact with the document first. https://goo.gl/xX8pDD"));
          return;
        }
        if (st.error && st.error.code === 4) { reject(domError('NotSupportedError', 'The element has no supported sources.')); return; }
        if (st.network === 0) mediaLoad(this);
        // Playback is requested (§4.8.11.8 play): `paused` turns false and
        // `play` fires; the promise waits for a source, and rejects when it
        // fails (or stays pending while there is none, as in Chrome).
        if (st.paused) {
          st.paused = false;
          addTimer(() => fireMedia(this, 'play'), 0, [], false);
        }
        st.pending.push({ resolve, reject });
      });
    },
    pause() {
      const st = mediaState(this);
      if (st.network === 0) mediaLoad(this);
      if (!st.paused) {
        st.paused = true;
        for (const p of st.pending.splice(0)) p.reject(domError('AbortError', 'The play() request was interrupted by a call to pause().'));
        addTimer(() => { fireMedia(this, 'timeupdate'); fireMedia(this, 'pause'); }, 0, [], false);
      }
    },
    fastSeek(t) { this.currentTime = t; },
    addTextTrack() { throw domError('NotSupportedError', "Failed to execute 'addTextTrack' on 'HTMLMediaElement': Not supported."); },
  });
  Object.defineProperties(g.HTMLVideoElement.prototype, {
    videoWidth: { get() { return 0; }, configurable: true, enumerable: true },
    videoHeight: { get() { return 0; }, configurable: true, enumerable: true },
    width: { get() { return Number.parseInt(this.getAttribute('width'), 10) >>> 0; }, set(v) { this.setAttribute('width', String(v >>> 0)); }, configurable: true, enumerable: true },
    height: { get() { return Number.parseInt(this.getAttribute('height'), 10) >>> 0; }, set(v) { this.setAttribute('height', String(v >>> 0)); }, configurable: true, enumerable: true },
  });
  Object.assign(g.HTMLVideoElement.prototype, {
    getVideoPlaybackQuality() { return { creationTime: performance.now(), droppedVideoFrames: 0, totalVideoFrames: 0, corruptedVideoFrames: 0 }; },
    requestPictureInPicture() { return Promise.reject(domError('NotSupportedError', 'Picture-in-Picture is not supported.')); },
    requestVideoFrameCallback() { return 0; },
    cancelVideoFrameCallback() {},
  });

  // ---- <canvas> (HTML §4.12.5) ---------------------------------------------------------
  // `width`/`height` reflect the attributes (300×150 by default); setting
  // either, even to the same value, resets the bitmap and the context.
  // The 2D context itself is in canvas.js, loaded on first use.
  const canvasProto = g.HTMLCanvasElement.prototype;
  const canvasDim = (el, attr, def) => {
    const m = /^[\t\n\f\r ]*\+?(\d+)/.exec(el.getAttribute(attr) || '');
    return m ? Number(m[1]) : def;
  };
  let canvasApi = null; // canvas.js's installer result, once loaded
  function loadCanvas() {
    // Built here: some of these are defined further down the prelude.
    if (!canvasApi) {
      canvasApi = (0, eval)(H('canvasSource'))({
        H, g, domError, addTimer, Blob, bytesToStr, strToBytes, document, imageState,
        canvasSize: (el) => [canvasDim(el, 'width', 300), canvasDim(el, 'height', 150)],
      });
    }
    return canvasApi;
  }
  // Attribute changes on a canvas with a context reset it.
  const canvasResized = (el) => { if (canvasApi) canvasApi.resized(el); };
  Object.defineProperties(canvasProto, {
    width: { get() { return canvasDim(this, 'width', 300); }, set(v) { this.setAttribute('width', String(v >>> 0)); }, configurable: true, enumerable: true },
    height: { get() { return canvasDim(this, 'height', 150); }, set(v) { this.setAttribute('height', String(v >>> 0)); }, configurable: true, enumerable: true },
  });
  // Installed lazily: these accessors load canvas.js, which replaces them.
  const lazyCanvas = [
    [canvasProto, 'getContext'], [canvasProto, 'toDataURL'], [canvasProto, 'toBlob'], [canvasProto, 'captureStream'], [canvasProto, 'transferControlToOffscreen'],
    [g, 'CanvasRenderingContext2D'], [g, 'CanvasGradient'], [g, 'CanvasPattern'], [g, 'ImageData'], [g, 'Path2D'], [g, 'TextMetrics'],
    [g, 'DOMMatrix'], [g, 'DOMMatrixReadOnly'], [g, 'DOMPoint'], [g, 'DOMPointReadOnly'], [g, 'ImageBitmap'], [g, 'createImageBitmap'],
  ];
  for (const [o, k] of lazyCanvas) {
    Object.defineProperty(o, k, {
      configurable: true,
      enumerable: o !== g || /^[a-z]/.test(k),
      get() { loadCanvas(); return o[k]; },
      set(v) { loadCanvas(); Object.defineProperty(o, k, { value: v, writable: true, configurable: true, enumerable: false }); },
    });
  }

  // Form submission (HTML §4.10.21.3): the host builds the request from
  // the form's controls, as for a user submission.
  Object.assign(g.HTMLFormElement.prototype, {
    submit() { H('submitForm', this.__id); },
    requestSubmit(submitter) {
      const e = new Event('submit', { bubbles: true, cancelable: true });
      e.submitter = submitter || null;
      if (this.dispatchEvent(e)) H('submitForm', this.__id);
    },
    reset() {},
  });
  Object.defineProperty(g.HTMLFormElement.prototype, 'elements', {
    get() { return this.querySelectorAll('input,select,textarea,button'); },
    configurable: true,
  });
  // HTMLHyperlinkElementUtils (HTML §4.6.1): URL parts of `href` on <a>
  // and <area>; libraries (axios's isURLSameOrigin) parse URLs this way.
  for (const cls of [g.HTMLAnchorElement, g.HTMLAreaElement]) {
    const parsed = (el) => {
      const v = el.getAttribute('href');
      if (v === null) return null;
      const abs = H('resolve', v);
      try { return abs === null ? null : new URL(abs); } catch (e) { return null; }
    };
    for (const f of ['protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'origin']) {
      Object.defineProperty(cls.prototype, f, {
        get() { const u = parsed(this); return u ? u[f] : f === 'protocol' ? ':' : ''; },
        set(v) {
          if (f === 'origin') return;
          const u = parsed(this);
          if (!u) return;
          u[f] = v;
          this.setAttribute('href', u.href);
        },
        configurable: true,
      });
    }
    cls.prototype.toString = function () { return this.href; };
  }
  class SVGElement extends Element {}
  elementClasses.svg = SVGElement;

  // ---- document -------------------------------------------------------------
  class Document extends Node {
    get nodeName() { return '#document'; }
    get documentElement() { return wrap(H('documentElement')); }
    get head() { return wrap(H('head')); }
    get body() { return wrap(H('body')); }
    get currentScript() { return wrap(H('currentScript')); }
    get defaultView() { return g; }
    get location() { return location; }
    set location(v) { location.assign(v); }
    get fonts() { return fonts; }
    get URL() { return location.href; }
    get documentURI() { return location.href; }
    get title() { const t = this.querySelector('title'); return t ? t.textContent.trim() : ''; }
    set title(v) {
      let t = this.querySelector('title');
      if (!t && this.head) { t = this.createElement('title'); this.head.appendChild(t); }
      if (t) t.textContent = v;
    }
    get compatMode() { return 'CSS1Compat'; }
    get characterSet() { return 'UTF-8'; }
    get charset() { return 'UTF-8'; }
    get visibilityState() { return 'visible'; }
    get hidden() { return false; }
    get referrer() { return ''; }
    get scrollingElement() { return this.documentElement; }
    get activeElement() { return active && active.isConnected ? active : this.body; }
    getSelection() { return selection; }
    createRange() { return new Range(); }
    hasFocus() { return true; }
    getElementById(id) { return wrap(H('byId', String(id))); }
    createElement(tag) {
      const id = H('create', String(tag));
      if (id === null) throw domError('InvalidCharacterError', `'${tag}' is not a valid name.`);
      const el = wrap(id);
      // A media element's `muted` starts from its attribute at creation.
      if (el instanceof HTMLMediaElement) mediaState(el);
      return el;
    }
    createElementNS(_, tag) { return this.createElement(String(tag).replace(/^.*:/, '')); }
    createTextNode(s) { return wrap(H('text', String(s))); }
    createComment(s) { return wrap(H('comment', String(s))); }
    createDocumentFragment() { return wrap(H('fragment')); }
    createEvent() { return new Event(''); }
    hasFocus() { return true; }
    // `document.write` inserts after the running script (or at the end of
    // <body> outside a script); the real algorithm feeds the parser.
    write(...parts) {
      const frag = wrap(H('parseFragment', parts.join('')));
      const s = this.currentScript;
      if (s && s.parentNode) insert(s.parentNode, frag, s.nextSibling);
      else if (this.body) insert(this.body, frag, null);
    }
    writeln(...parts) { this.write(...parts, '\n'); }
    open() { return this; }
    close() {}
  }
  defineMixin(Document, parentNodeMixin);
  Object.defineProperty(Document.prototype, 'cookie', {
    get() { return H('cookieGet'); },
    set(v) { H('cookieSet', String(v)); },
  });
  // FontFaceSet: web fonts are loaded before scripts run (FR-CSS-11), so
  // every font is already "loaded" from the page's point of view.
  const fonts = {
    status: 'loaded',
    ready: Promise.resolve(),
    load: () => Promise.resolve([]),
    check: () => true,
    add() {}, delete() {}, clear() {}, forEach() {},
    addEventListener() {}, removeEventListener() {},
    size: 0,
  };
  const document = Object.create(Document.prototype);
  Object.defineProperty(document, '__id', { value: 0 });
  document.readyState = 'loading';
  cache.set(0, document);

  // ---- legacy RegExp statics (ECMAScript Annex B proposal) ---------------
  // `RegExp.$1`…`$9`, `lastMatch`, `leftContext`… reflect the last
  // successful match; QuickJS lacks them, and loaders such as Baidu's ESL
  // read `RegExp.$1` after `test()`. `test`, `match` and `replace` all call
  // `exec` (ECMAScript §22.2.7.1 RegExpExec), so wrapping it suffices.
  {
    const nativeExec = RegExp.prototype.exec;
    let last = { m: [''], index: 0, input: '' };
    Object.defineProperty(RegExp.prototype, 'exec', {
      value: function exec(str) {
        const m = nativeExec.call(this, str);
        if (m) last = { m: Array.from(m), index: m.index, input: m.input };
        return m;
      },
      writable: true,
      configurable: true,
    });
    const statics = {
      input: () => last.input,
      lastMatch: () => last.m[0],
      lastParen: () => (last.m.length > 1 ? last.m[last.m.length - 1] || '' : ''),
      leftContext: () => last.input.slice(0, last.index),
      rightContext: () => last.input.slice(last.index + last.m[0].length),
    };
    const aliases = { $_: 'input', '$&': 'lastMatch', '$+': 'lastParen', '$`': 'leftContext', "$'": 'rightContext' };
    for (const [k, f] of Object.entries(statics)) Object.defineProperty(RegExp, k, { get: f, configurable: true });
    for (const [k, v] of Object.entries(aliases)) Object.defineProperty(RegExp, k, { get: statics[v], configurable: true });
    for (let i = 1; i <= 9; i++) Object.defineProperty(RegExp, '$' + i, { get: () => last.m[i] || '', configurable: true });
  }

  // ---- URL, encoding, fetch, XMLHttpRequest (FR-JS-7, FR-JS-8) ------------
  class DOMException extends Error {
    constructor(message, name) {
      super(message === undefined ? '' : String(message));
      this.name = name === undefined ? 'Error' : String(name);
    }
    get code() {
      return { IndexSizeError: 1, HierarchyRequestError: 3, NotFoundError: 8, NotSupportedError: 9, InvalidStateError: 11,
        SyntaxError: 12, NetworkError: 19, AbortError: 20, TimeoutError: 23, DataCloneError: 25 }[this.name] || 0;
    }
  }

  // application/x-www-form-urlencoded (URL §5).
  const formEncode = (s) => encodeURIComponent(s).replace(/%20/g, '+').replace(/[!'()~]/g, (c) => '%' + c.charCodeAt(0).toString(16).toUpperCase());
  const formDecode = (s) => { try { return decodeURIComponent(s.replace(/\+/g, ' ')); } catch (e) { return s; } };
  class URLSearchParams {
    constructor(init) {
      this.__p = [];
      this.__url = null;
      if (init === undefined || init === null) return;
      if (typeof init === 'object' && typeof init[Symbol.iterator] === 'function') {
        for (const pair of init) {
          const a = Array.from(pair);
          if (a.length !== 2) throw new TypeError('Each query pair must be an iterable [name, value] tuple');
          this.__p.push([String(a[0]), String(a[1])]);
        }
      } else if (typeof init === 'object') {
        for (const k of Object.keys(init)) this.__p.push([k, String(init[k])]);
      } else {
        this.__parse(String(init));
      }
    }
    __parse(s) {
      this.__p = [];
      for (const part of s.replace(/^\?/, '').split('&')) {
        if (!part) continue;
        const i = part.indexOf('=');
        this.__p.push(i < 0 ? [formDecode(part), ''] : [formDecode(part.slice(0, i)), formDecode(part.slice(i + 1))]);
      }
    }
    __update() { if (this.__url) this.__url.__setSearch(this.toString()); }
    get size() { return this.__p.length; }
    append(k, v) { this.__p.push([String(k), String(v)]); this.__update(); }
    delete(k) { k = String(k); this.__p = this.__p.filter((p) => p[0] !== k); this.__update(); }
    get(k) { const p = this.__p.find((x) => x[0] === String(k)); return p ? p[1] : null; }
    getAll(k) { return this.__p.filter((x) => x[0] === String(k)).map((x) => x[1]); }
    has(k) { return this.__p.some((x) => x[0] === String(k)); }
    set(k, v) {
      k = String(k);
      const i = this.__p.findIndex((x) => x[0] === k);
      if (i < 0) this.__p.push([k, String(v)]);
      else { this.__p[i][1] = String(v); this.__p = this.__p.filter((x, j) => j <= i || x[0] !== k); }
      this.__update();
    }
    sort() { this.__p.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0)); this.__update(); }
    forEach(fn, self) { for (const [k, v] of this.__p) fn.call(self, v, k, this); }
    *entries() { for (const p of this.__p) yield [p[0], p[1]]; }
    *keys() { for (const p of this.__p) yield p[0]; }
    *values() { for (const p of this.__p) yield p[1]; }
    [Symbol.iterator]() { return this.entries(); }
    toString() { return this.__p.map(([k, v]) => formEncode(k) + '=' + formEncode(v)).join('&'); }
  }

  const URL_FIELDS = ['href', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'origin'];
  class URL {
    constructor(url, base) {
      const parts = H('urlParts', String(url), base === undefined ? null : String(base));
      if (parts === null) throw new TypeError(`Failed to construct 'URL': Invalid URL`);
      this.__set(parts);
    }
    __set(parts) {
      URL_FIELDS.forEach((f, i) => { this['__' + f] = parts[i]; });
      if (this.__sp) this.__sp.__parse(this.__search); // keep the live searchParams
    }
    __reparse(href) { const p = H('urlParts', href, null); if (p !== null) this.__set(p); }
    __build(o) {
      const v = (f) => (o[f] !== undefined ? o[f] : this['__' + f]);
      const auth = v('username') ? v('username') + (v('password') ? ':' + v('password') : '') + '@' : '';
      const special = /^(https?|wss?|ftp|file):$/.test(v('protocol'));
      return v('protocol') + (special || this.__host ? '//' : '') + auth + v('host') + v('pathname') + v('search') + v('hash');
    }
    __setSearch(s) { this.__reparse(this.__build({ search: s ? '?' + s : '' })); }
    static canParse(url, base) { return H('urlParts', String(url), base === undefined ? null : String(base)) !== null; }
    static parse(url, base) { try { return new URL(url, base); } catch (e) { return null; } }
    get searchParams() {
      if (!this.__sp) { this.__sp = new URLSearchParams(this.__search); this.__sp.__url = this; }
      return this.__sp;
    }
    get origin() { return this.__origin; }
    get href() { return this.__href; }
    set href(v) { const p = H('urlParts', String(v), null); if (p === null) throw new TypeError(`Failed to set the 'href' property on 'URL': Invalid URL`); this.__set(p); }
    toString() { return this.__href; }
    toJSON() { return this.__href; }
  }
  for (const f of URL_FIELDS.slice(1, 10)) {
    Object.defineProperty(URL.prototype, f, {
      get() { return this['__' + f]; },
      set(v) {
        v = String(v);
        if (f === 'protocol') v = v.replace(/:?$/, ':');
        else if (f === 'search') v = v && !v.startsWith('?') ? '?' + v : v === '?' ? '' : v;
        else if (f === 'hash') v = v && !v.startsWith('#') ? '#' + v : v === '#' ? '' : v;
        else if (f === 'pathname') v = v.startsWith('/') ? v : '/' + v;
        const o = { [f]: v };
        if (f === 'hostname') o.host = v + (this.__port ? ':' + this.__port : '');
        if (f === 'port') o.host = this.__hostname + (v ? ':' + v : '');
        this.__reparse(this.__build(o));
      },
      configurable: true,
      enumerable: true,
    });
  }

  // UTF-8 TextEncoder / TextDecoder (Encoding §8, UTF-8 only).
  class TextEncoder {
    get encoding() { return 'utf-8'; }
    encode(s) {
      s = s === undefined ? '' : String(s);
      const out = [];
      for (const ch of s) {
        let c = ch.codePointAt(0);
        if (c >= 0xd800 && c <= 0xdfff) c = 0xfffd; // lone surrogate
        if (c < 0x80) out.push(c);
        else if (c < 0x800) out.push(0xc0 | (c >> 6), 0x80 | (c & 63));
        else if (c < 0x10000) out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
        else out.push(0xf0 | (c >> 18), 0x80 | ((c >> 12) & 63), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
      }
      return new Uint8Array(out);
    }
  }
  class TextDecoder {
    constructor(label) {
      const l = String(label === undefined ? 'utf-8' : label).trim().toLowerCase();
      if (l !== 'utf-8' && l !== 'utf8' && l !== 'unicode-1-1-utf-8') throw new RangeError(`The encoding label provided ('${label}') is invalid.`);
    }
    get encoding() { return 'utf-8'; }
    decode(buf) {
      if (buf === undefined) return '';
      const b = buf instanceof ArrayBuffer ? new Uint8Array(buf) : new Uint8Array(buf.buffer || buf, buf.byteOffset || 0, buf.byteLength);
      let s = '';
      for (let i = 0; i < b.length;) {
        const c = b[i];
        const n = c < 0x80 ? 1 : c >= 0xf0 && c < 0xf8 ? 4 : c >= 0xe0 ? 3 : c >= 0xc0 ? 2 : 0;
        if (n === 0 || i + n > b.length) { s += '�'; i++; continue; }
        let cp = n === 1 ? c : c & (0xff >> (n + 1));
        let ok = true;
        for (let k = 1; k < n; k++) { if ((b[i + k] & 0xc0) !== 0x80) { ok = false; break; } cp = (cp << 6) | (b[i + k] & 63); }
        if (!ok) { s += '�'; i++; continue; }
        s += String.fromCodePoint(cp);
        i += n;
      }
      return s;
    }
  }

  // AbortController / AbortSignal (DOM §3.1).
  class AbortSignal extends EventTarget {
    constructor() { super(); this.aborted = false; this.reason = undefined; this.onabort = null; }
    throwIfAborted() { if (this.aborted) throw this.reason; }
    __abort(reason) {
      if (this.aborted) return;
      this.aborted = true;
      this.reason = reason === undefined ? new DOMException('signal is aborted without reason', 'AbortError') : reason;
      this.dispatchEvent(new Event('abort'));
    }
    static abort(reason) { const s = new AbortSignal(); s.__abort(reason); return s; }
    static timeout(ms) {
      const s = new AbortSignal();
      addTimer(() => s.__abort(new DOMException('signal timed out', 'TimeoutError')), ms, [], false);
      return s;
    }
    static any(signals) {
      const s = new AbortSignal();
      for (const x of signals) {
        if (x.aborted) { s.__abort(x.reason); break; }
        x.addEventListener('abort', () => s.__abort(x.reason));
      }
      return s;
    }
  }
  class AbortController {
    constructor() { this.signal = new AbortSignal(); }
    abort(reason) { this.signal.__abort(reason); }
  }

  // Headers (Fetch §5.2): case-insensitive, combined with ", ".
  class Headers {
    constructor(init) {
      this.__h = [];
      if (init instanceof Headers) init.forEach((v, k) => this.append(k, v));
      else if (init && typeof init[Symbol.iterator] === 'function') for (const [k, v] of init) this.append(k, v);
      else if (init && typeof init === 'object') for (const k of Object.keys(init)) this.append(k, init[k]);
    }
    append(k, v) { this.__h.push([String(k).toLowerCase(), String(v).trim()]); }
    set(k, v) { this.delete(k); this.append(k, v); }
    delete(k) { k = String(k).toLowerCase(); this.__h = this.__h.filter((x) => x[0] !== k); }
    get(k) {
      k = String(k).toLowerCase();
      const v = this.__h.filter((x) => x[0] === k).map((x) => x[1]);
      return v.length ? v.join(', ') : null;
    }
    has(k) { k = String(k).toLowerCase(); return this.__h.some((x) => x[0] === k); }
    getSetCookie() { return []; }
    *entries() {
      const names = [...new Set(this.__h.map((x) => x[0]))].sort();
      for (const n of names) yield [n, this.get(n)];
    }
    *keys() { for (const [k] of this.entries()) yield k; }
    *values() { for (const [, v] of this.entries()) yield v; }
    forEach(fn, self) { for (const [k, v] of this.entries()) fn.call(self, v, k, this); }
    [Symbol.iterator]() { return this.entries(); }
  }

  // Request bodies: strings, URLSearchParams, typed arrays, JSON-able
  // objects stringified like Chrome's `String(body)`.
  function bodyText(body, headers) {
    if (body === undefined || body === null) return null;
    if (body instanceof URLSearchParams) {
      if (!headers.has('content-type')) headers.set('content-type', 'application/x-www-form-urlencoded;charset=UTF-8');
      return body.toString();
    }
    if (body instanceof ArrayBuffer || ArrayBuffer.isView(body)) return new TextDecoder().decode(body);
    if (typeof body === 'string' && !headers.has('content-type')) headers.set('content-type', 'text/plain;charset=UTF-8');
    return String(body);
  }

  class Response {
    constructor(body, init) {
      init = init || {};
      this.status = init.status === undefined ? 200 : init.status;
      this.statusText = init.statusText === undefined ? '' : String(init.statusText);
      this.headers = init.headers instanceof Headers ? init.headers : new Headers(init.headers);
      this.url = init.__url || '';
      this.redirected = !!init.__redirected;
      this.type = init.__type || 'default';
      this.__body = body === undefined || body === null ? '' : String(body);
      this.bodyUsed = false;
      this.body = null;
    }
    get ok() { return this.status >= 200 && this.status <= 299; }
    __consume() {
      if (this.bodyUsed) return Promise.reject(new TypeError('Failed to execute on \'Response\': body stream already read'));
      this.bodyUsed = true;
      return Promise.resolve(this.__body);
    }
    text() { return this.__consume(); }
    json() { return this.__consume().then((t) => JSON.parse(t)); }
    arrayBuffer() { return this.__consume().then((t) => new TextEncoder().encode(t).buffer); }
    bytes() { return this.__consume().then((t) => new TextEncoder().encode(t)); }
    blob() { return this.__consume().then((t) => ({ size: t.length, type: this.headers.get('content-type') || '', text: () => Promise.resolve(t) })); }
    clone() {
      if (this.bodyUsed) throw new TypeError('Failed to execute \'clone\' on \'Response\': Response body is already used');
      return new Response(this.__body, { status: this.status, statusText: this.statusText, headers: new Headers(this.headers), __url: this.url, __redirected: this.redirected, __type: this.type });
    }
    static error() { const r = new Response(null, { status: 0, __type: 'error' }); return r; }
    static json(data, init) {
      const h = new Headers(init && init.headers);
      if (!h.has('content-type')) h.set('content-type', 'application/json');
      return new Response(JSON.stringify(data), Object.assign({}, init, { headers: h }));
    }
    static redirect(url, status) { return new Response(null, { status: status || 302, headers: { location: String(url) } }); }
  }

  const resolveUrl = (u) => {
    const r = H('resolve', String(u));
    if (r === null) throw new TypeError(`Failed to parse URL from ${u}`);
    return r;
  };
  class Request {
    constructor(input, init) {
      init = init || {};
      const from = input instanceof Request ? input : null;
      this.url = from ? from.url : resolveUrl(input instanceof URL ? input.href : input);
      this.method = String(init.method || (from && from.method) || 'GET').toUpperCase();
      this.headers = new Headers(init.headers || (from && from.headers));
      this.signal = init.signal || (from && from.signal) || new AbortSignal();
      this.credentials = init.credentials || 'same-origin';
      this.mode = init.mode || 'cors';
      this.cache = init.cache || 'default';
      this.redirect = init.redirect || 'follow';
      this.__body = init.body !== undefined ? bodyText(init.body, this.headers) : from ? from.__body : null;
      if ((this.method === 'GET' || this.method === 'HEAD') && this.__body !== null) {
        throw new TypeError('Failed to construct \'Request\': Request with GET/HEAD method cannot have body.');
      }
    }
    clone() { return new Request(this); }
  }

  const headerPairs = (h) => { const out = []; for (const [k, v] of h) out.push([k, v]); return out; };

  // fetch() (Fetch §5.6). The network round trip runs on a host thread;
  // the response is delivered in a task, after the current one.
  //
  // That task runs once the response has arrived; until then it is
  // re-queued, so one slow request never holds up the page's other work.
  // During the load the runner does not let virtual time pass while
  // requests are in flight (Chrome's virtual-time budget pauses for the
  // network too); afterwards the embedder polls for the response.
  const NET_POLL_MS = 16;
  function whenArrived(id, fn) {
    const attempt = () => {
      if (id === null || H('netReady', id)) fn();
      else addTimer(attempt, NET_POLL_MS, [], false);
    };
    addTimer(attempt, 0, [], false);
  }
  // Stylesheet links (HTML §4.2.4.5, §4.6.7): a connected
  // `<link rel=stylesheet href>` fetches its sheet when inserted or when
  // its `href` changes, then fires `load` (or `error`) at itself in a task.
  // Loaders (captcha widgets, loadCSS) wait for that event. The fetch is a
  // no-cors GET kept in the HTTP cache, where the engine's style pass
  // finds it; the sheet is applied at the next rendering update.
  const linkLoads = new WeakMap(); // element → href being loaded
  function linkHref(el) {
    if (el.nodeType !== 1 || H('name', el.__id) !== 'link' || !el.isConnected) return null;
    const rel = String(el.getAttribute('rel') || '').toLowerCase().split(/\s+/);
    const href = el.getAttribute('href');
    return rel.includes('stylesheet') && href ? href : null;
  }
  function startLinkLoad(el, sync) {
    const href = linkHref(el);
    if (href === null || linkLoads.get(el) === href) return;
    linkLoads.set(el, href);
    const id = H('subresourceStart', href);
    // A data: sheet is there at once (`sheet` is set on insertion, as in
    // Chrome); its load event still fires in a task.
    const immediate = !sync && /^\s*data:/i.test(href);
    const done = () => {
      const r = id === null ? null : H('netTake', id);
      if (linkLoads.get(el) !== href) return; // superseded by a new href
      H('touch'); // the sheet can now apply: restyle
      // A network error or an error status fails the load (HTML §4.2.4.5).
      const ok = !!(r && r[0] >= 200 && r[0] < 300);
      if (ok) linkSheets.set(el, { url: r[2], text: r[4] });
      else linkSheets.delete(el);
      const fire = () => el.dispatchEvent(new Event(ok ? 'load' : 'error'));
      if (immediate) addTimer(fire, 0, [], false); else fire();
    };
    if (sync || immediate) done(); else whenArrived(id, done);
  }
  const linkSheets = new WeakMap(); // element → { url, text } of its loaded sheet

  // CSSOM (CSSOM §6): `link.sheet`, `style.sheet`, `document.styleSheets`.
  // A sheet object reads its rules from the source text (rules are listed,
  // not interpreted: `insertRule`/`deleteRule` edit the list but do not
  // restyle). Rules of a sheet from another origin throw SecurityError.
  const sheetObjects = new WeakMap(); // owner element → CSSStyleSheet
  const sheetState = new WeakMap(); // CSSStyleSheet → { owner, text, rules }
  function sheetFor(el) {
    if (!el.isConnected) return null;
    const isLink = H('name', el.__id) === 'link';
    if (isLink && (linkHref(el) === null || !linkSheets.has(el))) return null;
    // A new source (style text changed, link reloaded) makes a new sheet.
    const source = isLink ? linkSheets.get(el) : el.textContent;
    let sh = sheetObjects.get(el);
    if (!sh || sheetState.get(sh).source !== source) {
      sh = Object.create(CSSStyleSheet.prototype);
      sheetObjects.set(el, sh);
      sheetState.set(sh, { owner: el, source, rules: null, list: null, disabled: false });
    }
    return sh;
  }
  // The sheet's rules, parsed on first use.
  function sheetRules(sh) {
    const st = sheetState.get(sh);
    if (st.rules === null) st.rules = parseRules(String(typeof st.source === 'string' ? st.source : st.source.text), sh, null);
    return st.rules;
  }
  function sheetCrossOrigin(sh) {
    const src = sheetState.get(sh).source;
    if (typeof src === 'string') return false;
    let o = 'null';
    try { o = new URL(src.url).origin; } catch (e) { /* opaque */ }
    return o === 'null' || o !== g.origin;
  }
  // Splits CSS source into top-level rules (CSS Syntax §5.4.1, without
  // interpreting declarations): comments dropped, strings and nested
  // blocks kept whole.
  function splitRules(src) {
    const out = [];
    let i = 0, start = 0, depth = 0;
    while (i < src.length) {
      const c = src[i];
      if (c === '/' && src[i + 1] === '*') {
        const e = src.indexOf('*/', i + 2);
        src = src.slice(0, i) + ' ' + src.slice(e < 0 ? src.length : e + 2);
        continue;
      }
      if (c === '"' || c === "'") {
        let j = i + 1;
        while (j < src.length && src[j] !== c && src[j] !== '\n') j += src[j] === '\\' ? 2 : 1;
        i = j + 1;
        continue;
      }
      if (c === '{') depth++;
      else if (c === '}') {
        if (depth > 0 && --depth === 0) { out.push(src.slice(start, i + 1).trim()); start = i + 1; }
      } else if (c === ';' && depth === 0) {
        const t = src.slice(start, i).trim();
        if (t.startsWith('@')) out.push(t + ';');
        start = i + 1;
      }
      i++;
    }
    return out.filter((r) => r && r !== ';' && !/^(<!--|-->)$/.test(r));
  }
  const ws = (t) => t.replace(/\s+/g, ' ').trim();
  function declText(body) {
    const parts = [];
    let depth = 0, start = 0, q = null;
    for (let i = 0; i <= body.length; i++) {
      const c = body[i];
      if (q) { if (c === q) q = null; continue; }
      if (c === '"' || c === "'") q = c;
      else if (c === '(') depth++;
      else if (c === ')') depth--;
      else if ((c === ';' || c === undefined) && depth <= 0) {
        const d = body.slice(start, i).trim();
        const k = d.indexOf(':');
        if (k > 0) parts.push(`${ws(d.slice(0, k)).toLowerCase()}: ${ws(d.slice(k + 1))};`);
        start = i + 1;
      }
    }
    return parts;
  }
  function parseRules(src, sheet, parent) {
    const list = [];
    for (const text of splitRules(src)) {
      const r = makeRule(text, sheet, parent);
      if (r) list.push(r);
    }
    return list;
  }
  const RULE_TYPES = { style: 1, charset: 2, import: 3, media: 4, 'font-face': 5, page: 6, keyframes: 7, keyframe: 8, namespace: 10, supports: 12 };
  function makeRule(text, sheet, parent) {
    const brace = text.indexOf('{');
    const head = ws(brace < 0 ? text.replace(/;$/, '') : text.slice(0, brace));
    const body = brace < 0 ? '' : text.slice(brace + 1, text.lastIndexOf('}'));
    let r;
    const at = /^@([-\w]+)\s*(.*)$/.exec(head);
    if (!at) {
      if (brace < 0 || !head) return null;
      r = Object.create(CSSStyleRule.prototype);
      ruleData.set(r, { type: 1, sheet, parent, selector: head, decls: declText(body) });
      return r;
    }
    const name = at[1].toLowerCase().replace(/^-webkit-/, '');
    const prelude = at[2];
    if (name === 'media' || name === 'supports') {
      r = Object.create(name === 'media' ? CSSMediaRule.prototype : CSSSupportsRule.prototype);
      ruleData.set(r, { type: RULE_TYPES[name], sheet, parent, prelude, rules: null, body });
    } else if (name === 'import') {
      r = Object.create(CSSImportRule.prototype);
      const m = /^(?:url\(\s*)?(["']?)([^"')\s]*)\1\s*\)?\s*(.*)$/.exec(prelude) || [];
      ruleData.set(r, { type: 3, sheet, parent, prelude, href: m[2] || '', media: m[3] || '' });
    } else if (name === 'font-face' || name === 'page') {
      r = Object.create(name === 'page' ? CSSPageRule.prototype : CSSFontFaceRule.prototype);
      ruleData.set(r, { type: RULE_TYPES[name], sheet, parent, prelude, decls: declText(body) });
    } else if (name === 'keyframes') {
      r = Object.create(CSSKeyframesRule.prototype);
      ruleData.set(r, { type: 7, sheet, parent, prelude, rules: null, body });
    } else {
      r = Object.create(CSSRule.prototype);
      ruleData.set(r, { type: RULE_TYPES[name] || 0, sheet, parent, prelude, raw: ws(text) });
    }
    ruleData.get(r).name = name;
    return r;
  }
  const ruleData = new WeakMap();
  const RD = (r) => ruleData.get(r);
  const childRules = (r) => {
    const d = RD(r);
    if (d.rules === null) {
      if (d.type === 7) {
        d.rules = splitRules(d.body).map((t) => {
          const k = Object.create(CSSKeyframeRule.prototype);
          const b = t.indexOf('{');
          ruleData.set(k, { type: 8, sheet: d.sheet, parent: r, selector: ws(t.slice(0, b)), decls: declText(t.slice(b + 1, t.lastIndexOf('}'))) });
          return k;
        });
      } else d.rules = parseRules(d.body, d.sheet, r);
    }
    return d.rules;
  };
  // One live CSSRuleList per rule array.
  const ruleLists = new WeakMap();
  function ruleList(items) {
    let l = ruleLists.get(items);
    if (!l) {
      const t = Object.create(CSSRuleList.prototype);
      Object.defineProperty(t, '__items', { value: items });
      const index = (k) => typeof k === 'string' && /^(0|[1-9]\d*)$/.test(k);
      l = new Proxy(t, {
        get: (o, k, recv) => (index(k) ? items[Number(k)] : Reflect.get(o, k, recv)),
        has: (o, k) => (index(k) ? Number(k) < items.length : Reflect.has(o, k)),
        ownKeys: (o) => [...items.keys()].map(String).concat(Reflect.ownKeys(o)),
        getOwnPropertyDescriptor: (o, k) => (index(k) && Number(k) < items.length ? { value: items[Number(k)], enumerable: true, configurable: true } : Reflect.getOwnPropertyDescriptor(o, k)),
      });
      ruleLists.set(items, l);
    }
    return l;
  }
  const blockText = (head, inner) => (inner.length ? `${head} {\n${inner.map((t) => '  ' + t.replace(/\n/g, '\n  ')).join('\n')}\n}` : `${head} { }`);
  function ruleText(r) {
    const d = RD(r);
    switch (d.type) {
      case 1: case 8: return d.decls.length ? `${d.selector} { ${d.decls.join(' ')} }` : `${d.selector} { }`;
      case 5: case 6: return `@${d.name}${d.prelude ? ' ' + d.prelude : ''} { ${d.decls.join(' ')}${d.decls.length ? ' ' : ''}}`;
      case 3: return `@import url("${d.href}")${d.media ? ' ' + d.media : ''};`;
      case 4: case 12: case 7: return blockText(`@${d.name} ${d.prelude}`, childRules(r).map(ruleText));
      default: return d.raw;
    }
  }
  function styleDecl(r) {
    const d = RD(r);
    if (!d.style) {
      const st = Object.create(CSSStyleDeclaration.prototype);
      Object.defineProperty(st, '__rule', { value: r });
      // Properties by name too: `rule.style.backgroundColor`.
      d.style = new Proxy(st, {
        get(t, k, recv) {
          if (typeof k !== 'string' || k in t) return Reflect.get(t, k, recv);
          return t.getPropertyValue(kebab(k));
        },
        set(t, k, v, recv) {
          if (typeof k !== 'string' || k in t) return Reflect.set(t, k, v, recv);
          t.setProperty(kebab(k), v);
          return true;
        },
      });
    }
    return d.style;
  }

  class CSSRule {
    get type() { return RD(this).type; }
    get cssText() { return ruleText(this); }
    set cssText(v) { /* ignored, as for rules (CSSOM §6.4) */ }
    get parentStyleSheet() { return RD(this).sheet; }
    get parentRule() { return RD(this).parent; }
  }
  Object.assign(CSSRule, { STYLE_RULE: 1, CHARSET_RULE: 2, IMPORT_RULE: 3, MEDIA_RULE: 4, FONT_FACE_RULE: 5, PAGE_RULE: 6, KEYFRAMES_RULE: 7, KEYFRAME_RULE: 8, MARGIN_RULE: 9, NAMESPACE_RULE: 10, SUPPORTS_RULE: 12 });
  for (const [k, v] of Object.entries(CSSRule)) Object.defineProperty(CSSRule.prototype, k, { value: v });
  class CSSStyleRule extends CSSRule {
    get selectorText() { return RD(this).selector; }
    set selectorText(v) { RD(this).selector = ws(String(v)); }
    get style() { return styleDecl(this); }
  }
  class CSSGroupingRule extends CSSRule {
    get cssRules() { return ruleList(childRules(this)); }
    insertRule(rule, index = 0) { return insertInto(childRules(this), String(rule), index, RD(this).sheet, this); }
    deleteRule(index) { deleteFrom(childRules(this), index); }
  }
  class CSSConditionRule extends CSSGroupingRule { get conditionText() { return ws(RD(this).prelude); } }
  class CSSMediaRule extends CSSConditionRule { get media() { return mediaList(() => RD(this).prelude); } }
  class CSSSupportsRule extends CSSConditionRule {}
  class CSSImportRule extends CSSRule {
    get href() { return RD(this).href; }
    get media() { return mediaList(() => RD(this).media); }
    get styleSheet() { return null; }
  }
  class CSSFontFaceRule extends CSSRule { get style() { return styleDecl(this); } }
  class CSSPageRule extends CSSRule { get selectorText() { return ws(RD(this).prelude); } get style() { return styleDecl(this); } }
  class CSSKeyframesRule extends CSSRule {
    get name() { return ws(RD(this).prelude); }
    get cssRules() { return ruleList(childRules(this)); }
    get length() { return childRules(this).length; }
  }
  class CSSKeyframeRule extends CSSRule {
    // Keyframe selectors serialise as percentages (from → 0%, to → 100%).
    get keyText() { return RD(this).selector.split(',').map((k) => ({ from: '0%', to: '100%' })[ws(k).toLowerCase()] || ws(k)).join(', '); }
    get style() { return styleDecl(this); }
  }
  class CSSRuleList {
    get length() { return this.__items.length; }
    item(i) { return this.__items[i >>> 0] || null; }
    *[Symbol.iterator]() { yield* this.__items; }
  }
  // A rule's declarations (read side of CSSStyleDeclaration).
  class CSSStyleDeclaration {
    __d() { return RD(this.__rule).decls; }
    get cssText() { return this.__d().join(' '); }
    get length() { return this.__d().length; }
    item(i) { const d = this.__d()[i >>> 0]; return d ? d.slice(0, d.indexOf(':')) : ''; }
    getPropertyValue(name) {
      name = String(name).toLowerCase();
      for (const d of this.__d()) {
        const k = d.indexOf(':');
        if (d.slice(0, k) === name) return d.slice(k + 2, -1).replace(/\s*!important$/i, '');
      }
      return '';
    }
    getPropertyPriority(name) {
      name = String(name).toLowerCase();
      const d = this.__d().find((x) => x.slice(0, x.indexOf(':')) === name);
      return d && /!important;$/i.test(d) ? 'important' : '';
    }
    setProperty(name, value, priority = '') {
      name = String(name).toLowerCase();
      const decls = this.__d();
      const i = decls.findIndex((x) => x.slice(0, x.indexOf(':')) === name);
      if (value === null || value === '') { if (i >= 0) decls.splice(i, 1); return; }
      const t = `${name}: ${ws(String(value))}${priority === 'important' ? ' !important' : ''};`;
      if (i >= 0) decls[i] = t; else decls.push(t);
    }
    removeProperty(name) { const v = this.getPropertyValue(name); this.setProperty(name, ''); return v; }
    get parentRule() { return this.__rule; }
  }
  function insertInto(list, text, index, sheet, parent) {
    index = Number(index) >>> 0;
    if (index > list.length) throw domError('IndexSizeError', `Failed to execute 'insertRule' on 'CSSStyleSheet': The index provided (${index}) is larger than the maximum index (${list.length}).`);
    const parts = splitRules(text);
    const r = parts.length === 1 ? makeRule(parts[0], sheet, parent) : null;
    if (!r) throw domError('SyntaxError', `Failed to execute 'insertRule' on 'CSSStyleSheet': Failed to parse the rule '${text}'.`);
    list.splice(index, 0, r);
    return index;
  }
  function deleteFrom(list, index) {
    index = Number(index) >>> 0;
    if (index >= list.length) throw domError('IndexSizeError', `Failed to execute 'deleteRule' on 'CSSStyleSheet': The index provided (${index}) is larger than the maximum index (${Math.max(0, list.length - 1)}).`);
    list.splice(index, 1);
  }
  class MediaList {
    get mediaText() { return this.__get().split(',').map(ws).filter(Boolean).join(', '); }
    get length() { return this.mediaText ? this.mediaText.split(', ').length : 0; }
    item(i) { return this.mediaText.split(', ')[i >>> 0] || null; }
    toString() { return this.mediaText; }
  }
  function mediaList(get) { const m = Object.create(MediaList.prototype); Object.defineProperty(m, '__get', { value: get }); return m; }
  class StyleSheet {
    get type() { return 'text/css'; }
    get href() { const src = sheetState.get(this).source; return typeof src === 'string' ? null : src.url; }
    get ownerNode() { return sheetState.get(this).owner; }
    get parentStyleSheet() { return null; }
    get title() { const t = sheetState.get(this).owner.getAttribute('title'); return t === null || t === '' ? null : t; }
    get media() { const el = sheetState.get(this).owner; return mediaList(() => el.getAttribute('media') || ''); }
    get disabled() { return sheetState.get(this).disabled; }
    set disabled(v) { sheetState.get(this).disabled = !!v; }
  }
  class CSSStyleSheet extends StyleSheet {
    __rules(method) {
      if (sheetCrossOrigin(this)) throw domError('SecurityError', `Failed to ${method === 'cssRules' || method === 'rules' ? 'read' : 'execute'} the '${method}' ${method === 'cssRules' || method === 'rules' ? 'property from' : 'on'} 'CSSStyleSheet': Cannot access rules`);
      return sheetRules(this);
    }
    get cssRules() { return ruleList(this.__rules('cssRules')); }
    get rules() { return ruleList(this.__rules('rules')); }
    get ownerRule() { return null; }
    insertRule(rule, index = 0) { return insertInto(this.__rules('insertRule'), String(rule), index, this, null); }
    deleteRule(index) { deleteFrom(this.__rules('deleteRule'), index); }
    addRule(selector = 'undefined', style = 'undefined', index) {
      const list = this.__rules('addRule');
      insertInto(list, `${selector} { ${style} }`, index === undefined ? list.length : index, this, null);
      return -1;
    }
    removeRule(index = 0) { this.deleteRule(index); }
  }
  class StyleSheetList {
    get length() { return this.__list().length; }
    item(i) { return this.__list()[i >>> 0] || null; }
    __list() {
      const out = [];
      for (const el of qsa(document, 'link, style')) {
        const sh = sheetFor(el);
        if (sh) out.push(sh);
      }
      return out;
    }
    *[Symbol.iterator]() { yield* this.__list(); }
  }
  const styleSheetList = new Proxy(Object.create(StyleSheetList.prototype), {
    get(t, k, recv) {
      if (typeof k === 'string' && /^\d+$/.test(k)) return t.__list()[Number(k)];
      return Reflect.get(t, k, recv);
    },
    has(t, k) { return typeof k === 'string' && /^\d+$/.test(k) ? Number(k) < t.__list().length : Reflect.has(t, k); },
  });
  for (const C of [CSSRule, CSSStyleRule, CSSGroupingRule, CSSConditionRule, CSSMediaRule, CSSSupportsRule, CSSImportRule, CSSFontFaceRule, CSSPageRule,
    CSSKeyframesRule, CSSKeyframeRule, CSSRuleList, CSSStyleDeclaration, MediaList, StyleSheet, CSSStyleSheet, StyleSheetList]) {
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    Object.defineProperty(g, C.name, { value: C, writable: true, configurable: true, enumerable: false });
  }
  for (const proto of [g.HTMLLinkElement.prototype, g.HTMLStyleElement.prototype]) {
    Object.defineProperty(proto, 'sheet', { get() { return sheetFor(this); }, configurable: true, enumerable: true });
  }
  Object.defineProperty(Document.prototype, 'styleSheets', { get() { return styleSheetList; }, configurable: true, enumerable: true });

  function startLinkLoads(root, sync) {
    if (!root || typeof root.__id !== 'number') return;
    if (root.nodeType === 1) startLinkLoad(root, sync);
    if (root.nodeType === 1 || root.nodeType === 9 || root.nodeType === 11) {
      for (const el of qsa(root, 'link')) startLinkLoad(el, sync);
    }
  }
  function fetch(input, init) {
    let req;
    try { req = new Request(input, init); } catch (e) { return Promise.reject(e); }
    const signal = req.signal;
    if (signal.aborted) return Promise.reject(signal.reason);
    return new Promise((resolve, reject) => {
      const id = H('netStart', req.method, req.url, headerPairs(req.headers), req.__body);
      if (id === null) { reject(new TypeError('Failed to fetch')); return; }
      let done = false;
      const onAbort = () => { if (!done) { done = true; reject(signal.reason); } };
      signal.addEventListener('abort', onAbort);
      whenArrived(id, () => {
        const r = H('netTake', id);
        signal.removeEventListener('abort', onAbort);
        if (done) return;
        done = true;
        if (!r || r[0] === 0) {
          if (r && r[1]) H('log', 'error', r[1]);
          reject(new TypeError('Failed to fetch'));
          return;
        }
        resolve(new Response(r[4], { status: r[0], statusText: r[1], headers: new Headers(r[3]), __url: r[2], __redirected: r[2] !== req.url, __type: 'basic' }));
      });
    });
  }

  // XMLHttpRequest (XHR §3). Asynchronous requests deliver in a task;
  // synchronous ones block, as in browsers.
  class XMLHttpRequestEventTarget extends EventTarget {}
  class XMLHttpRequest extends XMLHttpRequestEventTarget {
    constructor() {
      super();
      this.readyState = 0;
      this.status = 0;
      this.statusText = '';
      this.responseType = '';
      this.responseURL = '';
      this.timeout = 0;
      this.withCredentials = false;
      this.upload = new XMLHttpRequestEventTarget();
      this.__text = '';
      this.__headers = null;
      this.__req = null;
      this.__id = null;
      this.__gen = 0;
    }
    __event(type, extra) {
      const e = new Event(type);
      Object.assign(e, { lengthComputable: false, loaded: this.__text.length, total: 0 }, extra);
      this.dispatchEvent(e);
    }
    __state(n) { this.readyState = n; this.__event('readystatechange'); }
    open(method, url, async) {
      this.abort();
      this.__gen++;
      this.__req = { method: String(method).toUpperCase(), url: resolveUrl(url), async: async !== false, headers: new Headers() };
      this.status = 0;
      this.statusText = '';
      this.__text = '';
      this.__headers = null;
      this.responseURL = '';
      this.__state(1);
    }
    setRequestHeader(k, v) {
      if (this.readyState !== 1 || this.__id !== null) throw new DOMException('The object\'s state must be OPENED.', 'InvalidStateError');
      this.__req.headers.append(k, v);
    }
    overrideMimeType() {}
    send(body) {
      if (this.readyState !== 1 || this.__id !== null) throw new DOMException('The object\'s state must be OPENED.', 'InvalidStateError');
      const req = this.__req;
      const text = req.method === 'GET' || req.method === 'HEAD' ? null : bodyText(body, req.headers);
      this.__id = H('netStart', req.method, req.url, headerPairs(req.headers), text);
      const gen = this.__gen;
      if (!req.async) { this.__deliver(gen); return; }
      this.__event('loadstart');
      if (this.timeout > 0) {
        addTimer(() => {
          if (gen !== this.__gen || this.readyState === 4) return;
          this.__gen++;
          this.__finish(null, 'timeout');
        }, this.timeout, [], false);
      }
      whenArrived(this.__id, () => this.__deliver(gen));
    }
    __deliver(gen) {
      const r = this.__id === null ? null : H('netTake', this.__id);
      this.__id = null;
      if (gen !== this.__gen) return; // aborted or re-opened meanwhile
      if (!r || r[0] === 0) {
        if (r && r[1]) H('log', 'error', r[1]);
        this.__finish(null, 'error');
        return;
      }
      this.status = r[0];
      this.statusText = r[1];
      this.responseURL = r[2];
      this.__headers = new Headers(r[3]);
      this.__state(2);
      this.__text = r[4];
      this.__state(3);
      this.__event('progress');
      this.__finish(r, 'load');
    }
    __finish(r, kind) {
      if (kind !== 'load') { this.status = 0; this.statusText = ''; this.__text = ''; this.__headers = null; }
      this.__state(4);
      if (this.__req && !this.__req.async && kind === 'error') throw new DOMException('Failed to execute \'send\' on \'XMLHttpRequest\'.', 'NetworkError');
      this.__event(kind);
      this.__event('loadend');
    }
    abort() {
      const active = this.readyState >= 1 && this.readyState < 4 && this.__id !== null;
      this.__gen++;
      this.__id = null;
      if (active) {
        this.status = 0;
        this.__state(4);
        this.__event('abort');
        this.__event('loadend');
      }
      if (this.readyState === 4) this.readyState = 0;
    }
    getResponseHeader(k) { return this.__headers ? this.__headers.get(k) : null; }
    getAllResponseHeaders() {
      if (!this.__headers) return '';
      let s = '';
      for (const [k, v] of this.__headers) s += `${k}: ${v}\r\n`;
      return s;
    }
    get responseText() {
      if (this.responseType !== '' && this.responseType !== 'text') throw new DOMException('The value is only accessible if the object\'s \'responseType\' is \'\' or \'text\'.', 'InvalidStateError');
      return this.__text;
    }
    get response() {
      if (this.responseType === '' || this.responseType === 'text') return this.__text;
      if (this.readyState !== 4) return null;
      if (this.responseType === 'json') { try { return JSON.parse(this.__text); } catch (e) { return null; } }
      if (this.responseType === 'arraybuffer') return new TextEncoder().encode(this.__text).buffer;
      return null; // 'document' and 'blob' are not supported yet
    }
    get responseXML() { return null; }
  }
  for (const [k, v] of Object.entries({ UNSENT: 0, OPENED: 1, HEADERS_RECEIVED: 2, LOADING: 3, DONE: 4 })) {
    Object.defineProperty(XMLHttpRequest, k, { value: v });
    Object.defineProperty(XMLHttpRequest.prototype, k, { value: v });
  }

  // ---- ranges and selection (DOM §5, Selection API) ---------------------------
  // Boundary points are tracked; there is no layout, so geometry is empty.
  const nodeLength = (n) => (n.nodeType === 3 || n.nodeType === 8 ? n.data.length : n.childNodes.length);
  const indexOf = (n) => Array.prototype.indexOf.call(n.parentNode.childNodes, n);
  class Range {
    constructor() {
      this.startContainer = this.endContainer = document;
      this.startOffset = this.endOffset = 0;
    }
    get collapsed() { return this.startContainer === this.endContainer && this.startOffset === this.endOffset; }
    get commonAncestorContainer() {
      const anc = [];
      for (let n = this.startContainer; n; n = n.parentNode) anc.push(n);
      for (let n = this.endContainer; n; n = n.parentNode) if (anc.includes(n)) return n;
      return document;
    }
    setStart(n, o) { this.startContainer = n; this.startOffset = o; if (!this.endContainer || this.endContainer === document) this.setEnd(n, o); }
    setEnd(n, o) { this.endContainer = n; this.endOffset = o; }
    setStartBefore(n) { this.setStart(n.parentNode, indexOf(n)); }
    setStartAfter(n) { this.setStart(n.parentNode, indexOf(n) + 1); }
    setEndBefore(n) { this.setEnd(n.parentNode, indexOf(n)); }
    setEndAfter(n) { this.setEnd(n.parentNode, indexOf(n) + 1); }
    collapse(toStart) {
      if (toStart) this.setEnd(this.startContainer, this.startOffset);
      else { this.startContainer = this.endContainer; this.startOffset = this.endOffset; }
    }
    selectNode(n) { this.setStartBefore(n); this.setEndAfter(n); }
    selectNodeContents(n) { this.startContainer = this.endContainer = n; this.startOffset = 0; this.endOffset = nodeLength(n); }
    cloneRange() { const r = new Range(); Object.assign(r, { startContainer: this.startContainer, startOffset: this.startOffset, endContainer: this.endContainer, endOffset: this.endOffset }); return r; }
    insertNode(node) {
      const c = this.startContainer;
      if (c.nodeType === 3) {
        const rest = c.data.slice(this.startOffset);
        c.data = c.data.slice(0, this.startOffset);
        const after = document.createTextNode(rest);
        c.parentNode.insertBefore(after, c.nextSibling);
        c.parentNode.insertBefore(node, after);
      } else {
        c.insertBefore(node, c.childNodes[this.startOffset] || null);
      }
    }
    deleteContents() {
      if (this.startContainer === this.endContainer && this.startContainer.nodeType === 3) {
        const t = this.startContainer;
        t.data = t.data.slice(0, this.startOffset) + t.data.slice(this.endOffset);
        this.collapse(true);
      }
    }
    getBoundingClientRect() { return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 }; }
    getClientRects() { return []; }
    toString() {
      const c = this.startContainer;
      if (c === this.endContainer && c.nodeType === 3) return c.data.slice(this.startOffset, this.endOffset);
      return '';
    }
    detach() {}
  }
  Range.START_TO_START = 0; Range.START_TO_END = 1; Range.END_TO_END = 2; Range.END_TO_START = 3;
  class Selection {
    constructor() { this.__ranges = []; }
    get rangeCount() { return this.__ranges.length; }
    get anchorNode() { const r = this.__ranges[0]; return r ? r.startContainer : null; }
    get anchorOffset() { const r = this.__ranges[0]; return r ? r.startOffset : 0; }
    get focusNode() { const r = this.__ranges[0]; return r ? r.endContainer : null; }
    get focusOffset() { const r = this.__ranges[0]; return r ? r.endOffset : 0; }
    get isCollapsed() { const r = this.__ranges[0]; return !r || r.collapsed; }
    get type() { return !this.__ranges.length ? 'None' : this.isCollapsed ? 'Caret' : 'Range'; }
    getRangeAt(i) {
      if (!this.__ranges[i]) throw domError('IndexSizeError', `${i} is not a valid index.`);
      return this.__ranges[i];
    }
    addRange(r) { this.__ranges = [r]; }
    removeRange() { this.__ranges = []; }
    removeAllRanges() { this.__ranges = []; }
    empty() { this.__ranges = []; }
    collapse(n, o) { if (!n) { this.__ranges = []; return; } const r = new Range(); r.setStart(n, o || 0); r.setEnd(n, o || 0); this.__ranges = [r]; }
    setPosition(n, o) { this.collapse(n, o); }
    collapseToStart() { const r = this.__ranges[0]; if (r) r.collapse(true); }
    collapseToEnd() { const r = this.__ranges[0]; if (r) r.collapse(false); }
    selectAllChildren(n) { const r = new Range(); r.selectNodeContents(n); this.__ranges = [r]; }
    extend(n, o) { const r = this.__ranges[0]; if (r) r.setEnd(n, o || 0); }
    setBaseAndExtent(a, ao, f, fo) { const r = new Range(); r.setStart(a, ao); r.setEnd(f, fo); this.__ranges = [r]; }
    containsNode() { return false; }
    toString() { return this.__ranges.map(String).join(''); }
  }
  const selection = new Selection();

  // ---- window ---------------------------------------------------------------
  // The document's URL: changed by navigation within the document
  // (`history.pushState`, fragment changes) without loading a new one.
  let href = H('url');
  let url;
  try { url = new URL(href); } catch (e) { url = null; }
  function setDocumentUrl(u) {
    href = u;
    try { url = new URL(u); } catch (e) { url = null; }
    H('setUrl', u);
  }
  const part = (k, d) => (url ? url[k] : d);
  const location = {
    get href() { return href; },
    set href(v) { navigate(v); },
    get protocol() { return part('protocol', 'about:'); },
    get host() { return part('host', ''); },
    get hostname() { return part('hostname', ''); },
    get port() { return part('port', ''); },
    get pathname() { return part('pathname', 'blank'); },
    get search() { return part('search', ''); },
    set search(v) { if (url) { const u = new URL(href); u.search = v; navigate(u.href); } },
    get hash() { return part('hash', ''); },
    // A fragment change is a navigation within the document (HTML §7.4.2.3.3).
    set hash(v) {
      if (!url) return;
      const u = new URL(href);
      u.hash = v;
      if (u.href === href) return;
      const old = href;
      history.pushState(history.state, '', u.href);
      addTimer(() => {
        const e = new Event('hashchange');
        e.oldURL = old;
        e.newURL = u.href;
        ET.dispatchEvent.call(g, e);
      }, 0, [], false);
    },
    // Chrome reports "file://" for file: documents (an opaque origin elsewhere).
    get origin() { return this.protocol === 'file:' ? 'file://' : part('origin', 'null'); },
    assign(v) { navigate(v); },
    replace(v) { navigate(v); },
    reload() { navigate(href); },
    toString() { return href; },
  };
  // Session history of this document (HTML §7.4.3–7.4.4). Traversal to
  // an entry of the same document fires `popstate`; leaving the document
  // (before its first entry) is not supported.
  const historyEntries = [{ url: href, state: null }];
  let historyIndex = 0;
  const cloneState = (v) => { try { return clone(v, new Map()); } catch (e) { return v; } };
  const sameOrigin = (u) => { try { return !url || new URL(u).origin === url.origin; } catch (e) { return false; } };
  const stateUrl = (u, method) => {
    if (u === undefined || u === null) return href;
    const r = H('resolve', String(u));
    if (r === null || !sameOrigin(r)) throw domError('SecurityError', `Failed to execute '${method}' on 'History': A history state object with URL '${u}' cannot be created in a document with origin '${location.origin}'.`);
    return r;
  };
  const history = {
    get length() { return historyEntries.length; },
    get state() { return historyEntries[historyIndex].state; },
    scrollRestoration: 'auto',
    pushState(state, title, u) {
      const r = stateUrl(u, 'pushState');
      historyEntries.splice(historyIndex + 1);
      historyEntries.push({ url: r, state: cloneState(state) });
      historyIndex++;
      setDocumentUrl(r);
    },
    replaceState(state, title, u) {
      const r = stateUrl(u, 'replaceState');
      historyEntries[historyIndex] = { url: r, state: cloneState(state) };
      setDocumentUrl(r);
    },
    back() { this.go(-1); },
    forward() { this.go(1); },
    go(delta) {
      delta |= 0;
      if (!delta) { location.reload(); return; }
      const i = historyIndex + delta;
      if (i < 0 || i >= historyEntries.length) return;
      // Traversal is queued as a task.
      addTimer(() => {
        const old = href;
        historyIndex = i;
        setDocumentUrl(historyEntries[i].url);
        const e = new Event('popstate');
        e.state = historyEntries[i].state;
        ET.dispatchEvent.call(g, e);
        if (old.split('#')[0] === href.split('#')[0] && old !== href) {
          const h = new Event('hashchange');
          h.oldURL = old;
          h.newURL = href;
          ET.dispatchEvent.call(g, h);
        }
      }, 0, [], false);
    },
  };
  const [vw, vh] = H('viewport');
  const ua = H('ua');
  // High Resolution Time and Navigation Timing (L1 `timing`/`navigation`
  // and the L2 `navigation` entry). Offsets are a plausible sequence
  // relative to `timeOrigin`: the real network timings are not observed.
  const timeOrigin = Date.now();
  const navOffsets = { fetchStart: 1, domainLookupStart: 1, domainLookupEnd: 1, connectStart: 1, secureConnectionStart: 1, connectEnd: 1,
    requestStart: 2, responseStart: 50, responseEnd: 60, domInteractive: 100, domContentLoadedEventStart: 100,
    domContentLoadedEventEnd: 101, domComplete: 200, loadEventStart: 200, loadEventEnd: 201 };
  const timing = { navigationStart: timeOrigin, unloadEventStart: 0, unloadEventEnd: 0, redirectStart: 0, redirectEnd: 0, domLoading: timeOrigin + 60 };
  for (const [k, v] of Object.entries(navOffsets)) timing[k] = timeOrigin + v;
  timing.toJSON = function () { return Object.assign({}, this); };
  class PerformanceEntry { toJSON() { return Object.assign({}, this); } }
  const navEntry = Object.assign(Object.create(PerformanceEntry.prototype), navOffsets, {
    name: '', entryType: 'navigation', startTime: 0, duration: 201, initiatorType: 'navigation', nextHopProtocol: 'h2',
    workerStart: 0, redirectStart: 0, redirectEnd: 0, redirectCount: 0, unloadEventStart: 0, unloadEventEnd: 0,
    transferSize: 0, encodedBodySize: 0, decodedBodySize: 0, type: 'navigate', serverTiming: [],
  });
  const perfEntries = [];
  class Performance extends EventTarget {
    get timeOrigin() { return timeOrigin; }
    get timing() { return timing; }
    get navigation() { return { type: 0, redirectCount: 0, TYPE_NAVIGATE: 0, TYPE_RELOAD: 1, TYPE_BACK_FORWARD: 2 }; }
    get memory() { return { jsHeapSizeLimit: 4294705152, totalJSHeapSize: 10000000, usedJSHeapSize: 8000000 }; }
    now() { return vnow; }
    mark(name, opts) {
      const e = Object.assign(Object.create(PerformanceEntry.prototype), { name: String(name), entryType: 'mark', startTime: opts && opts.startTime !== undefined ? opts.startTime : vnow, duration: 0, detail: opts ? opts.detail : null });
      perfEntries.push(e);
      return e;
    }
    measure(name, start, end) {
      const at = (m, dflt) => { if (typeof m === 'number') return m; const e = perfEntries.filter((x) => x.name === m).pop(); return e ? e.startTime : m in navOffsets ? navOffsets[m] : dflt; };
      const st = typeof start === 'object' && start ? at(start.start, 0) : at(start, 0);
      const en = typeof start === 'object' && start ? at(start.end, vnow) : at(end, vnow);
      const e = Object.assign(Object.create(PerformanceEntry.prototype), { name: String(name), entryType: 'measure', startTime: st, duration: en - st });
      perfEntries.push(e);
      return e;
    }
    clearMarks(n) { for (let i = perfEntries.length - 1; i >= 0; i--) if (perfEntries[i].entryType === 'mark' && (n === undefined || perfEntries[i].name === n)) perfEntries.splice(i, 1); }
    clearMeasures(n) { for (let i = perfEntries.length - 1; i >= 0; i--) if (perfEntries[i].entryType === 'measure' && (n === undefined || perfEntries[i].name === n)) perfEntries.splice(i, 1); }
    clearResourceTimings() {}
    setResourceTimingBufferSize() {}
    getEntries() { return [navEntry, ...perfEntries]; }
    getEntriesByType(t) { return this.getEntries().filter((e) => e.entryType === t); }
    getEntriesByName(n, t) { return this.getEntries().filter((e) => e.name === n && (t === undefined || e.entryType === t)); }
    toJSON() { return { timeOrigin, timing, navigation: this.navigation }; }
  }
  const performance = new Performance();

  // Web Storage (HTML §12.2): in memory per page, like a fresh profile.
  // A Proxy makes `storage.key = v` / `storage.key` / `delete` behave as
  // the named-property setters, getters and deleters do.
  const storageData = new WeakMap();
  class Storage {
    get length() { return storageData.get(this).size; }
    key(i) { const k = [...storageData.get(this).keys()][i]; return k === undefined ? null : k; }
    getItem(k) { const v = storageData.get(this).get(String(k)); return v === undefined ? null : v; }
    setItem(k, v) { storageData.get(this).set(String(k), String(v)); }
    removeItem(k) { storageData.get(this).delete(String(k)); }
    clear() { storageData.get(this).clear(); }
  }
  const makeStorage = () => {
    const target = Object.create(Storage.prototype);
    const map = new Map();
    const proxy = new Proxy(target, {
      get(t, k, r) {
        if (typeof k === 'symbol' || k in Storage.prototype) return Reflect.get(t, k, proxy);
        return map.has(k) ? map.get(k) : undefined;
      },
      set(t, k, v) { if (typeof k === 'symbol') return Reflect.set(t, k, v); map.set(k, String(v)); return true; },
      has(t, k) { return typeof k === 'string' ? map.has(k) || k in Storage.prototype : k in t; },
      deleteProperty(t, k) { map.delete(String(k)); return true; },
      ownKeys() { return [...map.keys()]; },
      getOwnPropertyDescriptor(t, k) {
        return map.has(k) ? { value: map.get(k), writable: true, enumerable: true, configurable: true } : undefined;
      },
    });
    storageData.set(proxy, map);
    storageData.set(target, map);
    return proxy;
  };
  const localStorage = makeStorage();
  const sessionStorage = makeStorage();

  // Chrome's fixed plugin list (the built-in PDF viewer under five names)
  // and its two MIME types (HTML §8.9.1.6 "PDF viewing support").
  class MimeType {}
  class Plugin {}
  class PluginArray {}
  class MimeTypeArray {}
  const arrayLike = (proto, items, key) => {
    const a = Object.create(proto);
    items.forEach((it, i) => { a[i] = it; });
    Object.defineProperty(a, 'length', { value: items.length });
    a.item = (i) => items[i] || null;
    a.namedItem = (n) => items.find((it) => it[key] === n) || null;
    a.refresh = () => {};
    a[Symbol.iterator] = function* () { yield* items; };
    return a;
  };
  const pdfTypes = ['application/pdf', 'text/pdf'].map((type) => Object.assign(Object.create(MimeType.prototype), { type, suffixes: 'pdf', description: 'Portable Document Format' }));
  const plugins = ['PDF Viewer', 'Chrome PDF Viewer', 'Chromium PDF Viewer', 'Microsoft Edge PDF Viewer', 'WebKit built-in PDF'].map((name) => {
    const p = Object.assign(Object.create(Plugin.prototype), { name, filename: 'internal-pdf-viewer', description: 'Portable Document Format' });
    pdfTypes.forEach((t, i) => { p[i] = t; });
    Object.defineProperty(p, 'length', { value: pdfTypes.length });
    return p;
  });
  pdfTypes.forEach((t) => { t.enabledPlugin = plugins[0]; });
  const chromeMajor = (ua.match(/Chrome\/(\d+)/) || [])[1] || '0';
  const brands = [{ brand: 'Chromium', version: chromeMajor }, { brand: 'Google Chrome', version: chromeMajor }, { brand: 'Not_A Brand', version: '24' }];
  const navigator = {
    plugins: arrayLike(PluginArray.prototype, plugins, 'name'),
    mimeTypes: arrayLike(MimeTypeArray.prototype, pdfTypes, 'type'),
    pdfViewerEnabled: true,
    userAgentData: {
      brands,
      mobile: false,
      platform: 'macOS',
      getHighEntropyValues: () => Promise.resolve({ brands, mobile: false, platform: 'macOS', platformVersion: '10.15.7', architecture: 'arm', bitness: '64', model: '', uaFullVersion: chromeMajor + '.0.0.0' }),
      toJSON() { return { brands, mobile: false, platform: 'macOS' }; },
    },
    userAgent: ua,
    appVersion: ua.replace(/^Mozilla\//, ''),
    appName: 'Netscape',
    appCodeName: 'Mozilla',
    product: 'Gecko',
    vendor: 'Google Inc.',
    platform: 'MacIntel',
    language: 'en-US',
    languages: ['en-US', 'en'],
    cookieEnabled: true,
    onLine: true,
    hardwareConcurrency: 8,
    maxTouchPoints: 0,
    webdriver: false,
    javaEnabled() { return false; },
    sendBeacon() { return true; },
  };
  const fmt = (a) => {
    if (typeof a === 'string') return a;
    if (a instanceof Error) return `${a.name}: ${a.message}`;
    if (a instanceof Node) return `<${a.nodeName.toLowerCase()}>`;
    try { const s = JSON.stringify(a); return s === undefined ? String(a) : s; } catch (e) { return String(a); }
  };
  const console = {};
  for (const level of ['log', 'info', 'warn', 'error', 'debug', 'trace']) {
    console[level] = (...args) => H('log', level, args.map(fmt).join(' '));
  }
  for (const k of ['group', 'groupCollapsed', 'groupEnd', 'time', 'timeEnd', 'timeLog', 'count', 'assert', 'table', 'dir']) {
    console[k] = () => {};
  }

  // Timers run on virtual time (like Chrome's --virtual-time-budget): the
  // host advances the clock to each due timer in order.
  let vnow = 0;
  let seq = 0;
  let nesting = 0;
  const timers = new Map();
  function addTimer(fn, delay, args, repeat) {
    if (typeof fn !== 'function') { const src = String(fn); fn = () => (0, eval)(src); }
    delay = Math.max(0, Number(delay) || 0);
    if (nesting >= 5 && delay < 4) delay = 4; // HTML timer nesting clamp
    const id = ++seq;
    timers.set(id, { id, fn, args, delay, repeat, due: vnow + delay, order: id, nest: nesting + 1 });
    return id;
  }
  function runNextTimer(limit) {
    let best = null;
    for (const t of timers.values()) {
      if (!best || t.due < best.due || (t.due === best.due && t.order < best.order)) best = t;
    }
    if (!best || best.due > limit) return false;
    vnow = Math.max(vnow, best.due);
    if (best.repeat) { best.due = vnow + Math.max(best.delay, 1); best.order = ++seq; } else timers.delete(best.id);
    nesting = best.nest;
    try { best.fn.apply(g, best.args); } catch (e) { reportError(e); } finally { nesting = 0; }
    return true;
  }
  // Structured clone (HTML §2.7) for plain data: primitives, arrays,
  // plain objects, Date, RegExp, Map, Set; functions and DOM nodes throw.
  // ---- structured serialisation (HTML §2.7) --------------------------------
  // ser() turns a value into a JSON-safe tree, deser() rebuilds it: the two
  // together are structuredClone(), and the JSON form crosses to other
  // script contexts (windows, frames, workers). Objects are numbered in
  // visiting order, so shared and cyclic references survive. MessagePorts
  // must be in the transfer list: `ports` maps them to their index there,
  // or is null for a copy within this context (ports stay as they are).
  const bytesToStr = (u8) => {
    let out = '';
    for (let i = 0; i < u8.length; i += 8192) out += String.fromCharCode.apply(null, u8.subarray(i, i + 8192));
    return out;
  };
  const strToBytes = (str) => {
    const u8 = new Uint8Array(str.length);
    for (let i = 0; i < str.length; i++) u8[i] = str.charCodeAt(i) & 255;
    return u8;
  };
  const VIEWS = ['Int8Array', 'Uint8Array', 'Uint8ClampedArray', 'Int16Array', 'Uint16Array', 'Int32Array', 'Uint32Array', 'Float32Array', 'Float64Array', 'BigInt64Array', 'BigUint64Array', 'DataView'];
  const cloneError = (what) => domError('DataCloneError', `Failed to execute 'postMessage': ${what} could not be cloned.`);
  function ser(v, seen, ports) {
    switch (typeof v) {
      case 'undefined': return { $: 'u' };
      case 'boolean': case 'string': return v;
      case 'number': return Number.isFinite(v) && !Object.is(v, -0) ? v : { $: 'n', v: String(Object.is(v, -0) ? '-0' : v) };
      case 'bigint': return { $: 'b', v: String(v) };
      case 'function': case 'symbol': throw cloneError(String(v));
      default: break;
    }
    if (v === null) return null;
    if (seen.has(v)) return { $: 'r', i: seen.get(v) };
    if (v instanceof MessagePort) {
      if (ports === null) return { $: 'P', o: v };
      const k = ports.indexOf(v);
      if (k < 0) throw cloneError('A MessagePort');
      return { $: 'p', i: k };
    }
    if (typeof Node !== 'undefined' && v instanceof Node) throw cloneError('A DOM node');
    if (v instanceof Promise || v instanceof WeakMap || v instanceof WeakSet) throw cloneError(Object.prototype.toString.call(v));
    const i = seen.size;
    seen.set(v, i);
    const rec = (x) => ser(x, seen, ports);
    if (Array.isArray(v)) return { $: 'a', i, v: Array.from(v, rec) };
    if (v instanceof Date) return { $: 'd', i, v: v.getTime() };
    if (v instanceof RegExp) return { $: 're', i, s: v.source, f: v.flags };
    if (v instanceof Map) return { $: 'm', i, v: Array.from(v, ([k, x]) => [rec(k), rec(x)]) };
    if (v instanceof Set) return { $: 's', i, v: Array.from(v, rec) };
    if (v instanceof ArrayBuffer) return { $: 'ab', i, v: bytesToStr(new Uint8Array(v)) };
    if (ArrayBuffer.isView(v)) {
      const t = VIEWS.find((n) => g[n] && v instanceof g[n]) || 'Uint8Array';
      return { $: 'tv', i, t, b: rec(v.buffer), o: v.byteOffset, l: t === 'DataView' ? v.byteLength : v.length };
    }
    if (v instanceof Blob) return { $: 'bl', i, v: bytesToStr(v.__bytes), t: v.type, n: v instanceof File ? v.name : null };
    if (v instanceof Error) return { $: 'e', i, n: v.name, m: v.message, s: v.stack };
    if (v instanceof Boolean || v instanceof Number || v instanceof String) return { $: 'w', i, v: rec(v.valueOf()) };
    const o = {};
    for (const k of Object.keys(v)) o[k] = rec(v[k]);
    return { $: 'o', i, v: o };
  }
  function deser(t, ports, objs) {
    objs = objs || [];
    if (t === null || typeof t !== 'object') return t;
    if (Array.isArray(t)) return t.map((x) => deser(x, ports, objs)); // not produced by ser
    const rec = (x) => deser(x, ports, objs);
    const put = (o) => { objs[t.i] = o; return o; };
    switch (t.$) {
      case 'u': return undefined;
      case 'n': return Number(t.v);
      case 'b': return BigInt(t.v);
      case 'r': return objs[t.i];
      case 'P': return t.o;
      case 'p': return ports[t.i];
      case 'a': { const a = put([]); t.v.forEach((x, k) => { a[k] = rec(x); }); return a; }
      case 'd': return put(new Date(t.v));
      case 're': return put(new RegExp(t.s, t.f));
      case 'm': { const m = put(new Map()); for (const [k, x] of t.v) m.set(rec(k), rec(x)); return m; }
      case 's': { const st = put(new Set()); for (const x of t.v) st.add(rec(x)); return st; }
      case 'ab': return put(strToBytes(t.v).buffer);
      case 'tv': {
        const C = g[t.t] || Uint8Array;
        const slot = t.i;
        objs[slot] = null;
        const v = new C(rec(t.b), t.o, t.l);
        objs[slot] = v;
        return v;
      }
      case 'bl': return put(t.n === null ? new Blob([strToBytes(t.v)], { type: t.t }) : new File([strToBytes(t.v)], t.n, { type: t.t }));
      case 'e': {
        const C = { EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError }[t.n] || Error;
        const e = put(new C(t.m));
        if (t.s !== undefined) e.stack = t.s;
        return e;
      }
      case 'w': return put(Object(rec(t.v)));
      case 'o': {
        const o = put({});
        for (const k of Object.keys(t.v)) o[k] = rec(t.v[k]);
        return o;
      }
      default: return undefined;
    }
  }
  function clone(v) {
    return deser(ser(v, new Map(), null), null);
  }
  let rafSeq = 0;
  const rafs = new Map();

  // ---- cross-window messaging (HTML §9.4.3) ---------------------------------
  // Other windows (the embedding page, documents in <iframe>s) run in their
  // own script contexts: here they are proxies whose postMessage hands the
  // structured-cloned, JSON-serialised data to the embedder, which fires
  // `message` at the receiving window.
  class MessageEvent extends Event {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.data = init.data === undefined ? null : init.data;
      this.origin = init.origin || '';
      this.lastEventId = init.lastEventId || '';
      this.source = init.source || null;
      this.ports = init.ports || [];
    }
  }
  // MessageChannel (HTML §9.5): two entangled ports in this window.
  class MessagePort extends EventTarget {
    constructor() {
      super();
      this.__other = null;
      this.__queue = [];
      this.__started = false;
      this.__closed = false;
      this.__onmessage = null;
    }
    get onmessage() { return this.__onmessage; }
    set onmessage(f) { this.__onmessage = f; this.start(); } // setting onmessage starts the port
    start() {
      if (this.__started) return;
      this.__started = true;
      this.__flush();
    }
    __flush() {
      if (!this.__started || this.__closed) return;
      const q = this.__queue;
      this.__queue = [];
      for (const [data, ports] of q) {
        addTimer(() => { if (!this.__closed) ET.dispatchEvent.call(this, new MessageEvent('message', { data, ports })); }, 0, [], false);
      }
    }
    postMessage(data, transfer) {
      if (this.__closed) return;
      if (this.__remote) {
        // The other end is in another context (see exportPort).
        H('portPost', this.__remote[0], this.__remote[1], encodeMessage(data, transfer));
        return;
      }
      const o = this.__other;
      if (!o) return;
      o.__queue.push([clone(data), transferredPorts(transfer)]);
      o.__flush();
    }
    close() {
      this.__closed = true;
      if (this.__remote) {
        H('portClose', this.__remote[0], this.__remote[1]);
        remotePorts.delete(this.__remote.join(':'));
        this.__remote = null;
      }
      if (this.__other) this.__other.__other = null;
      this.__other = null;
    }
  }
  // Ports whose other end is in another context, by "channel:end".
  const remotePorts = new Map();
  // Sends `p` to another context: returns the registry end it travels as.
  // A port entangled with one here becomes end 1 of a new channel, its
  // partner end 0; messages already queued for `p` go along with it.
  function exportPort(p) {
    let end;
    if (p.__remote) {
      end = p.__remote;
      remotePorts.delete(end.join(':'));
      H('portRelease', end[0], end[1]);
    } else {
      const ch = H('portChannel');
      end = [ch, 1];
      const o = p.__other;
      if (o) {
        o.__other = null;
        o.__remote = [ch, 0];
        remotePorts.set(ch + ':0', o);
      }
      for (const [data] of p.__queue) {
        try { H('portPost', ch, 0, JSON.stringify({ v: ser(data, new Map(), []), p: [] })); } catch (e) { /* held ports: dropped */ }
      }
    }
    p.__queue = [];
    p.__other = null;
    p.__remote = null;
    p.__closed = true; // the transferred object is detached here
    return end;
  }
  // Receives a port sent from another context.
  function adoptPort(ch, end) {
    const p = new MessagePort();
    p.__remote = [ch, end];
    remotePorts.set(ch + ':' + end, p);
    H('portAdopt', ch, end);
    return p;
  }
  // A message for another context: JSON with the data and the
  // transferred ports' registry ends.
  function encodeMessage(data, transfer) {
    try {
      return encodeMessageNow(data, transfer);
    } catch (e) {
      H('msgTrace', `postMessage failed: ${e && e.name}: ${e && e.message}`);
      throw e;
    }
  }
  function encodeMessageNow(data, transfer) {
    const ports = transferredPorts(transfer);
    if (new Set(ports).size !== ports.length || ports.some((p) => p.__closed)) throw cloneError('A MessagePort');
    const v = ser(data, new Map(), ports);
    return JSON.stringify({ v, p: ports.map(exportPort) });
  }
  function decodeMessage(json) {
    const m = JSON.parse(json);
    const ports = (m.p || []).map(([ch, end]) => adoptPort(ch, end));
    return { data: deser(m.v, ports), ports };
  }
  class MessageChannel {
    constructor() {
      this.port1 = new MessagePort();
      this.port2 = new MessagePort();
      this.port1.__other = this.port2;
      this.port2.__other = this.port1;
    }
  }
  function transferredPorts(t) {
    const a = Array.isArray(t) ? t : t && typeof t === 'object' && Array.isArray(t.transfer) ? t.transfer : [];
    return a.filter((p) => p instanceof MessagePort);
  }
  const remoteWindows = new Map();
  function remoteWindow(kind, id) {
    const key = kind + id;
    if (remoteWindows.has(key)) return remoteWindows.get(key);
    const w = {
      postMessage(data, targetOrigin, transfer) {
        if (targetOrigin && typeof targetOrigin === 'object') {
          transfer = targetOrigin.transfer;
          targetOrigin = targetOrigin.targetOrigin;
        }
        H('postMessage', kind, id, encodeMessage(data, transfer), targetOrigin === undefined ? '/' : String(targetOrigin));
      },
      closed: false,
      length: 0,
      focus() {},
      blur() {},
      close() {},
      get location() { throw domError('SecurityError', 'Blocked a frame from accessing a cross-origin frame.'); },
      // Setting `location` is allowed across origins; navigating another
      // window from here is not supported yet, so it is ignored.
      set location(v) { void v; },
      get document() { throw domError('SecurityError', 'Blocked a frame from accessing a cross-origin frame.'); },
    };
    w.window = w.self = w;
    w.parent = w.top = kind === 'parent' ? w : g.top;
    // The parent's other frames, by name (`parent.frames[name]`).
    w.frames = kind !== 'parent' ? w : new Proxy(w, {
      get(t, k) { return typeof k === 'string' && !(k in t) && !/^\d+$/.test(k) ? remoteWindow('sibling', k) : t[k]; },
    });
    // Other members (WindowProxy [[Get]], HTML §7.2.3): a same-origin
    // window offers the standard built-ins (pages take pristine `JSON`,
    // `String`… from a blank iframe), here the page's own; across origins
    // anything outside the allow-list throws SecurityError, except the
    // names promise and spread checks probe (`then`).
    const proxy = new Proxy(w, {
      get(t, k, r) {
        if (typeof k !== 'string' || k in t || /^\d+$/.test(k)) return Reflect.get(t, k, r);
        if (sameOriginWindow(kind, id)) return SHARED_GLOBALS.has(k) ? g[k] : undefined;
        if (k === 'then') return undefined;
        throw domError('SecurityError', `Failed to read a named property '${k}' from 'Window': Blocked a frame with origin "${location.origin}" from accessing a cross-origin frame.`);
      },
    });
    // `self`, `window` and (for frames) `frames` are the proxy itself.
    w.window = w.self = proxy;
    if (kind !== 'parent') w.frames = proxy;
    remoteWindows.set(key, proxy);
    return proxy;
  }
  // The built-ins a same-origin window shares here: ECMAScript's globals
  // and stateless Web APIs.
  const SHARED_GLOBALS = new Set(['Object', 'Function', 'Array', 'Number', 'Boolean', 'String', 'Symbol', 'BigInt', 'Date', 'RegExp', 'Promise',
    'Error', 'TypeError', 'RangeError', 'SyntaxError', 'ReferenceError', 'EvalError', 'URIError', 'AggregateError', 'JSON', 'Math', 'Reflect', 'Proxy',
    'Intl', 'Map', 'Set', 'WeakMap', 'WeakSet', 'WeakRef', 'FinalizationRegistry', 'ArrayBuffer', 'SharedArrayBuffer', 'DataView', 'Atomics',
    'Int8Array', 'Uint8Array', 'Uint8ClampedArray', 'Int16Array', 'Uint16Array', 'Int32Array', 'Uint32Array', 'Float32Array', 'Float64Array',
    'BigInt64Array', 'BigUint64Array', 'parseInt', 'parseFloat', 'isNaN', 'isFinite', 'encodeURI', 'encodeURIComponent', 'decodeURI',
    'decodeURIComponent', 'escape', 'unescape', 'NaN', 'Infinity', 'globalThis', 'setTimeout', 'clearTimeout', 'setInterval', 'clearInterval',
    'queueMicrotask', 'structuredClone', 'atob', 'btoa', 'TextEncoder', 'TextDecoder', 'URL', 'URLSearchParams', 'Blob', 'console', 'crypto',
    'performance', 'navigator', 'Event', 'CustomEvent', 'EventTarget', 'MessageChannel', 'Headers', 'Request', 'Response', 'fetch',
    'XMLHttpRequest', 'AbortController', 'DOMException', 'Node', 'Element', 'HTMLElement', 'HTMLIFrameElement']);
  // Whether the window is same-origin with this document: an <iframe>
  // without a src (or about:blank, srcdoc) inherits our origin.
  function sameOriginWindow(kind, id) {
    if (kind === 'parent') return g.origin !== 'null' && H('parentOrigin') === g.origin;
    if (kind !== 'frame') return false;
    const el = wrap(id);
    if (!el || !el.isConnected) return false;
    if (el.hasAttribute('srcdoc')) return true;
    const src = (el.getAttribute('src') || '').trim();
    if (src === '' || /^about:(blank|srcdoc)$/i.test(src)) return true;
    if (g.origin === 'null') return false;
    try { return new URL(String(H('resolve', src) || src)).origin === g.origin; } catch (e) { return false; }
  }
  const framed = H('framed');
  const parentWindow = framed ? remoteWindow('parent', 0) : g;
  function postToSelf(data, targetOrigin, transfer) {
    const copy = clone(data);
    const origin = location.origin;
    const ports = transferredPorts(transfer !== undefined ? transfer : targetOrigin);
    addTimer(() => ET.dispatchEvent.call(g, new MessageEvent('message', { data: copy, origin, source: g, ports })), 0, [], false);
  }
  Object.defineProperty(g.HTMLIFrameElement.prototype, 'contentWindow', {
    get() { return this.isConnected ? remoteWindow('frame', this.__id) : null; },
    configurable: true,
  });
  Object.defineProperty(g.HTMLIFrameElement.prototype, 'contentDocument', { get() { return null; }, configurable: true });

  // ---- base64 (HTML §8.3) ------------------------------------------------------
  const B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
  function btoa(data) {
    const str = String(data);
    if (/[^\u0000-ÿ]/.test(str)) throw domError('InvalidCharacterError', "Failed to execute 'btoa' on 'Window': The string to be encoded contains characters outside of the Latin1 range.");
    let out = '';
    for (let i = 0; i < str.length; i += 3) {
      const a = str.charCodeAt(i), b = str.charCodeAt(i + 1), c = str.charCodeAt(i + 2);
      const n = (a << 16) | ((b || 0) << 8) | (c || 0);
      out += B64[n >> 18] + B64[(n >> 12) & 63] + (i + 1 < str.length ? B64[(n >> 6) & 63] : '=') + (i + 2 < str.length ? B64[n & 63] : '=');
    }
    return out;
  }
  function atob(data) {
    let str = String(data).replace(/[\t\n\f\r ]/g, '');
    if (str.length % 4 === 0) str = str.replace(/==?$/, '');
    if (str.length % 4 === 1 || /[^A-Za-z0-9+/]/.test(str)) throw domError('InvalidCharacterError', "Failed to execute 'atob' on 'Window': The string to be decoded is not correctly encoded.");
    let out = '', buf = 0, bits = 0;
    for (const ch of str) {
      buf = (buf << 6) | B64.indexOf(ch);
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        out += String.fromCharCode((buf >> bits) & 255);
      }
    }
    return out;
  }

  // ---- Blob, File, FileReader, blob: URLs (File API) ---------------------------
  const utf8 = (str) => new TextEncoder().encode(str);
  class Blob {
    constructor(parts, opts) {
      const chunks = [];
      for (const part of parts === undefined ? [] : Array.from(parts)) {
        if (part instanceof Blob) chunks.push(part.__bytes);
        else if (part instanceof ArrayBuffer) chunks.push(new Uint8Array(part.slice(0)));
        else if (ArrayBuffer.isView(part)) chunks.push(new Uint8Array(part.buffer.slice(part.byteOffset, part.byteOffset + part.byteLength)));
        else chunks.push(utf8(String(part)));
      }
      const bytes = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
      let at = 0;
      for (const c of chunks) { bytes.set(c, at); at += c.length; }
      this.__bytes = bytes;
      const type = opts && opts.type !== undefined ? String(opts.type) : '';
      this.type = /^[ -~]*$/.test(type) ? type.toLowerCase() : '';
    }
    get size() { return this.__bytes.length; }
    slice(start, end, type) {
      const n = this.size;
      const clamp = (x, d) => (x === undefined ? d : x < 0 ? Math.max(n + x, 0) : Math.min(x, n));
      const b = new Blob([], { type: type === undefined ? '' : type });
      b.__bytes = this.__bytes.slice(clamp(start, 0), Math.max(clamp(end, n), clamp(start, 0)));
      return b;
    }
    text() { return Promise.resolve(new TextDecoder().decode(this.__bytes)); }
    arrayBuffer() { return Promise.resolve(this.__bytes.slice().buffer); }
    bytes() { return Promise.resolve(this.__bytes.slice()); }
    get [Symbol.toStringTag]() { return 'Blob'; }
  }
  class File extends Blob {
    constructor(parts, name, opts) {
      super(parts, opts);
      this.name = String(name);
      this.lastModified = opts && opts.lastModified !== undefined ? Number(opts.lastModified) : Date.now();
    }
    get [Symbol.toStringTag]() { return 'File'; }
  }
  class FileReader extends EventTarget {
    constructor() {
      super();
      this.readyState = 0;
      this.result = null;
      this.error = null;
      for (const n of ['loadstart', 'progress', 'load', 'loadend', 'error', 'abort']) this['on' + n] = null;
    }
    __read(blob, how) {
      if (!(blob instanceof Blob)) throw new TypeError("Failed to execute 'read' on 'FileReader': parameter 1 is not of type 'Blob'.");
      if (this.readyState === 1) throw domError('InvalidStateError', 'The object is already busy reading Blobs.');
      this.readyState = 1;
      this.result = null;
      addTimer(() => {
        ET.dispatchEvent.call(this, new Event('loadstart'));
        const b = blob.__bytes;
        this.result = how === 'text' ? new TextDecoder().decode(b)
          : how === 'buffer' ? b.slice().buffer
          : how === 'binary' ? bytesToStr(b)
          : `data:${blob.type || 'application/octet-stream'};base64,${btoa(bytesToStr(b))}`;
        this.readyState = 2;
        ET.dispatchEvent.call(this, new Event('load'));
        ET.dispatchEvent.call(this, new Event('loadend'));
      }, 0, [], false);
    }
    readAsText(b) { this.__read(b, 'text'); }
    readAsArrayBuffer(b) { this.__read(b, 'buffer'); }
    readAsBinaryString(b) { this.__read(b, 'binary'); }
    readAsDataURL(b) { this.__read(b, 'url'); }
    abort() { this.readyState = 2; this.result = null; }
  }
  FileReader.EMPTY = 0;
  FileReader.LOADING = 1;
  FileReader.DONE = 2;
  // blob: URLs created in this context (File API §8).
  const blobUrls = new Map();
  URL.createObjectURL = function createObjectURL(blob) {
    if (!(blob instanceof Blob)) throw new TypeError("Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.");
    const u = `blob:${location.origin}/${crypto.randomUUID()}`;
    blobUrls.set(u, blob);
    return u;
  };
  URL.revokeObjectURL = function revokeObjectURL(u) { blobUrls.delete(String(u)); };

  class ErrorEvent extends Event {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.message = init.message || '';
      this.filename = init.filename || '';
      this.lineno = init.lineno || 0;
      this.colno = init.colno || 0;
      this.error = init.error === undefined ? null : init.error;
    }
  }

  // ---- dedicated workers (HTML §10.2) ------------------------------------------
  // Each worker runs in a script context of its own, on its own thread;
  // messages to and from it go through the host's mail registry.
  const workers = new Map(); // context id -> Worker
  // The text behind a blob: or data: URL, or null to fetch the URL.
  function scriptText(u) {
    if (u.protocol === 'blob:') {
      const b = blobUrls.get(u.href);
      return b ? new TextDecoder().decode(b.__bytes) : '';
    }
    if (u.protocol === 'data:') {
      const href = u.href;
      const comma = href.indexOf(',');
      const meta = href.slice(5, comma < 0 ? href.length : comma);
      const body = comma < 0 ? '' : href.slice(comma + 1);
      if (/;\s*base64\s*$/i.test(meta)) return new TextDecoder().decode(strToBytes(atob(decodeURIComponent(body))));
      return new TextDecoder().decode(strToBytes(unescape(body)));
    }
    return null;
  }
  class Worker extends EventTarget {
    constructor(scriptURL, options) {
      super();
      if (arguments.length < 1) throw new TypeError("Failed to construct 'Worker': 1 argument required, but only 0 present.");
      let u;
      try { u = new URL(String(scriptURL), location.href); } catch (e) {
        throw domError('SyntaxError', `Failed to construct 'Worker': The URL '${scriptURL}' is invalid.`);
      }
      let source = scriptText(u);
      if (source === null && u.origin !== location.origin) {
        throw domError('SecurityError', `Failed to construct 'Worker': Script at '${u.href}' cannot be accessed from origin '${location.origin}'.`);
      }
      this.onmessage = null;
      this.onmessageerror = null;
      this.onerror = null;
      const name = options && typeof options === 'object' && options.name !== undefined ? String(options.name) : '';
      this.__ctx = H('workerStart', u.href, source, name);
      if (this.__ctx !== null) workers.set(this.__ctx, this);
    }
    postMessage(data, transfer) {
      const msg = encodeMessage(data, transfer);
      if (this.__ctx !== null) H('workerPost', this.__ctx, msg);
    }
    terminate() {
      if (this.__ctx === null) return;
      H('workerTerminate', this.__ctx);
      workers.delete(this.__ctx);
      this.__ctx = null;
    }
  }
  const isWorker = H('isWorker');
  let workerClosed = false;

  // ---- Web Crypto: getRandomValues, randomUUID (WebCrypto §10) ----------------
  const crypto = {
    getRandomValues(a) {
      const ok = a instanceof Int8Array || a instanceof Uint8Array || a instanceof Uint8ClampedArray || a instanceof Int16Array
        || a instanceof Uint16Array || a instanceof Int32Array || a instanceof Uint32Array
        || (typeof BigInt64Array !== 'undefined' && (a instanceof BigInt64Array || a instanceof BigUint64Array));
      if (!ok) throw domError('TypeMismatchError', "Failed to execute 'getRandomValues' on 'Crypto': The provided ArrayBufferView is of type '" + (a && a.constructor ? a.constructor.name : typeof a) + "', which is not an integer array type.");
      if (a.byteLength > 65536) throw domError('QuotaExceededError', `Failed to execute 'getRandomValues' on 'Crypto': The ArrayBufferView's byte length (${a.byteLength}) exceeds the number of bytes of entropy available via this API (65536).`);
      const s = H('randomBytes', a.byteLength);
      if (s === null) throw domError('OperationError', 'No secure random source.');
      const bytes = new Uint8Array(a.buffer, a.byteOffset, a.byteLength);
      for (let i = 0; i < bytes.length; i++) bytes[i] = s.charCodeAt(i);
      return a;
    },
    randomUUID() {
      const b = crypto.getRandomValues(new Uint8Array(16));
      b[6] = (b[6] & 0x0f) | 0x40; // version 4
      b[8] = (b[8] & 0x3f) | 0x80; // variant 10
      const h = [...b].map((x) => x.toString(16).padStart(2, '0')).join('');
      return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
    },
  };

  const props = {
    crypto, atob, btoa, Blob, File, FileReader, ErrorEvent, Worker,
    window: g, self: g, top: framed ? parentWindow : g, parent: parentWindow, frames: g, globalThis: g, MessageEvent,
    MessageChannel, MessagePort, MutationObserver, WebKitMutationObserver: MutationObserver, MutationRecord,
    frameElement: null,
    name: H('windowName'),
    document, location, navigator, console, PromiseRejectionEvent, Performance, PerformanceEntry, Storage, localStorage, sessionStorage, MimeType, Plugin, PluginArray, MimeTypeArray,
    Node, Element, HTMLElement, SVGElement, Text, Comment, CharacterData, DocumentFragment, DocumentType, Document,
    HTMLDocument: Document, EventTarget, Event, CustomEvent, DOMTokenList,
    UIEvent, MouseEvent, PointerEvent, KeyboardEvent, InputEvent, FocusEvent, Range, Selection,
    getSelection: () => selection,
    DOMException, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, AbortSignal,
    Headers, Request, Response, fetch, XMLHttpRequest, XMLHttpRequestEventTarget,
    innerWidth: vw, innerHeight: vh, outerWidth: vw, outerHeight: vh, devicePixelRatio: 1,
    scrollX: 0, scrollY: 0, pageXOffset: 0, pageYOffset: 0, screenX: 0, screenY: 0,
    screen: { width: vw, height: vh, availWidth: vw, availHeight: vh, colorDepth: 24, pixelDepth: 24 },
    history,
    performance,
    setTimeout: (fn, d, ...a) => addTimer(fn, d, a, false),
    setInterval: (fn, d, ...a) => addTimer(fn, d, a, true),
    clearTimeout: (id) => { timers.delete(id); },
    clearInterval: (id) => { timers.delete(id); },
    requestAnimationFrame: (fn) => { const id = ++rafSeq; rafs.set(id, addTimer(() => { rafs.delete(id); fn(vnow); }, 16, [], false)); return id; },
    cancelAnimationFrame: (id) => { timers.delete(rafs.get(id)); rafs.delete(id); },
    requestIdleCallback: (fn) => addTimer(() => fn({ didTimeout: false, timeRemaining: () => 50 }), 1, [], false),
    cancelIdleCallback: (id) => { timers.delete(id); },
    queueMicrotask: (fn) => {
      if (typeof fn !== 'function') throw new TypeError("Failed to execute 'queueMicrotask' on 'Window': parameter 1 is not of type 'Function'.");
      nativeThen.call(resolvedPromise, () => { try { fn(); } catch (e) { reportError(e); } });
    },
    Image: function Image(w, h) {
      const img = document.createElement('img');
      if (w !== undefined) img.setAttribute('width', w);
      if (h !== undefined) img.setAttribute('height', h);
      return img;
    },
    Audio: function Audio(src) {
      const a = document.createElement('audio');
      a.setAttribute('preload', 'auto');
      if (src !== undefined) a.setAttribute('src', src);
      return a;
    },
    structuredClone: (v) => clone(v),
    scrollTo() {}, scroll() {}, scrollBy() {}, alert() {}, confirm: () => false, prompt: () => null,
    // A single-tab simplification: `open()` navigates this tab.
    open: (u) => { if (u) navigate(u); return null; },
    focus() {}, blur() {}, print() {}, postMessage: postToSelf,
    getComputedStyle: (el) => (el && el.style) || styleFor(document.documentElement), // inline style only (FR-JS-5)
    matchMedia: (q) => ({ matches: false, media: String(q), addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {} }),
    CSS: {
      supports: () => true,
      escape: (s) => String(s).replace(/([^\w-])/g, '\\$1').replace(/^(\d)/, '\\3$1 '),
    },
  };
  for (const [k, v] of Object.entries(props)) {
    Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: k !== 'globalThis' });
  }
  for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) {
    Object.defineProperty(g, k, { value: (...a) => ET[k].apply(g, a), writable: true, configurable: true });
  }

  // GlobalEventHandlers (HTML §8.1.8.1): `on<event>` properties exist,
  // initially null, on elements, the document and the window; pages
  // feature-detect support with `'on' + type in window`.
  const handlerNames = ('abort auxclick beforeinput beforetoggle blur cancel canplay canplaythrough change click close contextmenu copy cuechange cut dblclick '
    + 'drag dragend dragenter dragleave dragover dragstart drop durationchange emptied ended error focus focusin focusout formdata input invalid keydown '
    + 'keypress keyup load loadeddata loadedmetadata loadstart mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup paste pause play '
    + 'playing pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup progress ratechange reset resize scroll '
    + 'scrollend securitypolicyviolation seeked seeking select selectionchange selectstart slotchange stalled submit suspend timeupdate toggle '
    + 'touchcancel touchend touchmove touchstart transitioncancel transitionend transitionrun transitionstart volumechange waiting wheel '
    + 'animationstart animationend animationiteration animationcancel beforematch beforexrselect command contentvisibilityautostatechange '
    + 'contextlost contextrestored gotpointercapture lostpointercapture mousewheel pointerrawupdate scrollsnapchange scrollsnapchanging '
    + 'webkitanimationend webkitanimationiteration webkitanimationstart webkittransitionend').split(' ');
  const windowOnly = ('afterprint appinstalled beforeinstallprompt beforeprint beforeunload devicemotion deviceorientation deviceorientationabsolute '
    + 'gamepadconnected gamepaddisconnected hashchange languagechange message messageerror offline online pagehide pagereveal pageshow pageswap popstate '
    + 'rejectionhandled search storage unhandledrejection unload').split(' ');
  for (const proto of [HTMLElement.prototype, Document.prototype]) {
    for (const n of handlerNames) {
      Object.defineProperty(proto, 'on' + n, {
        get() { return this.__h && this.__h[n] || null; },
        set(f) { (this.__h || (this.__h = Object.create(null)))[n] = typeof f === 'function' ? f : null; },
        configurable: true,
        enumerable: true,
      });
    }
  }
  for (const n of handlerNames.concat(windowOnly)) {
    if (!(('on' + n) in g)) Object.defineProperty(g, 'on' + n, { value: null, writable: true, configurable: true, enumerable: true });
  }

  // ---- small window members (batch 1 of SRS §6 item 6.7) -------------------------
  // Values as Chrome reports them for a page in a normal tab.
  // Secure contexts (Secure Contexts §3.1): https, wss, file and loopback
  // hosts are potentially trustworthy; opaque origins (data:) are not.
  const secure = (() => {
    let u = location;
    try { if (location.protocol === 'blob:') u = new URL(location.pathname); } catch (e) { return false; }
    const p = u.protocol;
    const h = u.hostname;
    if (p === 'https:' || p === 'wss:' || p === 'file:' || p === 'chrome:' || p === 'about:') return true;
    if (p === 'http:' || p === 'ws:') return h === 'localhost' || h.endsWith('.localhost') || /^127\./.test(h) || h === '[::1]';
    return false;
  })();
  function BarProp() { throw new TypeError('Illegal constructor'); }
  Object.defineProperty(BarProp.prototype, 'visible', { get() { return true; }, configurable: true, enumerable: true });
  Object.defineProperty(BarProp.prototype, Symbol.toStringTag, { value: 'BarProp', configurable: true });
  const bar = () => Object.create(BarProp.prototype);
  function Window() { throw new TypeError('Illegal constructor'); }
  Object.defineProperty(Window, Symbol.hasInstance, { value: (o) => o === g });
  Object.defineProperty(Window.prototype, Symbol.toStringTag, { value: 'Window', configurable: true });
  class VisualViewport extends EventTarget {
    get width() { return g.innerWidth; }
    get height() { return g.innerHeight; }
    get scale() { return 1; }
    get offsetLeft() { return 0; }
    get offsetTop() { return 0; }
    get pageLeft() { return g.scrollX; }
    get pageTop() { return g.scrollY; }
  }
  Object.defineProperty(VisualViewport.prototype, Symbol.toStringTag, { value: 'VisualViewport', configurable: true });
  const visualViewport = new VisualViewport();
  Object.assign(visualViewport, { onresize: null, onscroll: null, onscrollend: null });
  // Prioritized Task Scheduling: each posted task queues one tick; a tick
  // runs the highest-priority ready task (yield() continuations rank just
  // above their priority), which reproduces Chrome's order against timers.
  const RANK = { 'user-blocking': 0, 'user-visible': 2, background: 4 };
  const schedQueue = [];
  let schedSeq = 0;
  let schedRank = null; // the rank of the task running now
  function schedTick() {
    if (!schedQueue.length) return;
    let best = 0;
    for (let i = 1; i < schedQueue.length; i++) {
      const a = schedQueue[i];
      const b = schedQueue[best];
      if (a.rank < b.rank || (a.rank === b.rank && a.seq < b.seq)) best = i;
    }
    const t = schedQueue.splice(best, 1)[0];
    const outer = schedRank;
    schedRank = t.base;
    try { t.run(); } finally { schedRank = outer; }
  }
  function schedule(rank, base, run, delay) {
    const entry = { rank, base, run, seq: 0 };
    const enqueue = () => { if (entry.dead) return; entry.seq = ++schedSeq; schedQueue.push(entry); addTimer(schedTick, 0, [], false); };
    if (delay > 0) addTimer(enqueue, delay, [], false); else enqueue();
    return entry;
  }
  class Scheduler {
    postTask(callback) {
      const options = arguments[1];
      if (typeof callback !== 'function') throw new TypeError("Failed to execute 'postTask' on 'Scheduler': parameter 1 is not of type 'Function'.");
      const o = options || {};
      const priority = o.priority === undefined ? 'user-visible' : String(o.priority);
      if (!(priority in RANK)) throw new TypeError(`Failed to execute 'postTask' on 'Scheduler': Failed to read the 'priority' property from 'SchedulerPostTaskOptions': The provided value '${priority}' is not a valid enum value of type TaskPriority.`);
      const signal = o.signal;
      return new Promise((resolve, reject) => {
        if (signal && signal.aborted) { reject(signal.reason); return; }
        const entry = schedule(RANK[priority], RANK[priority], () => {
          try { resolve(callback()); } catch (e) { reject(e); }
        }, Math.max(0, Number(o.delay) || 0));
        if (signal && typeof signal.addEventListener === 'function') {
          signal.addEventListener('abort', () => {
            if (entry.dead) return;
            entry.dead = true;
            const i = schedQueue.indexOf(entry);
            if (i >= 0) schedQueue.splice(i, 1);
            reject(signal.reason);
          });
        }
      });
    }
    yield() {
      const base = schedRank === null ? RANK['user-visible'] : schedRank;
      return new Promise((resolve) => { schedule(base - 1, base, resolve, 0); });
    }
  }
  Object.defineProperty(Scheduler.prototype, Symbol.toStringTag, { value: 'Scheduler', configurable: true });
  const reportErrorImpl = reportError;
  const external = Object.create({ AddSearchProvider() {}, IsSearchProviderInstalled() {} }, { [Symbol.toStringTag]: { value: 'External' } });
  const small = {
    Window, BarProp, VisualViewport, Scheduler,
    isSecureContext: secure,
    // An opaque origin serializes as "null" (file: URLs are opaque in Chrome,
    // although location.origin says "file://").
    origin: location.protocol === 'file:' || !location.origin ? 'null' : location.origin,
    crossOriginIsolated: false, originAgentCluster: false,
    reportError: function reportError(e) {
      if (arguments.length === 0) throw new TypeError(`Failed to execute 'reportError' on '${isWorker ? 'DedicatedWorkerGlobalScope' : 'Window'}': 1 argument required, but only 0 present.`);
      reportErrorImpl(e);
    },
    closed: false, opener: null, status: '',
    locationbar: bar(), menubar: bar(), personalbar: bar(), scrollbars: bar(), statusbar: bar(), toolbar: bar(),
    screenLeft: g.screenX, screenTop: g.screenY,
    moveTo(x, y) {}, moveBy(x, y) {}, resizeTo(width, height) {}, resizeBy(x, y) {},
    captureEvents() {}, releaseEvents() {}, stop() {}, find() { return false; },
    close() { H('log', 'warn', 'Scripts may close only the windows that were opened by them.'); },
    clientInformation: navigator, webkitURL: URL,
    webkitRequestAnimationFrame: function webkitRequestAnimationFrame(callback) { return g.requestAnimationFrame(callback); },
    webkitCancelAnimationFrame: function webkitCancelAnimationFrame(handle) { return g.cancelAnimationFrame(handle); },
    visualViewport, scheduler: new Scheduler(), external,
  };
  for (const [k, v] of Object.entries(small)) {
    Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: !/^[A-Z]/.test(k) });
  }
  Object.defineProperty(g, 'constructor', { value: Window, writable: true, configurable: true, enumerable: false });
  // `length` (the number of child frames) and `event` are live.
  const replaceable = (k, get) => Object.defineProperty(g, k, {
    get, set(v) { Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: true }); }, configurable: true, enumerable: true,
  });
  replaceable('length', () => (isWorker ? 0 : document.querySelectorAll('iframe, frame').length));
  replaceable('event', () => currentEvent);

  // A dedicated worker's global scope (HTML §10.2.1.3): the window's
  // document, frames and UI are gone; postMessage() goes to the owner.
  if (isWorker) {
    const gone = ['window', 'document', 'parent', 'top', 'frames', 'frameElement', 'history', 'localStorage', 'sessionStorage',
      'alert', 'confirm', 'prompt', 'open', 'print', 'focus', 'blur', 'getComputedStyle', 'matchMedia', 'getSelection', 'CSS',
      'innerWidth', 'innerHeight', 'outerWidth', 'outerHeight', 'devicePixelRatio', 'scrollX', 'scrollY', 'pageXOffset', 'pageYOffset',
      'screenX', 'screenY', 'screen', 'scrollTo', 'scroll', 'scrollBy', 'Image', 'Node', 'Element', 'Text', 'Comment', 'CharacterData',
      'DocumentFragment', 'DocumentType', 'Document', 'HTMLDocument', 'DOMTokenList', 'UIEvent', 'MouseEvent', 'PointerEvent',
      'KeyboardEvent', 'InputEvent', 'FocusEvent', 'Range', 'Selection', 'MutationObserver', 'WebKitMutationObserver', 'MutationRecord',
      'Storage', 'MimeType', 'Plugin', 'PluginArray', 'MimeTypeArray', 'requestIdleCallback', 'cancelIdleCallback',
      'Window', 'BarProp', 'VisualViewport', 'constructor', 'originAgentCluster', 'closed', 'opener', 'status', 'length', 'event',
      'locationbar', 'menubar', 'personalbar', 'scrollbars', 'statusbar', 'toolbar', 'screenLeft', 'screenTop', 'moveTo', 'moveBy',
      'resizeTo', 'resizeBy', 'captureEvents', 'releaseEvents', 'stop', 'find', 'close', 'clientInformation', 'webkitURL',
      'webkitRequestAnimationFrame', 'webkitCancelAnimationFrame', 'visualViewport', 'external', 'CanvasRenderingContext2D', 'Audio', 'MediaError', 'TimeRanges',
      'CSSRule', 'CSSStyleRule', 'CSSGroupingRule', 'CSSConditionRule', 'CSSMediaRule', 'CSSSupportsRule', 'CSSImportRule', 'CSSFontFaceRule',
      'CSSPageRule', 'CSSKeyframesRule', 'CSSKeyframeRule', 'CSSRuleList', 'CSSStyleDeclaration', 'MediaList', 'StyleSheet', 'CSSStyleSheet', 'StyleSheetList'];
    for (const k of Object.getOwnPropertyNames(g)) {
      if (gone.includes(k) || /^(HTML|SVG)\w*Element$/.test(k) || (k.startsWith('on') && handlerNames.includes(k.slice(2)) && k !== 'onerror')) delete g[k];
    }
    for (const k of ['onhashchange', 'onpopstate', 'onpageshow', 'onpagehide', 'onbeforeunload', 'onunload', 'onstorage', 'onafterprint', 'onbeforeprint']) delete g[k];
    function WorkerGlobalScope() { throw new TypeError('Illegal constructor'); }
    function DedicatedWorkerGlobalScope() { throw new TypeError('Illegal constructor'); }
    Object.setPrototypeOf(DedicatedWorkerGlobalScope.prototype, WorkerGlobalScope.prototype);
    for (const C of [WorkerGlobalScope, DedicatedWorkerGlobalScope]) Object.defineProperty(C, Symbol.hasInstance, { value: (o) => o === g });
    const scope = {
      self: g, globalThis: g, name: H('workerName'), WorkerGlobalScope, DedicatedWorkerGlobalScope,
      postMessage(data, transfer) {
        const msg = encodeMessage(data, transfer);
        if (!workerClosed) H('ownerPost', msg);
      },
      close() {
        workerClosed = true;
        timers.clear();
        H('workerClose');
      },
      importScripts(...urls) {
        for (const s of urls) {
          const u = new URL(String(s), location.href);
          const text = scriptText(u) ?? H('importScript', u.href);
          if (text === null) throw domError('NetworkError', `Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at '${u.href}' failed to load.`);
          (0, eval)(text);
        }
      },
    };
    for (const [k, v] of Object.entries(scope)) Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: k !== 'globalThis' });
  }

  // Hooks for the host's script runner (non-enumerable).
  const hooks = {
    __runNextTimer: runNextTimer,
    __fire(type) {
      if (isWorker) return; // a worker has no document to load
      if (type === 'DOMContentLoaded') {
        document.readyState = 'interactive';
        document.dispatchEvent(new Event('readystatechange'));
        document.dispatchEvent(new Event('DOMContentLoaded', { bubbles: true }));
      } else if (type === 'load') {
        // The parser's stylesheets have loaded before the window has.
        startLinkLoads(document, true);
        document.readyState = 'complete';
        document.dispatchEvent(new Event('readystatechange'));
        ET.dispatchEvent.call(g, new Event('load'));
        g.dispatchEvent(new Event('pageshow'));
      }
    },
    __vnow: () => vnow,
    // When the next timer is due (virtual ms), or null.
    __nextDue() {
      let d = null;
      for (const t of timers.values()) if (d === null || t.due < d) d = t.due;
      return d;
    },
    // Trusted user input from the embedder (UI Events §3–5). Returns
    // whether the default action should happen.
    __user(kind, id, init) {
      const t = id === null ? (active || document.body) : wrap(id);
      if (!t) return true;
      if (kind === 'click' || kind === 'key' || kind === 'keydown') stickyActivation = true;
      init = Object.assign({ bubbles: true, cancelable: true, view: g }, init);
      const fire = (cls, type, extra) => {
        const e = new cls(type, Object.assign({}, init, extra));
        e.isTrusted = true;
        return t.dispatchEvent(e);
      };
      switch (kind) {
        case 'click': {
          fire(PointerEvent, 'pointerdown', { buttons: 1 });
          const down = fire(MouseEvent, 'mousedown', { buttons: 1, detail: 1 });
          if (down) {
            // Focus moves to the clicked focusable element, else to none.
            let f = t;
            while (f && !(f instanceof Element && isFocusable(f))) f = f.parentNode;
            moveFocus(f || null);
          }
          fire(PointerEvent, 'pointerup', {});
          fire(MouseEvent, 'mouseup', { detail: 1 });
          return fire(PointerEvent, 'click', { detail: 1 }) && down;
        }
        case 'keydown': {
          const ok = fire(KeyboardEvent, 'keydown', {});
          const printable = init.key.length === 1 || init.key === 'Enter';
          return printable && ok ? fire(KeyboardEvent, 'keypress', {}) : ok;
        }
        case 'keyup':
          return fire(KeyboardEvent, 'keyup', {});
        case 'focus':
          moveFocus(t);
          return true;
        case 'input':
          return fire(InputEvent, 'input', { cancelable: false });
        case 'change':
          return fire(Event, 'change', { cancelable: false });
        default:
          return true;
      }
    },
    // A message from another window (see remoteWindow).
    __message(json, origin, kind, id) {
      let m;
      try { m = decodeMessage(json); } catch (e) { return; }
      if (workerClosed) return;
      const source = kind === 'owner' ? null : kind === 'parent' ? parentWindow : remoteWindow(kind, id);
      ET.dispatchEvent.call(g, new MessageEvent('message', { data: m.data, origin, source, ports: m.ports }));
    },
    // From a worker this context started.
    __workerMessage(id, json) {
      const w = workers.get(id);
      if (!w) return;
      let m;
      try { m = decodeMessage(json); } catch (e) { return; }
      ET.dispatchEvent.call(w, new MessageEvent('message', { data: m.data, ports: m.ports }));
    },
    __workerError(id, msg) {
      const w = workers.get(id);
      if (w) ET.dispatchEvent.call(w, new ErrorEvent('error', { message: msg, cancelable: true }));
    },
    // For a port whose other end is in another context.
    __portMessage(ch, end, json) {
      const p = remotePorts.get(ch + ':' + end);
      if (!p || p.__closed) { H('msgTrace', `port ${ch}:${end} message dropped: ${p ? 'port closed' : 'no such port here'}`); return; }
      let m;
      try { m = decodeMessage(json); } catch (e) { H('msgTrace', `port ${ch}:${end} message undecodable: ${e}`); return; }
      const n = (p.__l && p.__l.message ? p.__l.message.length : 0) + (p.__onmessage ? 1 : 0);
      H('msgTrace', `port ${ch}:${end} message to ${n} listener(s)${p.__started ? '' : ', port not started (queued)'}`);
      p.__queue.push([m.data, m.ports]);
      p.__flush();
    },
    // Fires `load` / `error` on a script element after it ran or failed.
    __scriptDone(id, ok) { wrap(id).dispatchEvent(new Event(ok ? 'load' : 'error')); },
  };
  for (const [k, v] of Object.entries(hooks)) Object.defineProperty(g, k, { value: v });
})(globalThis);
