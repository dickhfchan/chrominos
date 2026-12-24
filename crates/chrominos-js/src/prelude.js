// Chrominos DOM bindings, written in JavaScript on top of the single host
// function `__host(op, ...args)` (ADR-0010). Nodes are numeric ids on the
// host side; this file gives them identity-stable wrapper objects.
//
// Scope (milestone 1, see SRS FR-JS-*): Node/Element/Document basics,
// classList, style, dataset, events (no capture phase), virtual-time timers.
(function (g) {
  'use strict';
  // Internal state on platform objects, under symbols so that script sees
  // no names of ours (the registry's: frames' windows share them).
  const [
    $$a, $$abort, $$active, $$attr, $$body, $$buffers, $$build, $$bytes, $$cb, $$check, $$children, $$closed, $$code, $$consume, $$ctx, $$d,
    $$dec, $$delegatesFocus, $$deliver, $$duration, $$el, $$event, $$eventParent, $$ec, $$eo, $$finish, $$flush, $$gen, $$get, $$h, $$hasBody, $$head,
    $$headers, $$hi, $$hiOpen, $$host, $$hostname, $$href, $$id, $$is, $$items, $$legacy, $$list, $$lo, $$loOpen, $$loaded, $$margin, $$mode,
    $$msg, $$net, $$new, $$nodes, $$offset, $$old, $$onmessage, $$open, $$order, $$origin, $$other, $$p, $$parse, $$popoverOpen, $$port,
    $$queue, $$r, $$ranges, $$raw, $$read, $$records, $$redirected, $$remote, $$reparse, $$req, $$rule, $$rules, $$run, $$runs, $$s, $$sc, $$so, $$search,
    $$sel, $$set, $$setSearch, $$siblings, $$slotAssignment, $$source, $$sp, $$started, $$state, $$states, $$step, $$stream, $$supported,
    $$targets, $$text, $$total, $$ts, $$type, $$update, $$updating, $$url, $$used, $$video, $$weak, $$windowEnd, $$windowStart,
  ] = (
    'a abort active attr body buffers build bytes cb check children closed code consume ctx d dec delegatesFocus deliver duration el'
    + ' event eventParent ec eo finish flush gen get h hasBody head headers hi hiOpen host hostname href id is items legacy list lo loOpen'
    + ' loaded margin mode msg net new nodes offset old onmessage open order origin other p parse popoverOpen port queue r ranges raw read'
    + ' records redirected remote reparse req rule rules run runs s sc so search sel set setSearch siblings slotAssignment source sp started'
    + ' state states step stream supported targets text total ts type update updating url used video weak windowEnd windowStart'
  ).split(' ').map((k) => Symbol.for('chrominos.' + k));
  // Internal methods of the interfaces: taken off the prototypes once the
  // realm is set up (`hideMethods`), so that a page listing a prototype's
  // symbols finds what Chrome has, and called through `hm`.
  let HM = new WeakMap(); // prototype → { symbol: function }; one for a page's realms (ADR-0070), set below
  const HIDDEN = [$$abort, $$d, $$rules, $$get, $$set, $$read, $$eventParent, $$check, $$open, $$flush, $$order, $$step, $$queue, $$consume, $$run, $$list, $$children, $$siblings, $$build, $$reparse, $$setSearch, $$parse, $$update, $$deliver, $$event, $$finish, $$head, $$state];
  function hm(o, sym) {
    for (let p = Object.getPrototypeOf(o); p; p = Object.getPrototypeOf(p)) {
      const m = HM.get(p);
      if (m && m[sym]) return m[sym];
    }
    return o[sym];
  }
  const hostCall = g.__host;
  delete g.__host;
  const engineNames = new Set(Reflect.ownKeys(g)); // ECMAScript's globals, defined by the engine
  // The realms of this window's same-origin frames (ADR-0070), see `startRealm`.
  const childRealms = new Set();
  const startEval = g.eval; // the realm's own, before any page script
  // Changes to anything layout depends on, counted: observers recompute
  // only after one (or now and then, for changes the embedder made).
  let layoutGeneration = 0;
  const mutatingOps = new Set(['sheetOverride', 'setOptionSelected', 'selectOnly', 'resetSelect', 'docWrite', 'docWriteResume', 'docOpen', 'docClose', 'realmPump', 'insert', 'remove', 'setAttr', 'removeAttr', 'setTextContent', 'setInnerHTML', 'touch', 'attachShadow', 'ceDefined', 'adoptSheets', 'popover', 'scrollSet']);
  const H = (op, ...args) => {
    if (!mutatingOps.has(op)) return hostCall(op, ...args);
    layoutGeneration++;
    const result = hostCall(op, ...args);
    if (op === 'insert') {
      if (hostCall('inlineReady')) runInsertedScripts();
      if (joined) runRealmPending();
    }
    // Frames taken out of the document close their windows (ADR-0070).
    if (childRealms.size && (op === 'remove' || op === 'insert' || op === 'setInnerHTML' || op === 'setTextContent')) closeRemovedRealms();
    return result;
  };
  // The browser's own pages (chrominos://, as chrome.send is for
  // chrome:// WebUI) reach the browser through chrominos.send.
  if (H('webui')) {
    Object.defineProperty(g, 'chrominos', {
      value: Object.freeze({ send: (name, args) => JSON.parse(H('webui', String(name), JSON.stringify(args ?? {})) ?? 'null') }),
    });
  }
  // CSS transitions (CSS Transitions 1 §6): the host reports those a style
  // pass started; each gets `transitionrun`, `transitionstart` once its
  // delay has passed and `transitionend` at its end, or `transitioncancel`
  // if the same property of the element starts another one first.
  const transitions = new Map();
  // An easing function's output for input `x` in [0, 1] (CSS Easing 1).
  function eased(text, x) {
    const m = /^(cubic-bezier|steps)\((.*)\)$/.exec(text);
    let c = { ease: [0.25, 0.1, 0.25, 1], 'ease-in': [0.42, 0, 1, 1], 'ease-out': [0, 0, 0.58, 1], 'ease-in-out': [0.42, 0, 0.58, 1] }[text];
    if (m && m[1] === 'steps') {
      const [n, pos] = m[2].split(',').map((p) => p.trim());
      return Math.min((Math.floor(x * n) + (pos === 'start' ? 1 : 0)) / n, 1);
    }
    if (m) c = m[2].split(',').map(Number);
    if (!c) return x;
    // Solve the curve's x(t) = x by bisection, then take y(t).
    const at = (a, b, t) => 3 * a * t * (1 - t) * (1 - t) + 3 * b * t * t * (1 - t) + t * t * t;
    let lo = 0, hi = 1;
    for (let i = 0; i < 40; i++) { const mid = (lo + hi) / 2; if (at(c[0], c[2], mid) < x) lo = mid; else hi = mid; }
    return at(c[1], c[3], (lo + hi) / 2);
  }
  const runTransitions = () => {
    for (const [id, property, time, wait, easing, from, to] of hostCall('takeTransitions')) {
      let duration = time, delay = wait;
      const el = wrap(id);
      const key = id + ' ' + property;
      const before = transitions.get(key);
      let reversing = 1;
      if (before) {
        // Back to where the running one began: shortened by how far that
        // one had got (§3.1 "faster reversing of interrupted transitions").
        if (before.from === to) {
          const x = before.duration > 0 ? Math.min(Math.max(((vnow - before.began) / 1000 - before.delay) / before.duration, 0), 1) : 1;
          reversing = Math.min(Math.abs(eased(before.easing, x) * before.reversing + (1 - before.reversing)), 1);
          duration *= reversing;
          if (delay < 0) delay *= reversing;
        }
        before.cancel();
      }
      const began = vnow;
      const fire = (type, elapsedTime) => el.dispatchEvent(new TransitionEvent(type, { bubbles: true, cancelable: true, propertyName: property, elapsedTime, pseudoElement: '' }));
      const startAt = Math.max(delay, 0) * 1000;
      const endAt = Math.max(delay + duration, 0) * 1000;
      const skipped = Math.min(Math.max(-delay, 0), duration);
      const pending = [];
      transitions.set(key, { from, to, began, duration, delay, easing, reversing, cancel() {
        pending.forEach((t) => timers.delete(t));
        transitions.delete(key);
        fire('transitioncancel', Math.min(Math.max((vnow - began) / 1000 - delay, 0), duration));
      } });
      fire('transitionrun', skipped);
      const start = () => fire('transitionstart', skipped);
      if (startAt > 0) pending.push(addTimer(start, startAt, [], false)); else start();
      pending.push(addTimer(() => { transitions.delete(key); fire('transitionend', duration); }, endAt, [], false));
    }
  };
  // An inline classic script put into the document by script runs before
  // the insertion returns (HTML §4.12.1.1), as global code, with
  // `document.currentScript` pointing at it; what it throws is reported
  // like any uncaught error.
  function runInsertedScripts() {
    for (const [id, text] of hostCall('takeInline')) {
      // A script inserted into a same-origin frame's document runs in
      // that frame's window (ADR-0070).
      if (world && world.realms.size > 1) {
        const k = hostCall('realmOf', id);
        const r = k !== null && k !== realmKey ? world.realms.get(k) : null;
        if (r) { r.runInline(id, text); continue; }
      }
      runInline(id, text);
    }
  }
  function runInline(id, text) {
    const previous = hostCall('setCurrentScript', id);
    try { (0, eval)(text); } catch (e) { reportError(e); } finally { hostCall('setCurrentScript', previous); }
  }
  // In a frame realm (ADR-0070): external classic scripts inserted into
  // its document are fetched and run in it as tasks, then fire `load` or
  // `error` at their element.
  function runRealmPending() {
    for (const [id, url] of hostCall('takeRealmPending')) {
      addTimer(() => {
        const el = wrap(id);
        const text = url === null ? null : hostCall('importScript', url);
        if (text === null) { firePlatformEvent(el, 'error'); return; }
        const previous = hostCall('setCurrentScript', id);
        try { realmRunReporting(text, url, 0, 0); } finally { hostCall('setCurrentScript', previous); }
        firePlatformEvent(el, 'load');
      }, 0, [], false);
    }
  }
  // V8 only: calls that catch what they throw with the place of the
  // `throw` (`callReporting`), and stacks without the prelude's frames.
  const callCatching = g.__callCatching;
  delete g.__callCatching;
  const setStackFormatter = g.__setStackFormatter;
  delete g.__setStackFormatter;
  const withIncumbent = g.__withIncumbent;
  delete g.__withIncumbent;
  if (setStackFormatter) {
    const ErrorCtor = Error;
    const errorText = (e) => {
      let name = e.name;
      name = name === undefined ? 'Error' : String(name);
      let msg = e.message;
      msg = msg === undefined ? '' : String(msg);
      return name === '' ? msg : msg === '' ? name : name + ': ' + msg;
    };
    // Code of Chrominos's own (the prelude, the embedder's hooks) has no
    // frames in a stack, as Blink's bindings are native code: frames of
    // code an `eval` of ours ran (a page's inline script) are the page's.
    const ours = (site) => {
      try {
        if (site.isEval()) return false;
        const f = site.getFileName();
        return typeof f === 'string' && f.startsWith('chrominos:');
      } catch (e) { return false; }
    };
    setStackFormatter((error, sites) => {
      const visible = [];
      for (let i = 0; i < sites.length; i++) if (!ours(sites[i])) visible.push(sites[i]);
      // V8's stack trace API (a page's `Error.prepareStackTrace`).
      const user = ErrorCtor.prepareStackTrace;
      if (typeof user === 'function') return user.call(ErrorCtor, error, visible);
      let text;
      try { text = errorText(error); } catch (e) { text = '<error>'; }
      for (const site of visible) text += '\n    at ' + site;
      return text;
    }, (e, file, line, column) => reportError(e, { file, line, column }));
  }
  // Calls `fn` as `self` with `args`; what it throws goes to
  // `onThrow(error, place)`, `place` being where it was thrown
  // ({file, line, column}) when the engine says.
  const caughtBox = { threw: false, error: undefined, file: undefined, line: 0, column: 0 };
  function callReporting(fn, self, args, onThrow) {
    if (!callCatching) {
      try { return fn.apply(self, args); } catch (e) { onThrow(e, null); return undefined; }
    }
    caughtBox.threw = false;
    caughtBox.file = undefined;
    caughtBox.line = 0;
    const v = callCatching(fn, self, args, caughtBox);
    if (!caughtBox.threw) return v;
    const e = caughtBox.error;
    const place = caughtBox.line ? { file: caughtBox.file, line: caughtBox.line, column: caughtBox.column } : null;
    caughtBox.threw = false;
    caughtBox.error = undefined;
    onThrow(e, place);
    return undefined;
  }
  // `realmRun`, what the script throws reported as uncaught where it was
  // thrown.
  function realmRunReporting(text, url, line, column) {
    caughtBox.threw = false;
    caughtBox.file = undefined;
    caughtBox.line = 0;
    realmRun(g, text, url, line, column, caughtBox);
    if (!caughtBox.threw) return;
    const e = caughtBox.error;
    const place = caughtBox.line ? { file: caughtBox.file, line: caughtBox.line, column: caughtBox.column } : null;
    caughtBox.threw = false;
    caughtBox.error = undefined;
    reportError(e, place);
  }
  const markHTMLDDA = g.__markHTMLDDA;
  delete g.__markHTMLDDA;
  const newHTMLDDA = g.__newHTMLDDA;
  delete g.__newHTMLDDA;
  const newRealm = g.__newRealm;
  delete g.__newRealm;
  // Whether same-origin frames' documents are reachable (ADR-0070).
  const frameAccess = H('frameAccess') === true;
  const realmRun = g.__realmRun; // V8 only: a classic script in a realm
  delete g.__realmRun;
  // Same-origin frames' windows (ADR-0070, V8 only): a realm of the
  // page's runtime each, booted with this prelude (`bootRealm`) and bound
  // to the frame's document. `joined` is set in such a realm: its key in
  // the host, its parent window and its <iframe>; `world` is what the
  // realms of a page share (one wrapper per node, the realms by key, the
  // platform functions' native names).
  const bootRealm = g.__bootRealm;
  delete g.__bootRealm;
  const incumbentNative = g.__incumbent;
  delete g.__incumbent;
  const realmCall = g.__realmCall;
  delete g.__realmCall;
  const realmModule = g.__realmModule; // V8 only: a module script in a realm
  delete g.__realmModule;
  const dropRealm = g.__dropRealm;
  delete g.__dropRealm;
  const joined = g.__world || null;
  delete g.__world;
  const realmKey = joined ? joined.key : 0;
  const world = joined ? joined.world : bootRealm && frameAccess && realmRun ? { cache: null, realms: new Map(), natives: new WeakMap(), top: g, ran: new Set(), focus: new Map(), focused: g } : null;
  if (world) HM = world.HM || (world.HM = HM); // an object of another window's is called through its own prototypes
  // The window whose script is running (`postMessage`'s `source`).
  const incumbent = () => { const w = incumbentNative ? incumbentNative() : g; return w && world && [...world.realms.values()].some((r) => r.g === w) ? w : g; };
  const newNamedProperties = g.__newNamedProperties; // V8 only (ADR-0063)
  delete g.__newNamedProperties;
  const setHooks = g.__setHooks; // V8 only: the embedder's hooks, hidden
  delete g.__setHooks;
  const lazyProperty = g.__lazyProperty; // V8 only: a data property made when first read
  delete g.__lazyProperty;
  // With V8 the window is an instance of a native class (`window_class`).
  const Window = setHooks && Object.getPrototypeOf(g).constructor.name === 'Window' ? Object.getPrototypeOf(g).constructor : function Window() { throw new TypeError('Illegal constructor'); };
  // Platform APIs return native promises even after a page replaces the
  // global `Promise` (core-js does); `then` is captured too, since
  // polyfills may patch the native prototype.
  const Promise = g.Promise;
  const nativeThen = Promise.prototype.then;
  // Script elements made by script (HTML §4.12.1: "force async", set when
  // the element is created other than by the parser; `async = …` clears
  // it).
  const forceAsync = new WeakSet();
  const resolvedPromise = Promise.resolve();

  // ---- wrappers -----------------------------------------------------------
  const cache = (world && world.cache) || new Map();
  if (world && !world.cache) world.cache = cache;
  // Custom element definitions by name and by constructor; an element's
  // custom element state is kept under `CE` (see "custom elements").
  const ceDefs = new Map();
  const ceByCtor = new Map();
  const CE = Symbol('customElement');
  const CE_ALREADY = Symbol('alreadyConstructed');
  let shadowSlots = false; // set once a shadow root exists
  // A node's wrapper, and what script stored on it, lives as long as
  // script can reach the node (as in Chrome, whose DOM nodes are
  // collected). The host's nodes are never freed, so the cache decides.
  // Connected nodes' wrappers are held. A detached tree is let go from
  // the top: its topmost wrapped node becomes a WeakRef while the rest
  // stay held; at the next sweep, a top still alive is held by script
  // (and so its subtree stays), and a top gone takes its subtree's
  // wrappers to WeakRefs at once (each then lives only if held itself).
  // Without this, every node a React page ever discarded stayed alive
  // with the fibers it carries.
  const SWEEP_EVERY = 20000;
  let wrappedSinceSweep = 0, sweepQueued = false;
  function sweepWrappers() {
    sweepQueued = false;
    wrappedSinceSweep = 0;
    const ids = [], held = [], dead = [];
    for (const [id, e] of cache) {
      ids.push(id);
      if (e instanceof WeakRef) (e.deref() === undefined ? dead : held).push(id);
    }
    const states = H('wrapperStates', ids, held, dead, ids);
    if (!Array.isArray(states)) return;
    for (let i = 0; i < ids.length; i++) {
      const id = ids[i], m = states[i], e = cache.get(id);
      const weak = e instanceof WeakRef, w = weak ? e.deref() : e;
      if (w === undefined) {
        cache.delete(id);
        // The node is gone for script: so are the registrations on it.
        const regs = moShared.byNode.get(id);
        if (regs) { moShared.count -= regs.length; moShared.byNode.delete(id); }
        continue;
      }
      if (m & 3) { if (weak) cache.set(id, w); continue; } // connected, or under a held node
      if (weak) continue;
      // Detached and held only here: let go if it is the top of its tree,
      // or its top was not held and has gone.
      if (!(m & 8) || (m & 4)) cache.set(id, new WeakRef(w));
    }
  }
  function cached(id) {
    const e = cache.get(id);
    return e instanceof WeakRef ? e.deref() : e;
  }
  function wrap(id) {
    if (id === null || id === undefined) return null;
    const w = cached(id);
    if (w) return w;
    // A node of another realm's document gets that realm's wrapper
    // (its interfaces are that window's, as in Chrome).
    if (world && world.realms.size > 1) {
      const k = H('realmOf', id);
      if (k !== null && k !== realmKey) {
        const r = world.realms.get(k);
        if (r) return r.make(id);
      }
    }
    return makeWrapper(id);
  }
  // SVG's element names (SVG 2 §4), whose elements are SVG's inside an
  // `<svg>`. `script` and `style` stay HTML's: they work alike here.
  const SVG_NAMES = new Set(('a animate animateMotion animateTransform circle clipPath defs desc ellipse feBlend feColorMatrix feComponentTransfer '
    + 'feComposite feConvolveMatrix feDiffuseLighting feDisplacementMap feDistantLight feDropShadow feFlood feFuncA feFuncB feFuncG feFuncR '
    + 'feGaussianBlur feImage feMerge feMergeNode feMorphology feOffset fePointLight feSpecularLighting feSpotLight feTile feTurbulence filter '
    + 'foreignObject g image line linearGradient marker mask metadata mpath path pattern polygon polyline radialGradient rect set stop switch symbol '
    + 'text textPath title tspan use view').split(' '));
  function makeWrapper(id) {
    let w = cached(id);
    if (w) return w;
    const t = H('type', id);
    if (t === 1) {
      const name = H('name', id);
      const svg = SVG_NAMES.has(name) && H('isSvg', id);
      w = new (svg ? svgClasses[name] || SVGElement : elementClasses[name] || HTMLElement)(id);
      if (name === 'select') w = selectProxy(w); else if (name === 'form') w = formProxy(w);
    }
    else if (t === 3) w = new Text(id);
    else if (t === 8) w = new Comment(id);
    else if (t === 11) w = H('shadowHost', id) !== null ? new ShadowRoot(id) : new DocumentFragment(id);
    else if (t === 9) w = new HTMLDocument(id);
    else if (t === 10) w = new DocumentType(id);
    else w = new Node(id);
    remember(id, w);
    return w;
  }
  function remember(id, w) {
    cache.set(id, w);
    if (++wrappedSinceSweep >= SWEEP_EVERY && !sweepQueued && typeof WeakRef === 'function') {
      sweepQueued = true;
      Promise.resolve().then(sweepWrappers);
    }
  }
  const list = (ids) => {
    const a = (ids || []).map(wrap);
    a.item = (i) => a[i] || null;
    return a;
  };
  // ---- Collections (DOM §4.2.10): NodeList and HTMLCollection ------------
  // Live collections recompute their members only after the DOM changed:
  // every change script makes bumps `layoutGeneration`, and `collectionEpoch`
  // moves on after the current task's microtasks, since the embedder may
  // change the document between tasks.
  let collectionEpoch = 0, epochQueued = false;
  const epochNow = () => {
    if (!epochQueued) { epochQueued = true; Promise.resolve().then(() => { epochQueued = false; collectionEpoch++; }); }
    return collectionEpoch;
  };
  // `compute` cached until the DOM changes.
  function liveItems(compute) {
    let gen = -1, ep = -1, items = null;
    return () => {
      if (items === null || gen !== layoutGeneration || ep !== collectionEpoch) {
        items = compute();
        gen = layoutGeneration;
        ep = epochNow();
      }
      return items;
    };
  }
  // An array index property name's value (Web IDL "is an array index"), or -1.
  const arrayIndex = (p) => {
    if (typeof p !== 'string' || p.length === 0 || p.length > 10) return -1;
    const c = p.charCodeAt(0);
    if (c < 48 || c > 57 || (c === 48 && p.length > 1)) return -1;
    const n = Number(p);
    return Number.isInteger(n) && n < 4294967295 && String(n) === p ? n : -1;
  };
  const NEW_COLLECTION = Symbol('collection');
  const collections = new WeakMap(); // the proxy → { items, named }
  const collectionOf = (c) => {
    const st = collections.get(c);
    if (!st) throw new TypeError('Illegal invocation');
    return st;
  };
  // The names an HTMLCollection supports (DOM §4.2.10.2): ids, then the
  // names of HTML elements, in tree order, without repeats.
  function supportedNames(items) {
    const out = [];
    for (const e of items) {
      const id = aGet(e, 'id');
      if (id && !out.includes(id)) out.push(id);
      const n = e.namespaceURI === 'http://www.w3.org/1999/xhtml' ? aGet(e, 'name') : null;
      if (n && !out.includes(n)) out.push(n);
    }
    return out;
  }
  function namedIn(items, name) {
    if (name === '') return null;
    return items.find((e) => aGet(e, 'id') === name) || items.find((e) => e.namespaceURI === 'http://www.w3.org/1999/xhtml' && aGet(e, 'name') === name) || null;
  }
  // A legacy platform object (Web IDL §3.9) over `st.items()`: indices,
  // and named properties if `st.named` (unenumerable, hidden by anything
  // on the prototype chain).
  function collectionProxy(proto, st) {
    const target = Object.create(proto);
    const named = (t, p) => (st.named && typeof p === 'string' && !(p in t) ? st.named(p) : null);
    const proxy = new Proxy(target, {
      get(t, p, r) {
        const i = arrayIndex(p);
        if (i >= 0) return st.items()[i];
        const v = named(t, p);
        return v === null ? Reflect.get(t, p, r) : v;
      },
      has(t, p) {
        const i = arrayIndex(p);
        if (i >= 0) return i < st.items().length;
        return named(t, p) !== null || Reflect.has(t, p);
      },
      getOwnPropertyDescriptor(t, p) {
        const i = arrayIndex(p);
        if (i >= 0) { const v = st.items()[i]; return v ? { value: v, writable: false, enumerable: true, configurable: true } : undefined; }
        const v = named(t, p);
        return v === null ? Reflect.getOwnPropertyDescriptor(t, p) : { value: v, writable: false, enumerable: !!st.enumNamed, configurable: true };
      },
      ownKeys(t) {
        const keys = st.items().map((_, i) => String(i));
        if (st.named) for (const n of st.names()) if (!keys.includes(n)) keys.push(n);
        return keys.concat(Reflect.ownKeys(t));
      },
      set(t, p, v, r) {
        const i = arrayIndex(p);
        if (i >= 0) { if (!st.setIndex) return false; st.setIndex(i, v); return true; }
        if (named(t, p) !== null) return false;
        return Reflect.set(t, p, v, r);
      },
      defineProperty(t, p, d) {
        if (arrayIndex(p) >= 0) return false;
        if (named(t, p) !== null) return false;
        return Reflect.defineProperty(t, p, d);
      },
      deleteProperty(t, p) {
        const i = arrayIndex(p);
        if (i >= 0) return i >= st.items().length;
        if (named(t, p) !== null) return false;
        return Reflect.deleteProperty(t, p);
      },
      preventExtensions() { return false; },
    });
    collections.set(proxy, st);
    return proxy;
  }
  class NodeList {
    constructor(k) { if (k !== NEW_COLLECTION) throw new TypeError('Illegal constructor'); }
    get length() { return collectionOf(this).items().length; }
    item(i) { return collectionOf(this).items()[i >>> 0] || null; }
  }
  for (const k of ['forEach', 'entries', 'keys', 'values']) {
    Object.defineProperty(NodeList.prototype, k, { value: Array.prototype[k], writable: true, enumerable: true, configurable: true });
  }
  Object.defineProperty(NodeList.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });
  class RadioNodeList extends NodeList {
    // HTML §2.6.2.4: the checked radio button's value.
    get value() {
      const r = collectionOf(this).items().find((e) => e.localName === 'input' && String(e.type) === 'radio' && e.checked);
      return r ? r.value : '';
    }
    set value(v) {
      v = String(v);
      const r = collectionOf(this).items().find((e) => e.localName === 'input' && String(e.type) === 'radio' && e.value === v);
      if (r) r.checked = true;
    }
  }
  class HTMLCollection {
    constructor(k) { if (k !== NEW_COLLECTION) throw new TypeError('Illegal constructor'); }
    get length() { return collectionOf(this).items().length; }
    item(i) { return collectionOf(this).items()[i >>> 0] || null; }
    namedItem(name) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'namedItem' on 'HTMLCollection': 1 argument required, but only 0 present.");
      return namedIn(collectionOf(this).items(), String(name));
    }
  }
  Object.defineProperty(HTMLCollection.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });
  class HTMLFormControlsCollection extends HTMLCollection {
    // HTML §2.6.2.3: one control, or a RadioNodeList of them all.
    namedItem(name) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'namedItem' on 'HTMLFormControlsCollection': 1 argument required, but only 0 present.");
      return collectionOf(this).named(String(name));
    }
  }
  for (const C of [NodeList, RadioNodeList, HTMLCollection, HTMLFormControlsCollection]) {
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    for (const k of Object.getOwnPropertyNames(C.prototype)) {
      if (k === 'constructor') continue;
      const d = Object.getOwnPropertyDescriptor(C.prototype, k);
      if (!d.enumerable) Object.defineProperty(C.prototype, k, Object.assign(d, { enumerable: true }));
    }
  }
  // A NodeList of `items()` (live when it recomputes), or of a fixed array.
  const nodeList = (items) => collectionProxy(NodeList.prototype, { items: typeof items === 'function' ? items : () => items });
  const htmlCollectionOf = (items) => collectionProxy(HTMLCollection.prototype, {
    items, named: (n) => namedIn(items(), n), names: () => supportedNames(items()),
  });
  // One collection per node and key, as Chrome hands out the same object
  // while it lives (`el.children === el.children`).
  const nodeCollections = new WeakMap();
  function cachedCollection(node, key, make) {
    let m = nodeCollections.get(node);
    if (!m) nodeCollections.set(node, (m = new Map()));
    let c = m.get(key);
    if (!c) m.set(key, (c = make()));
    return c;
  }
  const liveHTMLCollection = (node, key, compute) => cachedCollection(node, key, () => htmlCollectionOf(liveItems(compute)));
  const idOf = (n) => {
    if (n === null || n === undefined || typeof nid(n) !== 'number') throw new TypeError('parameter is not of type \'Node\'');
    return nid(n);
  };
  // The id of the node an interface member was called on (Web IDL §3.7.6).
  const me = (n) => {
    const i = nid(n);
    if (typeof i !== 'number') throw new TypeError('Illegal invocation');
    return i;
  };
  const toNode = (v) => (isNodeV(v) ? v : new Text(H('text', String(v))));
  // The tree as the DOM has it, never through a node's (overridable)
  // properties: built-ins must not call page code, and polyfills such as
  // ShadyDOM override childNodes/parentNode on their own nodes.
  const nType = (n) => H('type', nid(n));
  const nParent = (n) => wrap(H('parent', nid(n)));
  const nKids = (n) => list(H('children', nid(n)));
  // The root of `n`'s tree; with `composed`, through shadow roots.
  function nRoot(n, composed) {
    for (;;) {
      let p;
      while ((p = nParent(n))) n = p;
      if (composed && nType(n) === 11) {
        const h = wrap(H('shadowHost', nid(n)));
        if (h) { n = h; continue; }
      }
      return n;
    }
  }
  // The DOMException the platform throws (Web IDL §3.14.1), of this realm.
  function domError(name, msg) {
    try {
      return new DOMException(msg, name);
    } catch (x) { // while booting, before the class is defined
      const e = new Error(msg);
      e.name = name;
      return e;
    }
  }
  // ---- MutationObserver (DOM §4.3) -------------------------------------------
  // Every DOM change made through this prelude queues a record for the
  // observers registered on the node or (with `subtree`) an ancestor; the
  // records are delivered in a microtask. Free when nothing observes.
  // Observers are kept alive by what they observe, and hold what they
  // observe only weakly, as in Chrome (a node's registered observer list
  // owns its registrations): a discarded node takes its registrations
  // with it, and an observer nobody holds once its nodes are gone is
  // collected with the closure it calls.
  const mkWeak = typeof WeakRef === 'function' ? (v) => new WeakRef(v) : (v) => ({ deref: () => v });
  const observedBy = new WeakMap(); // node -> Set of observers
  function holdObserver(node, ob) {
    let set = observedBy.get(node);
    if (!set) observedBy.set(node, (set = new Set()));
    set.add(ob);
  }
  function releaseObserver(node, ob) {
    const set = node && observedBy.get(node);
    if (set) set.delete(ob);
  }
  // The registrations, by node id (-> [{ mo: WeakRef, node: WeakRef, o }]),
  // their count, and the observers with records to deliver: one set for
  // all the page's realms (ADR-0070), since a frame's nodes are changed
  // through any realm's methods and observed from any (DOM §4.3: one
  // mutation observer microtask for the agent).
  const newMoShared = () => ({ byNode: new Map(), count: 0, pending: new Set(), scheduled: false });
  const moShared = world ? (world.mo || (world.mo = newMoShared())) : newMoShared();
  class MutationRecord {
    constructor(type, target, f, old) {
      const nl = (a) => nodeList(a || []);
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
      const regs = moShared.byNode.get(nid(n));
      if (!regs) continue;
      for (const r of regs) {
        if (!self && !r.o.subtree) continue;
        const mo = r.mo.deref();
        if (!mo) continue;
        const o = r.o;
        if (type === 'childList' && !o.childList) continue;
        if (type === 'characterData' && !o.characterData) continue;
        if (type === 'attributes' && (!o.attributes || (o.attributeFilter && !o.attributeFilter.includes(f.attributeName)))) continue;
        const old = type === 'attributes' ? !!o.attributeOldValue : type === 'characterData' ? !!o.characterDataOldValue : false;
        hit.set(mo, hit.get(mo) || old);
      }
    }
    for (const [mo, old] of hit) {
      mo[$$records].push([type, target, f, old]);
      moShared.pending.add(mo);
    }
    if (hit.size && !moShared.scheduled) {
      moShared.scheduled = true;
      Promise.resolve().then(moDeliver);
    }
  }
  function moDeliver() {
    moShared.scheduled = false;
    const list = [...moShared.pending];
    moShared.pending.clear();
    for (const mo of list) {
      const raw = mo[$$records];
      mo[$$records] = [];
      // The records are objects of the callback's realm, as in Chrome.
      const recs = mutationRecordsIn(mo[$$cb], raw);
      if (recs.length) {
        callReporting(mo[$$cb], mo, [recs, mo], (e, at) => reportErrorOf(mo[$$cb], e, at));
      }
    }
  }
  // `raw` ([type, target, fields, old value]) as records of the realm
  // whose function `cb` is.
  function mutationRecordsIn(cb, raw) {
    if (world && raw.length) {
      const fp = Object.getPrototypeOf(cb);
      for (const r of world.realms.values()) if (r.functionProto === fp && r.mutationRecords) return r.mutationRecords(raw);
    }
    return raw.map((a) => new MutationRecord(...a));
  }
  const moRemoval = (parent, child) =>
    moQueue('childList', parent, { removedNodes: [child], previousSibling: child.previousSibling, nextSibling: child.nextSibling });
  // Records a replacement of `node`'s children done by `change()`.
  function moReplaceChildren(node, change) {
    if (!moShared.count) return change();
    const removed = list(H('children', nid(node)));
    const r = change();
    const added = list(H('children', nid(node)));
    if (removed.length || added.length) moQueue('childList', node, { addedNodes: added, removedNodes: removed });
    return r;
  }
  class MutationObserver {
    constructor(cb) {
      if (typeof cb !== 'function') throw new TypeError("Failed to construct 'MutationObserver': parameter 1 is not of type 'Function'.");
      this[$$cb] = cb;
      this[$$records] = [];
      this[$$weak] = mkWeak(this);
      this[$$nodes] = new Set(); // ids of the nodes observed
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
      const id = nid(node);
      let regs = moShared.byNode.get(id);
      if (!regs) moShared.byNode.set(id, (regs = []));
      const r = regs.find((x) => x.mo === this[$$weak]);
      if (r) { r.o = o; return; }
      regs.push({ mo: this[$$weak], node: mkWeak(node), o });
      if (!moShared.count) H('moWatch');
      moShared.count++;
      this[$$nodes].add(id);
      holdObserver(node, this);
    }
    disconnect() {
      for (const id of this[$$nodes]) {
        const regs = moShared.byNode.get(id);
        if (!regs) continue;
        for (let i = regs.length - 1; i >= 0; i--) {
          if (regs[i].mo !== this[$$weak]) continue;
          releaseObserver(regs[i].node.deref(), this);
          regs.splice(i, 1);
          moShared.count--;
        }
        if (!regs.length) moShared.byNode.delete(id);
      }
      this[$$nodes].clear();
      this[$$records] = [];
    }
    takeRecords() {
      const r = this[$$records];
      this[$$records] = [];
      return r.map((a) => new MutationRecord(...a));
    }
  }

  function insert(parent, child, ref) {
    let added = null;
    me(parent);
    idOf(child);
    const isFrag = nType(child) === 11;
    if (moShared.count) {
      added = isFrag ? nKids(child) : [child];
      const old = isFrag ? null : nParent(child);
      if (old) moRemoval(old, child);
    }
    const inserted = isFrag ? nKids(child) : [child];
    // Moving a connected custom element disconnects it first.
    const moved = ceDefs.size && !isFrag && nParent(child) && isDocumentV(nRoot(child, true)) ? ceWalk(child) : null;
    if (!H('insert', me(parent), idOf(child), ref ? idOf(ref) : null)) {
      throw domError('HierarchyRequestError', 'The new child element contains the parent.');
    }
    if (moved) for (const el of moved) ceCallback(el, 'disconnectedCallback', []);
    if (ceDefs.size && isDocumentV(nRoot(parent, true))) for (const n of inserted) ceConnected(n);
    slotChangeAfter(slotChangeBefore(parent, null));
    startImageLoads(inserted);
    blankFrameLoads(inserted, parent);
    if (added && added.length) {
      moQueue('childList', parent, { addedNodes: added, previousSibling: sibling(added[0], -1, false), nextSibling: sibling(added[added.length - 1], 1, false) });
    }
    startLinkLoads(isFrag ? parent : child);
    return child;
  }
  // `op`: the method a page called, for the message (Web IDL §3.14.2).
  function qsa(scope, sel, op) {
    const r = H('qsa', nid(scope), String(sel));
    if (r === null) throw domError('SyntaxError', `${op ? failed(op, scope) : ''}'${sel}' is not a valid selector.`);
    return list(r);
  }
  // "Failed to execute 'op' on 'Interface': ", as Blink's bindings say.
  function failed(op, self) {
    const t = self && self.nodeType;
    const iface = t === 9 ? 'Document' : t === 11 ? 'DocumentFragment' : t === 1 ? 'Element' : 'Node';
    return `Failed to execute '${op}' on '${iface}': `;
  }

  // ---- events (DOM §2, UI Events) ---------------------------------------------
  // An event's state lives behind a private symbol; its attributes are
  // enumerable accessors on the interface prototypes, as Web IDL places
  // them (`isTrusted` alone is the instance's own, [LegacyUnforgeable]).
  // Shared by the realms of a page (ADR-0070): an event made in one
  // window may be dispatched at another's nodes.
  const EV = world ? world.EV || (world.EV = Symbol('event')) : Symbol('event');
  const evState = (e) => {
    const s = e !== null && (typeof e === 'object' || typeof e === 'function') ? e[EV] : undefined;
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  // Read-only attributes `names` of interface `C`, kept in the state.
  function readonly(C, names) {
    for (const n of names) Object.defineProperty(C.prototype, n, { get() { return evState(this)[n]; }, enumerable: true, configurable: true });
  }
  // Web IDL operations and attributes are enumerable; class members are not.
  function idl(C) {
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    for (const k of Object.getOwnPropertyNames(C.prototype)) {
      if (k === 'constructor' || k.startsWith('__')) continue; // internals stay hidden
      const d = Object.getOwnPropertyDescriptor(C.prototype, k);
      if (!d.enumerable) Object.defineProperty(C.prototype, k, Object.assign(d, { enumerable: true }));
    }
    return C;
  }
  const needArgs = (iface, n, got) => {
    if (got < n) throw new TypeError(`Failed to construct '${iface}': ${n} argument${n > 1 ? 's' : ''} required, but only ${got} present.`);
  };
  const isTrustedGetter = Object.getOwnPropertyDescriptor({ get isTrusted() { return evState(this).trusted; } }, 'isTrusted').get;
  class Event {
    constructor(type, init) {
      needArgs(new.target === Event ? 'Event' : new.target.name, 1, arguments.length);
      init = init || {};
      Object.defineProperty(this, EV, {
        value: {
          type: String(type), bubbles: !!init.bubbles, cancelable: !!init.cancelable, composed: !!init.composed,
          target: null, currentTarget: null, eventPhase: 0, timeStamp: seen(tick()), trusted: false,
          canceled: false, stop: false, stopNow: false, passive: false, dispatching: false, path: [],
        },
      });
      Object.defineProperty(this, 'isTrusted', { get: isTrustedGetter, enumerable: true, configurable: false });
    }
    get srcElement() { return evState(this).target; }
    get defaultPrevented() { return evState(this).canceled; }
    get returnValue() { return !evState(this).canceled; }
    set returnValue(v) { if (!v) this.preventDefault(); }
    get cancelBubble() { return evState(this).stop; }
    set cancelBubble(v) { if (v) evState(this).stop = true; }
    composedPath() {
      const s = evState(this);
      if (!s.dispatching) return [];
      // Nodes inside closed shadow trees the current target is not in stay
      // hidden (DOM §2.9 composedPath).
      const cur = s.currentTarget;
      return s.path.filter((n) => {
        if (!n || typeof nid(n) !== 'number') return true;
        for (let r = nRoot(n, false), h; (h = shadowHostOf(r)); r = nRoot(h, false)) {
          if (H('getAttr', nid(r), 'mode') === 'closed' && !shadowIncludingAncestor(r, cur)) return false;
        }
        return true;
      });
    }
    initEvent(type, bubbles, cancelable) {
      const s = evState(this);
      if (arguments.length < 1) throw new TypeError("Failed to execute 'initEvent' on 'Event': 1 argument required, but only 0 present.");
      if (s.dispatching) return;
      Object.assign(s, { type: String(type), bubbles: !!bubbles, cancelable: !!cancelable, canceled: false, stop: false, stopNow: false, target: null });
    }
    preventDefault() { const s = evState(this); if (s.cancelable && !s.passive) s.canceled = true; }
    stopPropagation() { evState(this).stop = true; }
    stopImmediatePropagation() { const s = evState(this); s.stop = true; s.stopNow = true; }
  }
  readonly(Event, ['type', 'target', 'currentTarget', 'eventPhase', 'bubbles', 'cancelable', 'composed', 'timeStamp']);
  for (const [k, v] of Object.entries({ NONE: 0, CAPTURING_PHASE: 1, AT_TARGET: 2, BUBBLING_PHASE: 3 })) {
    for (const o of [Event, Event.prototype]) Object.defineProperty(o, k, { value: v, enumerable: true });
  }
  idl(Event);
  // Sets the subclass state fields `names` from `init` (default `dflt`).
  const initFields = (e, init, defaults) => {
    const s = e[EV];
    for (const [k, d] of Object.entries(defaults)) s[k] = init && init[k] !== undefined ? init[k] : d;
    return s;
  };
  class CustomEvent extends Event {
    constructor(type, init) { super(...arguments); initFields(this, init, { detail: null }); }
    initCustomEvent(type, bubbles, cancelable, detail) {
      const s = evState(this);
      if (s.dispatching) return;
      this.initEvent(type, bubbles, cancelable);
      s.detail = detail === undefined ? null : detail;
    }
  }
  readonly(CustomEvent, ['detail']);
  idl(CustomEvent);
  // UI Events: the classes user input is delivered with.
  // Whether `v` is a window: this one, another realm's of the page, or
  // the proxy of one on another thread (`remoteWindow`).
  const isWindowLike = (v) => {
    if (v === g || (typeof v !== 'object' && typeof v !== 'function') || v === null) return v === g;
    if (world) for (const r of world.realms.values()) if (r.g === v) return true;
    try { return Object.prototype.toString.call(v) === '[object Window]' || [...remoteWindows.values()].includes(v); } catch (e) { return true; }
  };
  class UIEvent extends Event {
    constructor(type, init) {
      super(...arguments);
      const s = initFields(this, init, { view: null, detail: 0 });
      // `view` is a `Window?` (UI Events §3.1): any window, this realm's
      // or another's, else a TypeError.
      if (s.view !== null && s.view !== undefined && !isWindowLike(s.view)) {
        throw new TypeError(`Failed to construct '${new.target.name}': Failed to read the 'view' property from 'UIEventInit': Failed to convert value to 'Window'.`);
      }
      s.detail = Number(s.detail) | 0;
      s.which = 0;
    }
    get sourceCapabilities() { evState(this); return null; }
    get pseudoTarget() { evState(this); return null; }
    initUIEvent(type, bubbles, cancelable, view, detail) {
      const s = evState(this);
      if (s.dispatching) return;
      this.initEvent(type, bubbles, cancelable);
      s.view = view || null;
      s.detail = Number(detail) | 0;
    }
  }
  readonly(UIEvent, ['view', 'detail', 'which']);
  idl(UIEvent);
  const MODIFIERS = { ctrlKey: false, shiftKey: false, altKey: false, metaKey: false };
  function getModifierState(k) { return !!evState(this)[String(k).toLowerCase() + 'Key']; }
  class MouseEvent extends UIEvent {
    constructor(type, init) {
      super(...arguments);
      const s = initFields(this, init, Object.assign({ screenX: 0, screenY: 0, clientX: 0, clientY: 0, button: 0, buttons: 0, movementX: 0, movementY: 0, relatedTarget: null }, MODIFIERS));
      for (const k of Object.keys(MODIFIERS)) s[k] = !!s[k];
      s.pageX = s.x = s.offsetX = s.layerX = s.clientX;
      s.pageY = s.y = s.offsetY = s.layerY = s.clientY;
      s.which = s.button + 1;
    }
    get fromElement() { evState(this); return null; }
    get toElement() { evState(this); return null; }
    initMouseEvent(type, bubbles, cancelable, view, detail, screenX, screenY, clientX, clientY, ctrlKey, altKey, shiftKey, metaKey, button, relatedTarget) {
      const s = evState(this);
      if (s.dispatching) return;
      this.initUIEvent(type, bubbles, cancelable, view, detail);
      const num = (v) => Number(v) || 0;
      Object.assign(s, { screenX: num(screenX), screenY: num(screenY), clientX: num(clientX), clientY: num(clientY), ctrlKey: !!ctrlKey, altKey: !!altKey,
        shiftKey: !!shiftKey, metaKey: !!metaKey, button: num(button), relatedTarget: relatedTarget || null });
      s.pageX = s.x = s.offsetX = s.layerX = s.clientX;
      s.pageY = s.y = s.offsetY = s.layerY = s.clientY;
      s.which = s.button + 1;
    }
  }
  MouseEvent.prototype.getModifierState = getModifierState;
  // UI Events §5.2 WheelEvent.
  class WheelEvent extends MouseEvent {
    constructor(type, init) { super(...arguments); initFields(this, init, { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 }); }
    get wheelDeltaX() { return -Math.round(this.deltaX * 1.2); }
    get wheelDeltaY() { return -Math.round(this.deltaY * 1.2); }
    get wheelDelta() { return this.wheelDeltaY; }
  }
  for (const [k, v] of [['DOM_DELTA_PIXEL', 0], ['DOM_DELTA_LINE', 1], ['DOM_DELTA_PAGE', 2]]) {
    Object.defineProperty(WheelEvent, k, { value: v, enumerable: true });
    Object.defineProperty(WheelEvent.prototype, k, { value: v, enumerable: true });
  }
  class DragEvent extends MouseEvent {
    constructor(type, init) { super(...arguments); initFields(this, init, { dataTransfer: null }); }
  }
  // Touch Events: interfaces only (no touch input).
  class Touch {
    constructor(init) {
      if (!init || typeof init !== 'object' || init.identifier === undefined || !init.target) throw new TypeError("Failed to construct 'Touch': required member identifier is undefined.");
      for (const [k, d] of Object.entries({ identifier: 0, target: null, clientX: 0, clientY: 0, screenX: 0, screenY: 0, pageX: 0, pageY: 0,
        radiusX: 0, radiusY: 0, rotationAngle: 0, force: 0 })) Object.defineProperty(this, k, { value: init[k] === undefined ? d : init[k], enumerable: true });
    }
  }
  class TouchEvent extends UIEvent {
    constructor(type, init) {
      super(...arguments);
      initFields(this, init, Object.assign({ touches: [], targetTouches: [], changedTouches: [] }, MODIFIERS));
    }
  }
  readonly(WheelEvent, ['deltaX', 'deltaY', 'deltaZ', 'deltaMode']);
  idl(WheelEvent);
  idl(DragEvent);
  idl(TouchEvent);
  readonly(MouseEvent, ['screenX', 'screenY', 'clientX', 'clientY', 'pageX', 'pageY', 'x', 'y', 'offsetX', 'offsetY', 'layerX', 'layerY',
    'button', 'buttons', 'movementX', 'movementY', 'relatedTarget', 'ctrlKey', 'shiftKey', 'altKey', 'metaKey']);
  idl(MouseEvent);
  class PointerEvent extends MouseEvent {
    constructor(type, init) {
      super(...arguments);
      const s = initFields(this, init, { pointerId: 1, pointerType: 'mouse', isPrimary: true, width: 1, height: 1, pressure: 0, tangentialPressure: 0, tiltX: 0, tiltY: 0, twist: 0 });
      s.isPrimary = !!s.isPrimary;
    }
    getCoalescedEvents() { evState(this); return []; }
    getPredictedEvents() { evState(this); return []; }
  }
  readonly(PointerEvent, ['pointerId', 'pointerType', 'isPrimary', 'width', 'height', 'pressure', 'tangentialPressure', 'tiltX', 'tiltY', 'twist']);
  idl(PointerEvent);
  class KeyboardEvent extends UIEvent {
    constructor(type, init) {
      super(...arguments);
      const s = initFields(this, init, Object.assign({ key: '', code: '', location: 0, repeat: false, isComposing: false, keyCode: 0 }, MODIFIERS));
      for (const k of Object.keys(MODIFIERS)) s[k] = !!s[k];
      // Legacy codes (UI Events Key Codes Appendix): what pages still read.
      s.keyCode = s.which = s.keyCode || legacyKeyCode(s.key);
      s.charCode = s.type === 'keypress' ? s.keyCode : 0;
    }
  }
  KeyboardEvent.prototype.getModifierState = getModifierState;
  readonly(KeyboardEvent, ['key', 'code', 'location', 'repeat', 'isComposing', 'keyCode', 'charCode', 'ctrlKey', 'shiftKey', 'altKey', 'metaKey']);
  for (const [k, v] of Object.entries({ DOM_KEY_LOCATION_STANDARD: 0, DOM_KEY_LOCATION_LEFT: 1, DOM_KEY_LOCATION_RIGHT: 2, DOM_KEY_LOCATION_NUMPAD: 3 })) {
    for (const o of [KeyboardEvent, KeyboardEvent.prototype]) Object.defineProperty(o, k, { value: v, enumerable: true });
  }
  idl(KeyboardEvent);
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
      super(...arguments);
      const s = initFields(this, init, { data: null, inputType: '', isComposing: false, dataTransfer: null });
      s.isComposing = !!s.isComposing;
    }
    getTargetRanges() { evState(this); return []; }
  }
  readonly(InputEvent, ['data', 'inputType', 'isComposing', 'dataTransfer']);
  idl(InputEvent);
  class FocusEvent extends UIEvent {
    constructor(type, init) { super(...arguments); initFields(this, init, { relatedTarget: null }); }
  }
  readonly(FocusEvent, ['relatedTarget']);
  idl(FocusEvent);
  // Event interfaces with plain init dictionaries (their members are
  // read-only copies of the dictionary's).
  function simpleEvent(name, Base, fields) {
    const cls = { [name]: class extends Base {
      constructor(type, init) { super(...arguments); initFields(this, init, fields()); }
    } }[name];
    readonly(cls, Object.keys(fields()));
    idl(cls);
    return cls;
  }
  const AnimationEvent = simpleEvent('AnimationEvent', Event, () => ({ animationName: '', elapsedTime: 0, pseudoElement: '' }));
  const TransitionEvent = simpleEvent('TransitionEvent', Event, () => ({ propertyName: '', elapsedTime: 0, pseudoElement: '' }));
  const PageTransitionEvent = simpleEvent('PageTransitionEvent', Event, () => ({ persisted: false }));
  const HashChangeEvent = simpleEvent('HashChangeEvent', Event, () => ({ oldURL: '', newURL: '' }));
  const PopStateEvent = simpleEvent('PopStateEvent', Event, () => ({ state: null, hasUAVisualTransition: false }));
  const StorageEvent = simpleEvent('StorageEvent', Event, () => ({ key: null, oldValue: null, newValue: null, url: '', storageArea: null }));
  const SubmitEvent = simpleEvent('SubmitEvent', Event, () => ({ submitter: null }));
  const FormDataEvent = simpleEvent('FormDataEvent', Event, () => ({ formData: null }));
  const ToggleEvent = simpleEvent('ToggleEvent', Event, () => ({ oldState: '', newState: '' }));
  const BeforeUnloadEvent = simpleEvent('BeforeUnloadEvent', Event, () => ({}));
  const CompositionEvent = simpleEvent('CompositionEvent', UIEvent, () => ({ data: '' }));
  const SecurityPolicyViolationEvent = simpleEvent('SecurityPolicyViolationEvent', Event, () => ({ documentURI: '', referrer: '', blockedURI: '',
    violatedDirective: '', effectiveDirective: '', originalPolicy: '', sourceFile: '', sample: '', disposition: 'enforce', statusCode: 0, lineNumber: 0, columnNumber: 0 }));
  const GamepadEvent = simpleEvent('GamepadEvent', Event, () => ({ gamepad: null }));
  const DeviceOrientationEvent = simpleEvent('DeviceOrientationEvent', Event, () => ({ alpha: null, beta: null, gamma: null, absolute: false }));
  // Drag and drop data (HTML §6.11.3), kept in memory.
  class DataTransfer {
    constructor() { this[$$d] = new Map(); this.dropEffect = 'none'; this.effectAllowed = 'uninitialized'; }
    get types() { return [...this[$$d].keys()]; }
    get files() { return list([]); }
    get items() { return list([]); }
    getData(f) { return this[$$d].get(String(f).toLowerCase()) || ''; }
    setData(f, v) { this[$$d].set(String(f).toLowerCase(), String(v)); }
    clearData(f) { if (f === undefined) this[$$d].clear(); else this[$$d].delete(String(f).toLowerCase()); }
    setDragImage() {}
  }
  const ClipboardEvent = simpleEvent('ClipboardEvent', Event, () => ({ clipboardData: null }));
  // XMLHttpRequest progress (XHR §6).
  class ProgressEvent extends Event {
    constructor(type, init) {
      super(...arguments);
      const s = initFields(this, init, { lengthComputable: false, loaded: 0, total: 0 });
      s.lengthComputable = !!s.lengthComputable;
      s.loaded = Number(s.loaded) || 0;
      s.total = Number(s.total) || 0;
    }
  }
  readonly(ProgressEvent, ['lengthComputable', 'loaded', 'total']);
  idl(ProgressEvent);
  // The focused element (HTML §6.6.3), shared with the host's focus.
  let active = null;
  function moveFocus(to) {
    if (to) focusWindow();
    const prev = active;
    if (prev === to) return;
    // `:focus` follows at once: the handlers below may read styles.
    H('focusState', to ? nid(to) : null);
    // Focus events are trusted, from the user and from `focus()` alike.
    // While `blur` runs no element has the focus (`activeElement` is the
    // body, as in Chrome).
    if (prev) {
      active = null;
      trustedEvent(FocusEvent, 'blur', prev, { relatedTarget: to, view: g });
      trustedEvent(FocusEvent, 'focusout', prev, { bubbles: true, relatedTarget: to, view: g });
    }
    active = to;
    if (to) {
      trustedEvent(FocusEvent, 'focus', to, { relatedTarget: prev, view: g });
      trustedEvent(FocusEvent, 'focusin', to, { bubbles: true, relatedTarget: prev, view: g });
    }
  }
  // The focus moves into this window (HTML §6.6.4 focus update steps,
  // with frames whose windows share this runtime, ADR-0070): the window
  // that had it loses its focused element (unless it is one of this
  // window's ancestors, whose focused element becomes the <iframe> on the
  // way here) and gets `blur`; each window between loses its focused
  // element without events.
  function focusWindow() {
    if (!world || !world.focus || world.focused === g) return;
    const old = world.focused;
    world.focused = g;
    const chain = [];
    for (let w = g; joinedOf(w); w = joinedOf(w).parent) chain.push([joinedOf(w).parent, joinedOf(w).frameElement]);
    const above = new Set([g, ...chain.map((c) => c[0])]);
    const ops = world.focus.get(old);
    if (ops && !above.has(old)) {
      ops.leave(true);
      for (let w = old; joinedOf(w) && !above.has(joinedOf(w).parent); w = joinedOf(w).parent) {
        const up = world.focus.get(joinedOf(w).parent);
        if (up) up.leave(false);
      }
    } else if (old) {
      trustedEvent(FocusEvent, 'blur', old, { view: old });
    }
    for (const [w, frame] of chain) {
      const up = world.focus.get(w);
      if (up) up.into(frame);
    }
    trustedEvent(FocusEvent, 'focus', g, { view: g });
  }
  // A script scrolled this window's viewport (a frame's, `moved`): its
  // document gets one `scroll` at the next rendering step (CSSOM View
  // §13.1), before animation frame callbacks.
  let viewportScrollPending = false;
  function viewportScrolled(moved) {
    if (moved !== true || viewportScrollPending) return;
    viewportScrollPending = true;
    addTimer(() => { viewportScrollPending = false; trustedEvent(Event, 'scroll', document, { bubbles: true }); }, 0, [], false);
  }
  // `wheel` events waiting for their scroll (shared by the windows of
  // one runtime: the event may be a frame's).
  const wheelQueue = world ? (world.wheelQueue = world.wheelQueue || []) : [];
  function joinedOf(w) { return w === g ? joined : (world.focus.get(w) || {}).joined; }
  if (world && world.focus) {
    world.focus.set(g, {
      joined,
      // The window loses the focus: its focused element blurs (`events`)
      // or just stops being focused, then `blur` at the window.
      leave(events) {
        const prev = active;
        active = null;
        H('focusState', null);
        if (!events) return;
        if (prev && !(prev instanceof HTMLIFrameElement)) {
          trustedEvent(FocusEvent, 'blur', prev, { view: g });
          trustedEvent(FocusEvent, 'focusout', prev, { bubbles: true, view: g });
        }
        trustedEvent(FocusEvent, 'blur', g, { view: g });
      },
      into(frame) { active = frame; },
    });
  }
  function isFocusable(el) {
    const n = el.localName;
    if (aHas(el, 'disabled') && /^(input|textarea|select|button)$/.test(n)) return false;
    return /^(input|textarea|select|button|iframe)$/.test(n) || (n === 'a' && aHas(el, 'href'))
      || aHas(el, 'tabindex') || aGet(el, 'contenteditable') === 'true' || aGet(el, 'contenteditable') === '';
  }
  // Activation behaviour of a script-clicked element: links navigate,
  // submit buttons submit their form.
  function activate(el) {
    for (let n = el; n; n = n.parentNode) {
      if (!(n instanceof Element)) break;
      if (n.localName === 'a' && aHas(n, 'href')) {
        if (aHas(n, 'download')) { const r = H('resolve', String(aGet(n, 'href'))); if (r) H('download', r, aGet(n, 'download')); return; }
        // The link's own document asks (HTML §7.4.2.2 follow the hyperlink).
        navigate(aGet(n, 'href'), linkTarget(n), true); return;
      }
      const type = (aGet(n, 'type') || '').toLowerCase();
      if ((n.localName === 'button' && type !== 'button' && type !== 'reset') || (n.localName === 'input' && (type === 'submit' || type === 'image'))) {
        const form = n.closest('form');
        if (form) form.requestSubmit(n);
        return;
      }
    }
  }
  // Navigation requested by script; the embedder performs it after the
  // current task (HTML §7.4.2: navigation is asynchronous).
  // A link's target (HTML §4.6.4): its `target`, else the document's
  // (the first `<base target>`).
  function linkTarget(a) {
    if (aHas(a, 'target')) return String(aGet(a, 'target'));
    const doc = a.ownerDocument || document;
    const base = doc.querySelector('base[target]');
    return base ? String(aGet(base, 'target')) : '';
  }
  // The window `window.open(url, name)` navigates (HTML §7.3.1.7, the
  // rules for choosing a navigable): a keyword's, else the first frame of
  // that name in this window's tree, then in its ancestors' trees.
  // A frame's navigable's name: its window's `name` (script may have set
  // it), the `<iframe name>` until then.
  function frameName(f) {
    const w = f.contentWindow;
    if (w && world && [...world.realms.values()].some((r) => r.g === w && !r.closed)) return w.name;
    const set = H('frameName', nid(f));
    return set !== null && set !== undefined ? set : aGet(f, 'name');
  }
  function framesNamed(doc, t) {
    const fs = Array.from(doc.querySelectorAll('iframe, frame'));
    for (const f of fs) if (frameName(f) === t) return f.contentWindow;
    for (const f of fs) {
      let d = null;
      try { d = f.contentDocument; } catch (e) { d = null; }
      const w = d ? framesNamed(d, t) : null;
      if (w) return w;
    }
    return null;
  }
  function namedWindow(t) {
    if (/^_self$/i.test(t)) return g;
    if (/^_parent$/i.test(t)) return g.parent;
    if (/^_top$/i.test(t)) return g.top;
    if (g.name === t && g.parent !== g) return g;
    let w = framesNamed(document, t);
    for (let a = g; !w && a.parent !== a;) {
      a = a.parent;
      let d = null;
      try { d = a.document; } catch (e) { break; }
      if (!d) break;
      w = framesNamed(d, t);
    }
    return w;
  }
  function openWindow(u, name, features) {
    const t = name === undefined ? '' : String(name);
    if (t !== '' && !/^_blank$/i.test(t)) {
      const w = namedWindow(t);
      if (w) {
        // An empty URL opens nothing: the window comes back as it is.
        if (u !== undefined && String(u) !== '') navigate(u, t);
        return w;
      }
    }
    // A new window (HTML §7.2.2.1 window open steps): `_blank`, or a name
    // no navigable here has (a window opened before may have it). The
    // features string's `noopener` and `noreferrer` tokens cut the opener
    // (and the `Referer`): the call returns null.
    const tokens = String(features === undefined ? '' : features).toLowerCase().split(/[\s,]+/).map((x) => x.split('=')[0]);
    const url = u === undefined || String(u) === '' ? '' : H('resolve', String(u)) || '';
    activateAll(false);
    const id = H('openPopup', url, t, tokens.includes('noopener'), tokens.includes('noreferrer'));
    return id === null ? null : remoteWindow('popup', id);
  }
  // The key of the realm whose script is running, when it is another
  // window's than this one (a page's script setting a frame's `location`).
  function entryRealm() {
    if (!world || world.realms.size < 2) return null;
    const w = incumbent();
    if (w === g) return null;
    for (const [k, r] of world.realms) if (r.g === w) return k;
    return null;
  }
  function navigate(u, target, own) {
    const r = H('resolve', String(u));
    if (!r) return;
    // Another navigable's: the host chooses it (HTML §7.3.1.7).
    // The window whose script asked (the entry realm) is the referrer,
    // unless the document itself asks (a link).
    const by = own ? null : entryRealm();
    const via = by === null ? undefined : by;
    if (by !== null && H('navigationBlocked', by, pageNow() < activeUntil)) throw domError('SecurityError', `Failed to set the 'href' property on 'Location': The current window does not have permission to navigate the target frame to '${r}'.`);
    if (target && !/^_self$/i.test(target)) { H('navigate', r, target, via); return; }
    // To the same document with a fragment: no load (HTML §7.4.2.3.3).
    if (r.includes('#') && r.split('#')[0] === href.split('#')[0]) { fragmentNavigate(r); return; }
    if (H('fullStacks')) H('log', 'info', `navigate to ${r} from ${new Error().stack.replace(/\s+/g, ' ')}`);
    H('navigate', r, '', via);
  }
  // HTML §8.1.7.3: constructible, so feature detection (core-js keeps
  // the native Promise only when it exists) sees a Chrome-like browser.
  // `unhandledrejection` is dispatched by `__rejection` (the hooks).
  class PromiseRejectionEvent extends Event {
    constructor(type, init) {
      needArgs('PromiseRejectionEvent', 2, arguments.length);
      if (!init || !('promise' in init)) throw new TypeError("Failed to construct 'PromiseRejectionEvent': Failed to read the 'promise' property from 'PromiseRejectionEventInit': Required member is undefined.");
      super(type, init);
      initFields(this, init, { promise: undefined, reason: undefined });
    }
  }
  readonly(PromiseRejectionEvent, ['promise', 'reason']);
  idl(PromiseRejectionEvent);
  // Reports an exception (HTML §8.1.4.6 "report an exception"): an
  // `error` event at the global (window.onerror gets its five arguments),
  // then, unless a handler cancelled it, the console.
  let reportingError = false;
  function reportError(e, place) {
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
        // Where it was thrown (V8's message), unless that is code of ours;
        // else the top of its stack.
        const thrown = place && place.line && !(typeof place.file === 'string' && place.file.startsWith('chrominos:'));
        const pos = thrown ? [null, place.file || '', place.line, place.column] : frames.length ? /\(?([^()\s]+?):(\d+)(?::(\d+))?\)?$/.exec(frames[0]) : null;
        // Code `eval` ran has no URL of its own: the document's, as Blink
        // reports it.
        const filename = pos && /^(https?|file|blob):/.test(pos[1]) ? pos[1] : location.href;
        const ev = new ErrorEvent('error', { message: 'Uncaught ' + text, filename, lineno: pos ? Number(pos[2]) : 1, colno: pos && pos[3] ? Number(pos[3]) : 1, error: e, cancelable: true });
        cancelled = !ET.dispatchEvent.call(g, ev);
      } catch (x) { /* a failing handler must not hide the original error */ } finally { reportingError = false; }
    }
    if (!cancelled) {
      H('log', 'error', 'Uncaught ' + (e && e.stack ? `${e.name}: ${e.message}${where}` : String(e)), true);
      devtools.exception(e);
    }
  }
  // An exception a callback threw is reported to the global of the
  // callback's realm (HTML §8.1.4.6 "report an exception", Web IDL
  // §3.11 "invoke a callback function"): a page's function a frame's
  // timer or listener ran reaches the page's `onerror` (ADR-0070).
  function reportErrorOf(fn, e, place) {
    if (world && world.realms.size > 1 && fn && (typeof fn === 'function' || typeof fn === 'object')) {
      let fp;
      try { fp = Object.getPrototypeOf(typeof fn === 'function' ? fn : fn.handleEvent); } catch (x) { fp = null; }
      if (fp && fp !== Function.prototype) {
        for (const r of world.realms.values()) {
          if (r.functionProto === fp && r.reportError) { if (!r.closed) r.reportError(e, place); return; }
        }
      }
    }
    reportError(e, place);
  }
  // The event being dispatched (`window.event`, HTML §8.1.8.4).
  let currentEvent;
  // Listeners are kept per target and type as {fn, capture, once, passive}
  // (DOM §2.7: a listener is identified by type, callback and capture).
  const captureOf = (opts) => (typeof opts === 'object' && opts !== null ? !!opts.capture : !!opts);
  // An event handler (`on…`) is one listener in the list, placed when it is
  // first set (HTML §8.1.8.1 "activate an event handler"); `front` for a
  // handler from a parsed attribute, which precedes the page's listeners.
  function registerHandler(t, type, front) {
    const l = listenersOf(t, true);
    const a = l[type] || (l[type] = []);
    if (a.some((x) => x.handler)) return;
    const entry = { handler: true, capture: false, once: false, passive: false, removed: false };
    if (front) a.unshift(entry); else a.push(entry);
  }
  // Registers the handler `t` has for `type` if none is yet: one set before
  // dispatch could see it (a parsed attribute, or an object's plain
  // `onload` property).
  function ensureHandler(t, type) {
    const a = listenersOf(t) && listenersOf(t)[type];
    if (a && a.some((x) => x.handler)) return;
    let h;
    try { h = t['on' + type]; } catch (e) { return; }
    if (typeof h !== 'function') return;
    const fromMarkup = t === g ? BODY_REFLECT.has(type) && bodyLike() && bodyLike().hasAttribute('on' + type)
      : t.nodeType === 1 && aHas(t, 'on' + type);
    registerHandler(t, type, fromMarkup);
  }
  // Whether a listener or handler threw during the last dispatch
  // (IndexedDB aborts the transaction then, §5.7).
  let dispatchThrew = false;
  // Targets whose `on…` handlers are listeners of their own, in the order
  // they were first set (HTML §8.1.8.1), not called again after the rest.
  const attrHandled = new WeakSet();
  // Each event target's listeners by type (DOM §2.7 "event listener
  // list"), kept out of the page's sight; one map for all the windows of
  // this runtime, whose realms dispatch at each other's targets.
  const listenerMaps = world ? (world.listeners || (world.listeners = new WeakMap())) : new WeakMap();
  function listenersOf(t, make) {
    let l = listenerMaps.get(t);
    if (!l && make) listenerMaps.set(t, (l = Object.create(null)));
    return l;
  }
  const ET = {
    addEventListener(type, fn, opts) {
      if (!fn) return;
      const o = typeof opts === 'object' && opts !== null ? opts : {};
      const capture = captureOf(opts);
      if (o.signal && o.signal.aborted) return;
      const l = listenersOf(this, true);
      const a = l[type] || (l[type] = []);
      if (a.some((x) => x.fn === fn && x.capture === capture)) return;
      // Wheel and touch listeners on the window, the document, its root
      // and body are passive unless asked otherwise, as in Chrome (DOM
      // §2.7 "default passive value").
      const passive = o.passive !== undefined ? !!o.passive
        : (type === 'wheel' || type === 'mousewheel' || type === 'touchstart' || type === 'touchmove')
          && !!g.document && (this === g || this === g.document || this === g.document.documentElement || this === g.document.body);
      const entry = { fn, capture, once: !!o.once, passive, removed: false };
      a.push(entry);
      if (o.signal && typeof o.signal.addEventListener === 'function') {
        o.signal.addEventListener('abort', () => ET.removeEventListener.call(this, type, fn, { capture }));
      }
    },
    removeEventListener(type, fn, opts) {
      const a = listenersOf(this) && listenersOf(this)[type];
      if (!a) return;
      const capture = captureOf(opts);
      const i = a.findIndex((x) => x.fn === fn && x.capture === capture);
      if (i >= 0) { a[i].removed = true; a.splice(i, 1); }
    },
    // DOM §2.9 "dispatch": capturing listeners from the outermost
    // ancestor in, the target's own (capturing first), then, for a
    // bubbling event, non-capturing listeners outwards. An `on…` handler
    // runs after the target's listeners in the non-capturing phases.
    dispatchEvent(ev) {
      const s = evState(ev);
      if (s.dispatching) throw domError('InvalidStateError', "Failed to execute 'dispatchEvent' on 'EventTarget': The event is already being dispatched.");
      const path = [];
      // DOM §4.2.2.4 "get the parent": a shadow root passes the event to
      // its host unless the event is not composed and started in it.
      const isNode = (n) => n && typeof nid(n) === 'number';
      const hostOf = (n) => wrap(H('shadowHost', nid(n)));
      const firstRoot = isNode(this) ? nRoot(this, false) : null;
      if (!shadowSlots) shadowSlots = H('hasShadows'); // the parser may have made some
      const parentOf = (n) => {
        if (n === g) return null;
        if (n === document) return g;
        if (!isNode(n)) { const up = hm(n, $$eventParent); return typeof up === 'function' ? up.call(n) : null; }
        const t = nType(n);
        if (t === 11 && shadowSlots) {
          const h = hostOf(n);
          if (h) return (!s.composed && n === firstRoot) ? null : h;
        }
        // A slotted node's parent in the event path is its slot.
        if ((t === 1 || t === 3) && shadowSlots) {
          const slot = wrap(H('assignedSlot', nid(n)));
          if (slot) return slot;
        }
        return nParent(n);
      };
      for (let n = this; n; n = parentOf(n)) path.push(n);
      s.dispatching = true;
      s.target = this;
      s.path = path;
      const outer = currentEvent;
      currentEvent = ev;
      const original = this;
      const invoke = (t, phase, capturing) => {
        s.currentTarget = t;
        s.eventPhase = phase;
        s.target = retarget(original, t);
        if (!capturing) ensureHandler(t, s.type);
        const a = listenersOf(t) && listenersOf(t)[s.type];
        if (a) {
          for (const x of a.slice()) {
            if (x.removed || x.capture !== capturing) continue;
            if (x.handler) {
              callHandler(t);
              if (s.stopNow) return;
              continue;
            }
            if (x.once) ET.removeEventListener.call(t, s.type, x.fn, { capture: x.capture });
            s.passive = x.passive;
            const threw = (e, at) => { dispatchThrew = true; reportErrorOf(x.fn, e, at); };
            if (typeof x.fn === 'function') callReporting(x.fn, t, [ev], threw);
            else if (x.fn && typeof x.fn === 'object') {
              let h;
              try { h = x.fn.handleEvent; } catch (e) { threw(e, null); }
              if (typeof h === 'function') callReporting(h, x.fn, [ev], threw);
            }
            s.passive = false;
            if (s.stopNow) return;
          }
        }
      };
      // HTML §8.1.8.1 "the event handler processing algorithm".
      const callHandler = (t) => {
        const h = attrHandled.has(t) ? null : t['on' + s.type];
        if (typeof h !== 'function') return;
        const threw = (e, at) => { dispatchThrew = true; reportError(e, at); };
        // window.onerror is called (message, source, lineno, colno, error)
        // and cancels the event by returning true.
        if (t === g && s.type === 'error' && ev instanceof ErrorEvent) {
          if (callReporting(h, t, [ev.message, ev.filename, ev.lineno, ev.colno, ev.error], threw) === true) ev.preventDefault();
        } else if (callReporting(h, t, [ev], threw) === false && s.type !== 'error') ev.preventDefault();
      };
      try {
        // A host whose retargeted target is itself is "at target".
        const atTarget = (t) => t === this || retarget(original, t) === t;
        for (let i = path.length - 1; i > 0 && !s.stop; i--) invoke(path[i], atTarget(path[i]) ? 2 : 1, true);
        if (!s.stop) invoke(this, 2, true);
        if (!s.stop) invoke(this, 2, false);
        for (let i = 1; i < path.length && !s.stop; i++) {
          const at = atTarget(path[i]);
          if (at || s.bubbles) invoke(path[i], at ? 2 : 3, false);
        }
      } finally {
        currentEvent = outer;
        s.dispatching = false;
        s.eventPhase = 0;
        s.currentTarget = null;
        s.path = [];
        s.stop = s.stopNow = false;
      }
      return !s.canceled;
    },
  };
  // Called with no `this` (`addEventListener(…)` in strict code: a
  // module, a worker's bundle), an operation acts on the global (Web IDL
  // §3.7.6 "create an operation function": "If thisValue is null or
  // undefined, set O to realm's global object"). In a worker the global's
  // methods are EventTarget.prototype's own, and Dexie's bare
  // `dispatchEvent(…)`/`addEventListener(…)` read listeners off `undefined`.
  for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) {
    const op = ET[k];
    ET[k] = { [k](...a) { return op.apply(this ?? g, a); } }[k];
    Object.defineProperty(ET[k], 'length', { value: op.length, configurable: true });
  }
  class EventTarget {}
  Object.assign(EventTarget.prototype, ET);
  // Whether `a` is a shadow-including inclusive ancestor of `b`.
  // A shadow root's host, or null for any other node.
  const shadowHostOf = (n) => (n && typeof nid(n) === 'number' && H('type', nid(n)) === 11 ? wrap(H('shadowHost', nid(n))) : null);
  function shadowIncludingAncestor(a, b) {
    if (!b || typeof nid(b) !== 'number') return false;
    for (let n = b; n; n = shadowHostOf(n) || wrap(H('parent', nid(n)))) if (n === a) return true;
    return false;
  }
  // DOM §4.8 "retarget A against B": out of shadow trees B cannot see
  // into, to their hosts.
  function retarget(a, b) {
    while (a && typeof nid(a) === 'number') {
      const r = nRoot(a, false);
      const h = shadowHostOf(r);
      if (!h || shadowIncludingAncestor(r, b)) return a;
      a = h;
    }
    return a;
  }

  const needArgsOf = (op, iface, n, got) => {
    if (got < n) throw new TypeError(`Failed to execute '${op}' on '${iface}': ${n} argument${n > 1 ? 's' : ''} required, but only ${got} present.`);
  };
  // ---- DOMRect (Geometry Interfaces 1 §4) -----------------------------------
  const RECT = Symbol('rect');
  const rectOf = (r) => {
    const v = r !== null && typeof r === 'object' ? r[RECT] : undefined;
    if (!v) throw new TypeError('Illegal invocation');
    return v;
  };
  class DOMRectReadOnly {
    constructor(x = 0, y = 0, width = 0, height = 0) {
      Object.defineProperty(this, RECT, { value: { x: +x, y: +y, width: +width, height: +height } });
    }
    static fromRect(o) { o = o || {}; return new DOMRectReadOnly(o.x, o.y, o.width, o.height); }
    get x() { return rectOf(this).x; }
    get y() { return rectOf(this).y; }
    get width() { return rectOf(this).width; }
    get height() { return rectOf(this).height; }
    get top() { const r = rectOf(this); return Math.min(r.y, r.y + r.height); }
    get right() { const r = rectOf(this); return Math.max(r.x, r.x + r.width); }
    get bottom() { const r = rectOf(this); return Math.max(r.y, r.y + r.height); }
    get left() { const r = rectOf(this); return Math.min(r.x, r.x + r.width); }
    toJSON() {
      const { x, y, width, height, top, right, bottom, left } = this;
      return { x, y, width, height, top, right, bottom, left };
    }
  }
  class DOMRect extends DOMRectReadOnly {
    static fromRect(o) { o = o || {}; return new DOMRect(o.x, o.y, o.width, o.height); }
  }
  for (const k of ['x', 'y', 'width', 'height']) {
    const get = Object.getOwnPropertyDescriptor(DOMRectReadOnly.prototype, k).get;
    Object.defineProperty(DOMRect.prototype, k, { get, set(v) { rectOf(this)[k] = +v; }, enumerable: true, configurable: true });
  }
  idl(DOMRectReadOnly);
  idl(DOMRect);

  class DOMRectList {
    constructor(k) { if (k !== RECT) throw new TypeError("Failed to construct 'DOMRectList': Illegal constructor"); }
    get length() { return rectList(this).length; }
    item(i) { needArgsOf('item', 'DOMRectList', 1, arguments.length); return rectList(this)[i >>> 0] || null; }
  }
  const rectList = (l) => { const v = l !== null && typeof l === 'object' ? l[RECT] : undefined; if (!v) throw new TypeError('Illegal invocation'); return v; };
  idl(DOMRectList);
  Object.defineProperty(DOMRectList.prototype, Symbol.iterator, { value: Array.prototype[Symbol.iterator], writable: true, configurable: true });
  const rectListOf = (rects) => {
    const l = new DOMRectList(RECT);
    Object.defineProperty(l, RECT, { value: rects });
    rects.forEach((r, i) => Object.defineProperty(l, i, { value: r, enumerable: true, configurable: true }));
    return l;
  };
  // Geometry Interfaces §6. Its points come with canvas.js.
  const newPoint = (p) => { p = p || {}; return new (g.DOMPoint)(p.x, p.y, p.z, p.w); };
  const quadPoints = (q) => { const v = q !== null && typeof q === 'object' ? q[RECT] : undefined; if (!v) throw new TypeError('Illegal invocation'); return v; };
  class DOMQuad {
    constructor(p1, p2, p3, p4) { Object.defineProperty(this, RECT, { value: [p1, p2, p3, p4].map(newPoint) }); }
    static fromRect(o) {
      const { x = 0, y = 0, width = 0, height = 0 } = o || {};
      return new DOMQuad({ x, y }, { x: +x + +width, y }, { x: +x + +width, y: +y + +height }, { x, y: +y + +height });
    }
    static fromQuad(o) { o = o || {}; return new DOMQuad(o.p1, o.p2, o.p3, o.p4); }
    get p1() { return quadPoints(this)[0]; }
    get p2() { return quadPoints(this)[1]; }
    get p3() { return quadPoints(this)[2]; }
    get p4() { return quadPoints(this)[3]; }
    getBounds() {
      const p = quadPoints(this);
      const xs = p.map((a) => a.x), ys = p.map((a) => a.y);
      const x = Math.min(...xs), y = Math.min(...ys);
      return new DOMRect(x, y, Math.max(...xs) - x, Math.max(...ys) - y);
    }
    toJSON() { const { p1, p2, p3, p4 } = this; return { p1, p2, p3, p4 }; }
  }
  idl(DOMQuad);
  for (const k of ['fromRect', 'fromQuad']) Object.defineProperty(DOMQuad, k, { enumerable: true });

  // ---- nodes ----------------------------------------------------------------
  class Node extends EventTarget {
    #id;
    constructor(id) { super(); this.#id = id; }
    // The node's id in the host's tree: a private field, so pages see no
    // property of ours on a node (`nid` is taken off the class below).
    static nid(n) { return n !== null && (typeof n === 'object' || typeof n === 'function') && #id in n ? n.#id : undefined; }
    get nodeType() { return H('type', me(this)); }
    get nodeName() { return this.nodeType === 3 ? '#text' : this.nodeType === 8 ? '#comment' : '#node'; }
    get parentNode() { return wrap(H('parent', me(this))); }
    get parentElement() { const p = nParent(this); return p && nType(p) === 1 ? p : null; }
    get childNodes() { return cachedCollection(this, 'childNodes', () => nodeList(liveItems(() => list(H('children', me(this)))))); }
    get firstChild() { return wrap(H('firstChild', me(this))); }
    get lastChild() { return wrap(H('lastChild', me(this))); }
    get nextSibling() { return sibling(this, 1, false); }
    get previousSibling() { return sibling(this, -1, false); }
    get ownerDocument() {
      if (isDocumentV(this)) return null;
      const r = nRoot(this, true);
      if (isDocumentV(r)) return r;
      // Template contents belong to an inert document of their own.
      if (templateContents.has(r)) return templateDocument || (templateDocument = document.implementation.createHTMLDocument(''));
      return document;
    }
    get isConnected() { return isDocumentV(nRoot(this, true)); }
    get textContent() { return H('textContent', me(this)); }
    set textContent(v) {
      v = v === null ? '' : String(v);
      if (this.nodeType === 3 || this.nodeType === 8) { this.nodeValue = v; return; }
      const gone = ceRemovalSet(this);
      moReplaceChildren(this, () => H('setTextContent', me(this), v));
      ceDisconnected(gone);
    }
    get nodeValue() { return this.nodeType === 3 || this.nodeType === 8 ? H('textContent', me(this)) : null; }
    set nodeValue(v) {
      if (this.nodeType !== 3 && this.nodeType !== 8) return;
      const old = moShared.count ? H('textContent', me(this)) : null;
      H('setTextContent', me(this), String(v));
      if (moShared.count) moQueue('characterData', this, { oldValue: old });
    }
    hasChildNodes() { return H('firstChild', me(this)) !== null; }
    appendChild(c) { return insert(this, c, null); }
    insertBefore(c, ref) { return insert(this, c, ref || null); }
    removeChild(c) {
      if (!c || typeof nid(c) !== 'number' || nParent(c) !== this) throw domError('NotFoundError', 'The node to be removed is not a child of this node.');
      if (moShared.count) moRemoval(this, c);
      const gone = ceDefs.size && this.isConnected ? ceWalk(c) : null;
      const slotHost = slotChangeBefore(this, c);
      H('remove', nid(c));
      ceDisconnected(gone);
      slotChangeAfter(slotHost);
      return c;
    }
    replaceChild(n, old) { insert(this, n, old); return this.removeChild(old); }
    contains(o) { if (!o || typeof nid(o) !== 'number') return false; for (let n = o; n; n = nParent(n)) if (n === this) return true; return false; }
    cloneNode(deep) {
      const c = wrap(H('clone', me(this), !!deep));
      if (ceDefs.size && !templateContents.has(nRoot(this, false))) ceUpgradeTree(c);
      return c;
    }
    // DOM §4.4: with `composed`, through shadow roots to their hosts.
    getRootNode(opts) { return nRoot(this, !!(opts && opts.composed)); }
    compareDocumentPosition() { return 0; }
    isEqualNode(o) { return o === this; }
    isSameNode(o) { return o === this; }
  }
  const nidOwn = Node.nid;
  delete Node.nid;
  // Selects are proxies (indexed like their options); the node is the target.
  const proxiedNodes = new WeakMap();
  const nid = (n) => {
    const i = nidOwn(n);
    if (i !== undefined || n === null || typeof n !== 'object') return i;
    const p = proxiedNodes.get(n);
    if (p) return nidOwn(p);
    // A node of another realm (ADR-0070).
    if (world && world.realms.size > 1) {
      for (const r of world.realms.values()) {
        if (r.nidOwn === nidOwn) continue;
        const j = r.nid(n);
        if (j !== undefined) return j;
      }
    }
    return undefined;
  };
  // Brand checks that hold for nodes of every realm (`instanceof` sees
  // only this realm's interfaces).
  const isNodeV = (v) => typeof nid(v) === 'number';
  const isElementV = (v) => isNodeV(v) && nType(v) === 1;
  const isDocumentV = (v) => v === document || (isNodeV(v) && nType(v) === 9);
  function sibling(node, dir, elementsOnly) {
    return wrap(H(dir > 0 ? 'nextSibling' : 'prevSibling', nid(node), elementsOnly));
  }
  class CharacterData extends Node {
    get data() { return this.textContent; }
    set data(v) { this.textContent = v; }
    get length() { return this.data.length; }
    remove() { const p = this.parentNode; if (p) p.removeChild(this); }
  }
  class Text extends CharacterData { get nodeName() { return '#text'; } get wholeText() { return this.data; } }
  class Comment extends CharacterData { get nodeName() { return '#comment'; } }
  // Never created in HTML documents, but polyfills patch their prototypes.
  class CDATASection extends Text { get nodeName() { return '#cdata-section'; } }
  class ProcessingInstruction extends CharacterData { get target() { return ''; } }
  class DocumentType extends Node {
    get nodeName() { return H('name', me(this)); }
    get name() { return this.nodeName; }
    get publicId() { return (H('doctypeIds', me(this)) || [''])[0]; }
    get systemId() { return (H('doctypeIds', me(this)) || ['', ''])[1]; }
    remove() { const p = this.parentNode; if (p) p.removeChild(this); }
  }

  // Mixin: ParentNode / ChildNode.
  const parentNodeMixin = {
    get children() { return liveHTMLCollection(this, 'children', () => nKids(this).filter((n) => nType(n) === 1)); },
    get firstElementChild() { return wrap(H('firstChild', me(this), true)); },
    get lastElementChild() { return wrap(H('lastChild', me(this), true)); },
    get childElementCount() { return nKids(this).filter((n) => nType(n) === 1).length; },
    querySelector(s) { return qsa(this, s, 'querySelector')[0] || null; },
    querySelectorAll(s) { return nodeList(qsa(this, s, 'querySelectorAll')); },
    getElementsByTagName(t) { t = String(t); const sel = t === '*' ? '*' : t.replace(/[^\w-]/g, ''); return liveHTMLCollection(this, 'tag:' + t, () => (sel ? qsa(this, sel) : [])); },
    getElementsByClassName(c) {
      c = String(c);
      const names = c.trim().split(/[\t\n\f\r ]+/).filter(Boolean);
      return liveHTMLCollection(this, 'class:' + c, () => (names.length ? qsa(this, names.map((n) => '.' + CSS.escape(n)).join('')) : []));
    },
    append(...nodes) { for (const n of nodes) insert(this, toNode(n), null); },
    prepend(...nodes) { const f = wrap(H('firstChild', me(this))); for (const n of nodes) insert(this, toNode(n), f); },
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
  // The properties a CSSStyleDeclaration names (CSSOM §6.7: each
  // property's camel-cased attribute, its webkit-cased one for `-webkit-`
  // properties, and its dashed one), as Chrome lists them: feature
  // detection (`'transform' in el.style`) finds these, and other names are
  // plain JS properties of the object (`style[undefined] = v` sets none).
  const CSS_PROPERTY_ATTRIBUTES =
    'accentColor additiveSymbols alignContent alignItems alignSelf alignmentBaseline all anchorName anchorScope '
    + 'animation animationComposition animationDelay animationDirection animationDuration animationFillMode '
    + 'animationIterationCount animationName animationPlayState animationRange animationRangeEnd animationRangeStart '
    + 'animationTimeline animationTimingFunction animationTrigger appRegion appearance ascentOverride aspectRatio '
    + 'backdropFilter backfaceVisibility background backgroundAttachment backgroundBlendMode backgroundClip '
    + 'backgroundColor backgroundImage backgroundOrigin backgroundPosition backgroundPositionX backgroundPositionY '
    + 'backgroundRepeat backgroundSize basePalette baselineShift baselineSource blockSize border borderBlock '
    + 'borderBlockColor borderBlockEnd borderBlockEndColor borderBlockEndStyle borderBlockEndWidth borderBlockStart '
    + 'borderBlockStartColor borderBlockStartStyle borderBlockStartWidth borderBlockStyle borderBlockWidth '
    + 'borderBottom borderBottomColor borderBottomLeftRadius borderBottomRightRadius borderBottomStyle '
    + 'borderBottomWidth borderCollapse borderColor borderEndEndRadius borderEndStartRadius borderImage '
    + 'borderImageOutset borderImageRepeat borderImageSlice borderImageSource borderImageWidth borderInline '
    + 'borderInlineColor borderInlineEnd borderInlineEndColor borderInlineEndStyle borderInlineEndWidth '
    + 'borderInlineStart borderInlineStartColor borderInlineStartStyle borderInlineStartWidth borderInlineStyle '
    + 'borderInlineWidth borderLeft borderLeftColor borderLeftStyle borderLeftWidth borderRadius borderRight '
    + 'borderRightColor borderRightStyle borderRightWidth borderShape borderSpacing borderStartEndRadius '
    + 'borderStartStartRadius borderStyle borderTop borderTopColor borderTopLeftRadius borderTopRightRadius '
    + 'borderTopStyle borderTopWidth borderWidth bottom boxDecorationBreak boxShadow boxSizing breakAfter breakBefore '
    + 'breakInside bufferedRendering captionSide caretAnimation caretColor caretShape clear clip clipPath clipRule '
    + 'color colorInterpolation colorInterpolationFilters colorRendering colorScheme columnCount columnFill columnGap '
    + 'columnHeight columnRule columnRuleBreak columnRuleColor columnRuleInset columnRuleInsetCap '
    + 'columnRuleInsetCapEnd columnRuleInsetCapStart columnRuleInsetEnd columnRuleInsetJunction '
    + 'columnRuleInsetJunctionEnd columnRuleInsetJunctionStart columnRuleInsetStart columnRuleStyle '
    + 'columnRuleVisibilityItems columnRuleWidth columnSpan columnWidth columnWrap columns contain '
    + 'containIntrinsicBlockSize containIntrinsicHeight containIntrinsicInlineSize containIntrinsicSize '
    + 'containIntrinsicWidth container containerName containerType content contentVisibility cornerBlockEndShape '
    + 'cornerBlockStartShape cornerBottomLeftShape cornerBottomRightShape cornerBottomShape cornerEndEndShape '
    + 'cornerEndStartShape cornerInlineEndShape cornerInlineStartShape cornerLeftShape cornerRightShape cornerShape '
    + 'cornerStartEndShape cornerStartStartShape cornerTopLeftShape cornerTopRightShape cornerTopShape '
    + 'counterIncrement counterReset counterSet cursor cx cy d descentOverride direction display dominantBaseline '
    + 'dynamicRangeLimit emptyCells fallback fieldSizing fill fillOpacity fillRule filter flex flexBasis '
    + 'flexDirection flexFlow flexGrow flexLineCount flexShrink flexWrap floodColor floodOpacity font fontDisplay '
    + 'fontFamily fontFeatureSettings fontKerning fontLanguageOverride fontOpticalSizing fontPalette fontSize '
    + 'fontSizeAdjust fontStretch fontStyle fontSynthesis fontSynthesisSmallCaps fontSynthesisStyle '
    + 'fontSynthesisWeight fontVariant fontVariantAlternates fontVariantCaps fontVariantEastAsian fontVariantEmoji '
    + 'fontVariantLigatures fontVariantNumeric fontVariantPosition fontVariationSettings fontWeight forcedColorAdjust '
    + 'frameSizing gap grid gridArea gridAutoColumns gridAutoFlow gridAutoRows gridColumn gridColumnEnd gridColumnGap '
    + 'gridColumnStart gridGap gridRow gridRowEnd gridRowGap gridRowStart gridTemplate gridTemplateAreas '
    + 'gridTemplateColumns gridTemplateRows height hyphenateCharacter hyphenateLimitChars hyphens imageOrientation '
    + 'imageRendering inherits initialLetter initialValue inlineSize inset insetBlock insetBlockEnd insetBlockStart '
    + 'insetInline insetInlineEnd insetInlineStart interactivity interestDelay interestDelayEnd interestDelayStart '
    + 'interpolateSize isolation justifyContent justifyItems justifySelf left letterSpacing lightingColor lineBreak '
    + 'lineGapOverride lineHeight listStyle listStyleImage listStylePosition listStyleType margin marginBlock '
    + 'marginBlockEnd marginBlockStart marginBottom marginInline marginInlineEnd marginInlineStart marginLeft '
    + 'marginRight marginTop marginTrim marker markerEnd markerMid markerStart mask maskClip maskComposite maskImage '
    + 'maskMode maskOrigin maskPosition maskRepeat maskSize maskType mathDepth mathShift mathStyle maxBlockSize '
    + 'maxHeight maxInlineSize maxWidth minBlockSize minHeight minInlineSize minWidth mixBlendMode navigation '
    + 'negative objectFit objectPosition objectViewBox offset offsetAnchor offsetDistance offsetPath offsetPosition '
    + 'offsetRotate opacity order orphans outline outlineColor outlineOffset outlineStyle outlineWidth overflow '
    + 'overflowAnchor overflowBlock overflowClipMargin overflowInline overflowWrap overflowX overflowY overlay '
    + 'overrideColors overscrollBehavior overscrollBehaviorBlock overscrollBehaviorInline overscrollBehaviorX '
    + 'overscrollBehaviorY pad padding paddingBlock paddingBlockEnd paddingBlockStart paddingBottom paddingInline '
    + 'paddingInlineEnd paddingInlineStart paddingLeft paddingRight paddingTop page pageBreakAfter pageBreakBefore '
    + 'pageBreakInside pageMarginSafety pageOrientation paintOrder perspective perspectiveOrigin placeContent '
    + 'placeItems placeSelf pointerEvents position positionAnchor positionArea positionTry positionTryFallbacks '
    + 'positionTryOrder positionVisibility prefix printColorAdjust quotes r range readingFlow readingOrder resize '
    + 'result right rotate rowGap rowRule rowRuleBreak rowRuleColor rowRuleInset rowRuleInsetCap rowRuleInsetCapEnd '
    + 'rowRuleInsetCapStart rowRuleInsetEnd rowRuleInsetJunction rowRuleInsetJunctionEnd rowRuleInsetJunctionStart '
    + 'rowRuleInsetStart rowRuleStyle rowRuleVisibilityItems rowRuleWidth rubyAlign rubyOverhang rubyPosition rule '
    + 'ruleBreak ruleColor ruleInset ruleInsetCap ruleInsetEnd ruleInsetJunction ruleInsetStart ruleOverlap ruleStyle '
    + 'ruleVisibilityItems ruleWidth rx ry scale scrollAxisLock scrollBehavior scrollInitialTarget scrollMargin '
    + 'scrollMarginBlock scrollMarginBlockEnd scrollMarginBlockStart scrollMarginBottom scrollMarginInline '
    + 'scrollMarginInlineEnd scrollMarginInlineStart scrollMarginLeft scrollMarginRight scrollMarginTop '
    + 'scrollMarkerGroup scrollPadding scrollPaddingBlock scrollPaddingBlockEnd scrollPaddingBlockStart '
    + 'scrollPaddingBottom scrollPaddingInline scrollPaddingInlineEnd scrollPaddingInlineStart scrollPaddingLeft '
    + 'scrollPaddingRight scrollPaddingTop scrollSnapAlign scrollSnapStop scrollSnapType scrollTargetGroup '
    + 'scrollTimeline scrollTimelineAxis scrollTimelineName scrollbarColor scrollbarGutter scrollbarWidth '
    + 'shapeImageThreshold shapeMargin shapeOutside shapeRendering size sizeAdjust speak speakAs src stopColor '
    + 'stopOpacity stroke strokeDasharray strokeDashoffset strokeLinecap strokeLinejoin strokeMiterlimit '
    + 'strokeOpacity strokeWidth suffix symbols syntax system tabSize tableLayout textAlign textAlignLast textAnchor '
    + 'textAutospace textBox textBoxEdge textBoxTrim textCombineUpright textDecoration textDecorationColor '
    + 'textDecorationInset textDecorationLine textDecorationSkipInk textDecorationStyle textDecorationThickness '
    + 'textEmphasis textEmphasisColor textEmphasisPosition textEmphasisStyle textFit textIndent textJustify '
    + 'textOrientation textOverflow textRendering textShadow textSizeAdjust textSpacingTrim textTransform '
    + 'textUnderlineOffset textUnderlinePosition textWrap textWrapMode textWrapStyle timelineScope timelineTrigger '
    + 'timelineTriggerActivationRange timelineTriggerActivationRangeEnd timelineTriggerActivationRangeStart '
    + 'timelineTriggerActiveRange timelineTriggerActiveRangeEnd timelineTriggerActiveRangeStart timelineTriggerName '
    + 'timelineTriggerSource top touchAction transform transformBox transformOrigin transformStyle transition '
    + 'transitionBehavior transitionDelay transitionDuration transitionProperty transitionTimingFunction translate '
    + 'triggerScope types unicodeBidi unicodeRange userSelect vectorEffect verticalAlign viewTimeline '
    + 'viewTimelineAxis viewTimelineInset viewTimelineName viewTransitionClass viewTransitionGroup viewTransitionName '
    + 'viewTransitionScope visibility webkitAlignContent webkitAlignItems webkitAlignSelf webkitAnimation '
    + 'webkitAnimationDelay webkitAnimationDirection webkitAnimationDuration webkitAnimationFillMode '
    + 'webkitAnimationIterationCount webkitAnimationName webkitAnimationPlayState webkitAnimationTimingFunction '
    + 'webkitAppRegion webkitAppearance webkitBackfaceVisibility webkitBackgroundClip webkitBackgroundOrigin '
    + 'webkitBackgroundSize webkitBorderAfter webkitBorderAfterColor webkitBorderAfterStyle webkitBorderAfterWidth '
    + 'webkitBorderBefore webkitBorderBeforeColor webkitBorderBeforeStyle webkitBorderBeforeWidth '
    + 'webkitBorderBottomLeftRadius webkitBorderBottomRightRadius webkitBorderEnd webkitBorderEndColor '
    + 'webkitBorderEndStyle webkitBorderEndWidth webkitBorderHorizontalSpacing webkitBorderImage webkitBorderRadius '
    + 'webkitBorderStart webkitBorderStartColor webkitBorderStartStyle webkitBorderStartWidth '
    + 'webkitBorderTopLeftRadius webkitBorderTopRightRadius webkitBorderVerticalSpacing webkitBoxAlign '
    + 'webkitBoxDecorationBreak webkitBoxDirection webkitBoxFlex webkitBoxOrdinalGroup webkitBoxOrient webkitBoxPack '
    + 'webkitBoxReflect webkitBoxShadow webkitBoxSizing webkitClipPath webkitColumnBreakAfter webkitColumnBreakBefore '
    + 'webkitColumnBreakInside webkitColumnCount webkitColumnGap webkitColumnRule webkitColumnRuleColor '
    + 'webkitColumnRuleStyle webkitColumnRuleWidth webkitColumnSpan webkitColumnWidth webkitColumns webkitFilter '
    + 'webkitFlex webkitFlexBasis webkitFlexDirection webkitFlexFlow webkitFlexGrow webkitFlexShrink webkitFlexWrap '
    + 'webkitFontFeatureSettings webkitFontSmoothing webkitHyphenateCharacter webkitJustifyContent webkitLineBreak '
    + 'webkitLineClamp webkitLocale webkitLogicalHeight webkitLogicalWidth webkitMarginAfter webkitMarginBefore '
    + 'webkitMarginEnd webkitMarginStart webkitMask webkitMaskBoxImage webkitMaskBoxImageOutset '
    + 'webkitMaskBoxImageRepeat webkitMaskBoxImageSlice webkitMaskBoxImageSource webkitMaskBoxImageWidth '
    + 'webkitMaskClip webkitMaskComposite webkitMaskImage webkitMaskOrigin webkitMaskPosition webkitMaskPositionX '
    + 'webkitMaskPositionY webkitMaskRepeat webkitMaskSize webkitMaxLogicalHeight webkitMaxLogicalWidth '
    + 'webkitMinLogicalHeight webkitMinLogicalWidth webkitOpacity webkitOrder webkitPaddingAfter webkitPaddingBefore '
    + 'webkitPaddingEnd webkitPaddingStart webkitPerspective webkitPerspectiveOrigin webkitPerspectiveOriginX '
    + 'webkitPerspectiveOriginY webkitPrintColorAdjust webkitRtlOrdering webkitRubyPosition webkitShapeImageThreshold '
    + 'webkitShapeMargin webkitShapeOutside webkitTapHighlightColor webkitTextCombine webkitTextDecorationsInEffect '
    + 'webkitTextEmphasis webkitTextEmphasisColor webkitTextEmphasisPosition webkitTextEmphasisStyle '
    + 'webkitTextFillColor webkitTextOrientation webkitTextSecurity webkitTextSizeAdjust webkitTextStroke '
    + 'webkitTextStrokeColor webkitTextStrokeWidth webkitTransform webkitTransformOrigin webkitTransformOriginX '
    + 'webkitTransformOriginY webkitTransformOriginZ webkitTransformStyle webkitTransition webkitTransitionDelay '
    + 'webkitTransitionDuration webkitTransitionProperty webkitTransitionTimingFunction webkitUserDrag '
    + 'webkitUserModify webkitUserSelect webkitWritingMode whiteSpace whiteSpaceCollapse widows width willChange '
    + 'windowDrag wordBreak wordSpacing wordWrap writingMode x y zIndex zoom ';
  let cssPropertyNames = null;
  function isCssPropertyName(p) {
    if (!cssPropertyNames) {
      cssPropertyNames = new Set(['cssFloat', 'float']);
      for (const c of CSS_PROPERTY_ATTRIBUTES.split(' ')) {
        if (!c) continue;
        cssPropertyNames.add(c);
        cssPropertyNames.add(kebab(c));
        if (c.startsWith('webkit')) cssPropertyNames.add('W' + c.slice(1));
      }
    }
    return cssPropertyNames.has(p);
  }
  function parseStyle(el) {
    const m = new Map();
    for (const d of splitDecls(aGet(el, 'style') || '')) {
      const i = d.indexOf(':');
      if (i > 0) m.set(propName(d.slice(0, i).trim()), d.slice(i + 1).trim());
    }
    return m;
  }
  const styleText = (m) => [...m].map(([k, v]) => `${k}: ${v};`).join(' ');
  // Emptied, the attribute stays (`style=""`), as in Chrome.
  function writeStyle(el, m) {
    if (m.size || aGet(el, 'style') !== null) aSet(el, 'style', styleText(m));
  }
  // A property's name as declarations key it: custom properties keep
  // their case (CSS Variables §2: `--fooBar` and `--foobar` are two
  // properties), the others are ASCII case-insensitive.
  const propName = (k) => { k = String(k); return k.startsWith('--') ? k : k.toLowerCase(); };
  // A declaration list's parts: split at the semicolons outside strings,
  // brackets (`url(data:image/png;base64,…)`) and comments.
  function splitDecls(body) {
    if (body.includes('/*')) body = body.replace(/("(?:[^"\\]|\\[^])*"|'(?:[^'\\]|\\[^])*')|\/\*[^]*?(?:\*\/|$)/g, (_, str) => str || '');
    if (!/["'(\[{\\]/.test(body)) return body.split(';');
    const parts = [];
    let depth = 0, start = 0, q = null;
    for (let i = 0; i < body.length; i++) {
      const c = body[i];
      if (c === '\\') i++;
      else if (q) { if (c === q) q = null; }
      else if (c === '"' || c === "'") q = c;
      else if (c === '(' || c === '[' || c === '{') depth++;
      else if (c === ')' || c === ']' || c === '}') depth--;
      else if (c === ';' && depth <= 0) { parts.push(body.slice(start, i)); start = i + 1; }
    }
    parts.push(body.slice(start));
    return parts;
  }
  const IMPORTANT = /\s*!\s*important$/i;
  const withoutPriority = (v) => (v === undefined ? '' : v.replace(IMPORTANT, ''));
  // Sets or (with an empty value) removes one declaration of `el`'s.
  function setStyle(el, k, v, important) {
    // `undefined` is the text "undefined": no standard property takes it.
    if (v === undefined && !k.startsWith('--')) return;
    const m = parseStyle(el);
    v = v === null ? '' : String(v);
    if (v === '') { if (!m.delete(k)) return; } else m.set(k, v.trim() + (important ? ' !important' : ''));
    writeStyle(el, m);
  }
  // One declaration object per element (`el.style === el.style`, and
  // script's own properties on it stay).
  const inlineStyles = new WeakMap();
  function styleFor(el) {
    let st = inlineStyles.get(el);
    if (!st) inlineStyles.set(el, (st = newStyleFor(el)));
    return st;
  }
  function newStyleFor(el) {
    // Its target only gives it CSSStyleDeclaration's prototype (instanceof).
    return new Proxy(Object.create(CSSStyleDeclaration.prototype), {
      get(t, p) {
        if (typeof p !== 'string' || (p in Object.prototype && p !== 'constructor')) return t[p];
        switch (p) {
          case 'setProperty': return (k, v, prio) => {
            prio = prio === undefined || prio === null ? '' : String(prio).toLowerCase();
            if (prio === '' || prio === 'important') setStyle(el, propName(k), v, prio !== '');
          };
          case 'getPropertyValue': return (k) => withoutPriority(parseStyle(el).get(propName(k)));
          case 'getPropertyPriority': return (k) => (IMPORTANT.test(parseStyle(el).get(propName(k)) || '') ? 'important' : '');
          case 'removeProperty': return (k) => {
            k = propName(k);
            const v = withoutPriority(parseStyle(el).get(k));
            setStyle(el, k, '');
            return v;
          };
          case 'cssText': return styleText(parseStyle(el));
          case 'length': return parseStyle(el).size;
          case 'item': return (i) => [...parseStyle(el).keys()][i] || '';
          case 'parentRule': return null;
          default:
            if (isCssPropertyName(p)) return withoutPriority(parseStyle(el).get(kebab(p)));
            return /^\d+$/.test(p) ? [...parseStyle(el).keys()][+p] : t[p];
        }
      },
      has(t, p) { return typeof p === 'string' && (isCssPropertyName(p) || (/^\d+$/.test(p) && +p < parseStyle(el).size)) || p in t; },
      set(t, p, v) {
        if (typeof p !== 'string') return Reflect.set(t, p, v);
        if (p === 'cssText') { v = String(v);
          aSet(el, 'style', v);
          // A property given twice stays so: which value holds is the
          // cascade's to say (`-webkit-line-clamp: 4; -webkit-line-clamp: -1`).
          const m = parseStyle(el);
          if (splitDecls(v).filter((d) => d.indexOf(':') > 0).length === m.size) aSet(el, 'style', styleText(m));
          return true;
        }
        if (!isCssPropertyName(p)) return Reflect.set(t, p, v);
        setStyle(el, kebab(p), v);
        return true;
      },
    });
  }
  // getComputedStyle (CSSOM §9): a live, read-only declaration of the
  // resolved values the engine's style and layout give (ADR-0016). Without
  // a layout provider (unit tests) it falls back to the inline style; a
  // property the engine does not compute reads as its inline value or ''.
  function computedFor(el) {
    const read = () => {
      const a = H('computedStyle', nid(el));
      if (a === undefined) return parseStyle(el);
      const m = new Map();
      if (a) for (let i = 0; i < a.length; i += 2) m.set(a[i], a[i + 1]);
      return m;
    };
    // One property is asked of the host by name: the whole declaration
    // is hundreds of strings.
    const value = (k) => {
      const v = H('computedValue', nid(el), k);
      if (v === undefined) return withoutPriority(parseStyle(el).get(k));
      return v !== null ? v : el.isConnected ? withoutPriority(parseStyle(el).get(k)) : '';
    };
    const readOnly = (p) => { throw new DOMException(`Failed to execute '${p}' on 'CSSStyleDeclaration': These styles are computed, and therefore the '${p === 'setProperty' ? 'property' : p}' property is read-only.`, 'NoModificationAllowedError'); };
    return new Proxy(Object.create(CSSStyleDeclaration.prototype), {
      get(t, p) {
        if (typeof p !== 'string' || (p in Object.prototype && p !== 'constructor')) return t[p];
        switch (p) {
          case 'getPropertyValue': return (k) => value(propName(k));
          case 'getPropertyPriority': return () => '';
          case 'setProperty': return () => readOnly('setProperty');
          case 'removeProperty': return () => readOnly('removeProperty');
          case 'cssText': return '';
          case 'length': return read().size;
          case 'item': return (i) => [...read().keys()][i] || '';
          case 'parentRule': return null;
          default: return /^\d+$/.test(p) ? [...read().keys()][+p] : isCssPropertyName(p) ? value(kebab(p)) : t[p];
        }
      },
      has(t, p) { return typeof p === 'string' && (isCssPropertyName(p) || (/^\d+$/.test(p) && +p < read().size)) || p in t; },
      set(t, p, v) {
        if (typeof p === 'string' && isCssPropertyName(p)) readOnly(p);
        return Reflect.set(t, p, v);
      },
    });
  }
  class DOMTokenList {
    // `supported`: the attribute's supported tokens (DOM §7.1), lower case;
    // none for `classList`, whose `supports` then throws.
    constructor(el, attr, supported) { this[$$el] = el; this[$$attr] = attr; this[$$supported] = supported || null; }
    supports(t) {
      if (!this[$$supported]) throw new TypeError("Failed to execute 'supports' on 'DOMTokenList': DOMTokenList has no supported tokens.");
      return this[$$supported].includes(String(t).toLowerCase());
    }
    [$$get]() { return (aGet(this[$$el], this[$$attr]) || '').split(/\s+/).filter(Boolean); }
    [$$set](a) { aSet(this[$$el], this[$$attr], a.join(' ')); }
    get length() { return hm(this, $$get).call(this).length; }
    get value() { return aGet(this[$$el], this[$$attr]) || ''; }
    set value(v) { aSet(this[$$el], this[$$attr], String(v)); }
    item(i) { return hm(this, $$get).call(this)[i] || null; }
    contains(t) { return hm(this, $$get).call(this).includes(String(t)); }
    add(...ts) { const a = hm(this, $$get).call(this); for (const t of ts) if (!a.includes(String(t))) a.push(String(t)); hm(this, $$set).call(this, a); }
    remove(...ts) { const r = ts.map(String); hm(this, $$set).call(this, hm(this, $$get).call(this).filter((x) => !r.includes(x))); }
    toggle(t, force) {
      t = String(t);
      const has = this.contains(t);
      const want = force === undefined ? !has : !!force;
      if (want && !has) this.add(t); else if (!want && has) this.remove(t);
      return want;
    }
    replace(a, b) { const l = hm(this, $$get).call(this); const i = l.indexOf(String(a)); if (i < 0) return false; l[i] = String(b); hm(this, $$set).call(this, l); return true; }
    forEach(f, self) { hm(this, $$get).call(this).forEach(f, self); }
    toString() { return this.value; }
    [Symbol.iterator]() { return hm(this, $$get).call(this)[Symbol.iterator](); }
  }
  // Attributes that (re)start an image load or reset a canvas.
  function mediaAttr(el, n) {
    n = String(n).toLowerCase();
    if (n !== 'src' && n !== 'crossorigin' && n !== 'width' && n !== 'height') return;
    const name = H('name', nid(el));
    if (name === 'img' && (n === 'src' || n === 'crossorigin')) imageLoad(el);
    else if (name === 'canvas' && (n === 'width' || n === 'height')) canvasResized(el);
    else if ((name === 'video' || name === 'audio') && n === 'src') mediaLoad(el);
  }
  const camelToData = (p) => 'data-' + p.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
  const dataToCamel = (a) => a.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());

  // An element's boxes from the host (`geom`): null when it has none,
  // undefined when there is no layout.
  const geometry = (el) => (el.isConnected ? H('geom', nid(el)) : null);
  // One rounded member of `geometry(el)`: part 2 offset, 3 client, 4 scroll.
  const geometryPart = (el, part, i) => { const g = geometry(el); return g ? Math.round(g[part][i]) : 0; };
  // Attribute access for built-ins (DOM §4.9): never through an element's
  // own, overridable methods (Polymer's legacy elements define their own
  // `toggleAttribute`, ShadyDOM wraps `setAttribute`), as in Chrome, whose
  // reflected IDL attributes go straight to the element's attribute list.
  const aGet = (el, n) => H('getAttr', me(el), String(n));
  const aHas = (el, n) => aGet(el, n) !== null;
  function aSet(el, n, v) {
    const ce = ceObserves(el, n);
    const old = moShared.count || ce ? aGet(el, n) : null;
    H('setAttr', me(el), String(n), String(v));
    if (ce) ceCallback(el, 'attributeChangedCallback', [String(n).toLowerCase(), old, String(v), null]);
    if (moShared.count) moQueue('attributes', el, { attributeName: String(n).toLowerCase(), oldValue: old });
    if (/^(href|rel)$/i.test(n)) startLinkLoad(el);
    mediaAttr(el, n);
    handlerAttr(el, n, true);
    if (/^src$/i.test(n) && el.localName === 'iframe' && el.isConnected) jsUrlFrameLoads([el]);
  }
  function aRemove(el, n) {
    const ce = ceObserves(el, n);
    const held = attrCache.get(el)?.has(String(n).toLowerCase());
    const old = moShared.count || ce || held ? aGet(el, n) : null;
    H('removeAttr', me(el), String(n));
    if (held && old !== null) attrDetach(el, String(n).toLowerCase(), old);
    if (ce && old !== null) ceCallback(el, 'attributeChangedCallback', [String(n).toLowerCase(), old, null, null]);
    mediaAttr(el, n);
    handlerAttr(el, n, false);
    if (old !== null) moQueue('attributes', el, { attributeName: String(n).toLowerCase(), oldValue: old });
  }
  function aToggle(el, n, force) {
    const want = force === undefined ? !aHas(el, n) : !!force;
    if (want) aSet(el, n, ''); else aRemove(el, n);
    return want;
  }

  // ---- Attr and NamedNodeMap (DOM §4.9) ------------------------------------
  // An element keeps one Attr object per attribute (so `attributes.id ===
  // getAttributeNode('id')`); a removed attribute's Attr keeps its last
  // value and loses its owner. `element.attributes` is a live map read by
  // index or by name (jQuery 1.9 feature-tests `div.attributes[name]`).
  const attrState = new WeakMap(); // Attr → { el, name, value }
  const attrCache = new WeakMap(); // Element → Map(name → Attr)
  function attrFor(el, name) {
    let m = attrCache.get(el);
    if (!m) attrCache.set(el, (m = new Map()));
    let a = m.get(name);
    if (!a) {
      a = Object.create(Attr.prototype);
      attrState.set(a, { el, name, value: null });
      m.set(name, a);
    }
    return a;
  }
  const attrNode = (el, name) => (aGet(el, name) === null ? null : attrFor(el, name));
  function attrDetach(el, name, old) {
    const m = attrCache.get(el), a = m && m.get(name);
    if (!a) return;
    m.delete(name);
    Object.assign(attrState.get(a), { el: null, value: old });
  }
  function attrDetached(name, value) {
    const a = Object.create(Attr.prototype);
    attrState.set(a, { el: null, name, value });
    return a;
  }
  // Puts a detached Attr on `el` (setNamedItem / setAttributeNode); returns
  // the Attr it replaces, or null.
  function attrAttach(el, a, method) {
    const s = attrState.get(a);
    if (!s) throw new TypeError(`Failed to execute '${method}': parameter 1 is not of type 'Attr'.`);
    if (s.el === el) return a;
    if (s.el) throw domError('InUseAttributeError', `Failed to execute '${method}': The node provided is an attribute node that is already an attribute of another Element; attribute nodes must be explicitly cloned.`);
    const old = attrNode(el, s.name);
    const value = s.value ?? '';
    if (old) attrDetach(el, s.name, aGet(el, s.name));
    let m = attrCache.get(el);
    if (!m) attrCache.set(el, (m = new Map()));
    m.set(s.name, a);
    Object.assign(s, { el, value: null });
    aSet(el, s.name, value);
    return old;
  }
  class Attr extends Node {
    constructor() { throw new TypeError('Illegal constructor'); }
    get name() { return attrState.get(this).name; }
    get localName() { return this.name; }
    get nodeName() { return this.name; }
    get nodeType() { return 2; }
    get value() {
      const s = attrState.get(this);
      return s.el ? (aGet(s.el, s.name) ?? '') : (s.value ?? '');
    }
    set value(v) {
      const s = attrState.get(this);
      if (s.el) aSet(s.el, s.name, String(v)); else s.value = String(v);
    }
    get nodeValue() { return this.value; }
    set nodeValue(v) { this.value = v === null ? '' : v; }
    get textContent() { return this.value; }
    set textContent(v) { this.value = v === null ? '' : v; }
    get ownerElement() { return attrState.get(this).el; }
    get ownerDocument() { return document; }
    get specified() { return true; }
    get namespaceURI() { return null; }
    get prefix() { return null; }
    get parentNode() { return null; }
    get parentElement() { return null; }
    get firstChild() { return null; }
    get lastChild() { return null; }
    get previousSibling() { return null; }
    get nextSibling() { return null; }
    get isConnected() { return false; }
    hasChildNodes() { return false; }
    cloneNode() { return attrDetached(this.name, this.value); }
  }
  const nnmOwner = new WeakMap(); // NamedNodeMap → Element
  const nnmMaps = new WeakMap(); // Element → NamedNodeMap
  const nnmNames = (map) => {
    const a = H('attrs', idOf(nnmOwner.get(map))) || [];
    const out = [];
    for (let i = 0; i < a.length; i += 2) out.push(a[i]);
    return out;
  };
  class NamedNodeMap {
    constructor() { throw new TypeError('Illegal constructor'); }
    get length() { return nnmNames(this).length; }
    item(i) {
      const n = nnmNames(this)[Number(i) >>> 0];
      return n === undefined ? null : attrFor(nnmOwner.get(this), n);
    }
    getNamedItem(n) { return attrNode(nnmOwner.get(this), String(n).toLowerCase()); }
    getNamedItemNS(_, n) { return attrNode(nnmOwner.get(this), String(n)); }
    setNamedItem(a) { return attrAttach(nnmOwner.get(this), a, "setNamedItem' on 'NamedNodeMap"); }
    setNamedItemNS(a) { return attrAttach(nnmOwner.get(this), a, "setNamedItemNS' on 'NamedNodeMap"); }
    removeNamedItem(n) {
      const el = nnmOwner.get(this), name = String(n).toLowerCase();
      const a = attrNode(el, name);
      if (!a) throw domError('NotFoundError', `Failed to execute 'removeNamedItem' on 'NamedNodeMap': No item with name '${String(n)}' was found.`);
      attrFor(el, name);
      aRemove(el, name);
      return a;
    }
    removeNamedItemNS(_, n) { return this.removeNamedItem(n); }
    *[Symbol.iterator]() { const el = nnmOwner.get(this); for (const n of nnmNames(this)) yield attrFor(el, n); }
  }
  const isIndex = (k) => typeof k === 'string' && /^(0|[1-9]\d*)$/.test(k);
  // Named properties: attribute names not hidden by the prototype.
  const nnmNamed = (t, k) => typeof k === 'string' && !isIndex(k) && !(k in NamedNodeMap.prototype) && !Object.prototype.hasOwnProperty.call(t, k);
  function nnmFor(el) {
    let map = nnmMaps.get(el);
    if (map) return map;
    map = new Proxy(Object.create(NamedNodeMap.prototype), {
      get(t, k, r) {
        if (isIndex(k)) return r.item(Number(k)) ?? undefined;
        if (nnmNamed(t, k)) { const a = attrNode(el, k); if (a) return a; }
        return Reflect.get(t, k, r);
      },
      has(t, k) {
        if (isIndex(k)) return Number(k) < nnmNames(map).length;
        if (nnmNamed(t, k) && aGet(el, k) !== null) return true;
        return Reflect.has(t, k);
      },
      ownKeys(t) {
        const names = nnmNames(map);
        return [...names.map((_, i) => String(i)), ...names.filter((n) => nnmNamed(t, n)), ...Reflect.ownKeys(t)];
      },
      getOwnPropertyDescriptor(t, k) {
        if (isIndex(k)) {
          const a = map.item(Number(k));
          return a ? { value: a, writable: false, enumerable: true, configurable: true } : undefined;
        }
        if (nnmNamed(t, k)) {
          const a = attrNode(el, k);
          if (a) return { value: a, writable: false, enumerable: false, configurable: true };
        }
        return Reflect.getOwnPropertyDescriptor(t, k);
      },
    });
    nnmOwner.set(map, el);
    nnmMaps.set(el, map);
    return map;
  }
  for (const C of [Attr, NamedNodeMap]) {
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    Object.defineProperty(g, C.name, { value: C, writable: true, configurable: true, enumerable: false });
  }
  class Element extends Node {
    get nodeName() { return this.tagName; }
    get tagName() { const n = H('name', me(this)); return this instanceof SVGElement ? n : n.toUpperCase(); }
    get localName() { return H('name', me(this)); }
    get namespaceURI() { return 'http://www.w3.org/1999/xhtml'; }
    getAttribute(n) { return aGet(this, n); }
    setAttribute(n, v) { aSet(this, n, v); }
    removeAttribute(n) { aRemove(this, n); }
    hasAttribute(n) { return aHas(this, n); }
    toggleAttribute(n, force) { return aToggle(this, n, force); }
    getAttributeNS(_, n) { return aGet(this, n); }
    setAttributeNS(_, n, v) { aSet(this, n, v); }
    getAttributeNames() { return nnmNames(this.attributes); }
    get attributes() { return nnmFor(this); }
    get id() { return aGet(this, 'id') || ''; }
    set id(v) { aSet(this, 'id', v); }
    get className() { return aGet(this, 'class') || ''; }
    set className(v) { aSet(this, 'class', v); }
    get classList() { return new DOMTokenList(this, 'class'); }
    set classList(v) { aSet(this, 'class', String(v)); } // [PutForwards=value]
    get innerHTML() { return H('innerHTML', me(this)); }
    set innerHTML(v) {
      const gone = ceRemovalSet(this);
      moReplaceChildren(this, () => H('setInnerHTML', me(this), v === null ? '' : String(v)));
      ceDisconnected(gone);
      if (this.localName !== 'template') ceAfterParse(this);
      startLinkLoads(this);
      startImageLoads([this]);
    }
    get outerHTML() { return H('outerHTML', me(this)); }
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
      const r = H('matches', me(this), String(s));
      if (r === null) throw domError('SyntaxError', `${failed('matches', this)}'${s}' is not a valid selector.`);
      return r;
    }
    webkitMatchesSelector(s) { return this.matches(s); }
    closest(s) { for (let n = this; n && n.nodeType === 1; n = n.parentNode) if (n.matches(s)) return n; return null; }
    remove() { const p = this.parentNode; if (p) p.removeChild(this); }
    before(...nodes) { const p = this.parentNode; if (p) for (const n of nodes) insert(p, toNode(n), this); }
    after(...nodes) { const p = this.parentNode; if (p) { const r = this.nextSibling; for (const n of nodes) insert(p, toNode(n), r); } }
    replaceWith(...nodes) { const p = this.parentNode; if (p) { this.before(...nodes); p.removeChild(this); } }
    get style() { return styleFor(this); }
    set style(v) { aSet(this, 'style', String(v)); }
    // One DOMStringMap per element (HTML §3.2.6.6), as `el.dataset ===
    // el.dataset` in Chrome.
    get dataset() {
      const el = this;
      const known = datasets.get(el);
      if (known) return known;
      const map = new Proxy(Object.create(DOMStringMap.prototype), {
        // Symbols (Symbol.toStringTag) and prototype members come from
        // DOMStringMap.prototype.
        get(t, p) { if (typeof p !== 'string') return Reflect.get(t, p); const v = aGet(el, camelToData(p)); return v === null ? undefined : v; },
        set(_, p, v) { aSet(el, camelToData(String(p)), String(v)); return true; },
        deleteProperty(_, p) { aRemove(el, camelToData(String(p))); return true; },
        has(_, p) { return aHas(el, camelToData(String(p))); },
        ownKeys() { return el.getAttributeNames().filter((n) => n.startsWith('data-')).map(dataToCamel); },
        getOwnPropertyDescriptor(_, p) {
          const v = aGet(el, camelToData(String(p)));
          return v === null ? undefined : { value: v, enumerable: true, configurable: true, writable: true };
        },
      });
      datasets.set(el, map);
      return map;
    }
    get hidden() { return aHas(this, 'hidden'); }
    set hidden(v) { aToggle(this, 'hidden', !!v); }
    // CSSOM View §6 (FR-JS-5): geometry from the embedder's layout of
    // the current document, relative to the viewport.
    getClientRects() {
      const g = geometry(this);
      // Without layout (no embedder): one empty box for a connected element.
      if (g === undefined) return rectListOf(this.isConnected ? [new DOMRect()] : []);
      if (!g) return rectListOf([]);
      const out = [];
      for (let i = 0; i < g[0].length; i += 4) out.push(new DOMRect(g[0][i], g[0][i + 1], g[0][i + 2], g[0][i + 3]));
      return rectListOf(out);
    }
    getBoundingClientRect() {
      // The union of the boxes that are not empty; the first one when all
      // are (CSSOM View §6.1).
      const list = rectList(this.getClientRects());
      if (!list.length) return new DOMRect();
      const real = list.filter((r) => r.width !== 0 || r.height !== 0);
      if (!real.length) return list[0];
      const x = Math.min(...real.map((r) => r.left)), y = Math.min(...real.map((r) => r.top));
      return new DOMRect(x, y, Math.max(...real.map((r) => r.right)) - x, Math.max(...real.map((r) => r.bottom)) - y);
    }
    // CSSOM View §6.1 checkVisibility(): whether it has a box, outside
    // `content-visibility: hidden` subtrees, and optionally whether it is
    // transparent (`checkOpacity`) or `visibility`-hidden.
    checkVisibility(options) {
      const o = options && typeof options === 'object' ? options : {};
      const g = geometry(this);
      if (g === undefined) return this.isConnected;
      if (!g) return false;
      const value = (el, p) => H('computedValue', nid(el), p);
      for (let a = nParent(this); a && a.nodeType === 1; a = nParent(a)) {
        if (value(a, 'content-visibility') === 'hidden') return false;
      }
      if (o.checkOpacity || o.opacityProperty) {
        for (let a = this; a && a.nodeType === 1; a = nParent(a)) if (value(a, 'opacity') === '0') return false;
      }
      if ((o.checkVisibilityCSS || o.visibilityProperty) && value(this, 'visibility') !== 'visible') return false;
      return true;
    }
    get clientTop() { return geometryPart(this, 3, 1); }
    get clientLeft() { return geometryPart(this, 3, 0); }
    get clientWidth() { return geometryPart(this, 3, 2); }
    get clientHeight() { return geometryPart(this, 3, 3); }
    get scrollTop() { const g = geometry(this); return g ? g[4][1] : 0; }
    set scrollTop(v) { viewportScrolled(H('scrollSet', me(this), null, +v)); }
    get scrollLeft() { const g = geometry(this); return g ? g[4][0] : 0; }
    set scrollLeft(v) { viewportScrolled(H('scrollSet', me(this), +v, null)); }
    get scrollWidth() { return geometryPart(this, 4, 2); }
    get scrollHeight() { return geometryPart(this, 4, 3); }
    // CSSOM View §6.1 "scroll an element into view", instant: each scroll
    // container around it, then the viewport, brings it to the start
    // (`false` or `block: 'end'`: the end; 'center', 'nearest').
    scrollIntoView(arg) {
      if (!this.isConnected) return;
      const o = arg === false ? { block: 'end' } : arg !== null && typeof arg === 'object' ? arg : {};
      const block = ['start', 'center', 'end', 'nearest'].includes(o.block) ? o.block : 'start';
      const inline = ['start', 'center', 'end', 'nearest'].includes(o.inline) ? o.inline : 'nearest';
      const delta = (lo, hi, plo, phi, how) => {
        if (how === 'start') return lo - plo;
        if (how === 'end') return hi - phi;
        if (how === 'center') return (lo + hi) / 2 - (plo + phi) / 2;
        if (lo < plo && hi - lo <= phi - plo || hi > phi && hi - lo > phi - plo) return lo - plo;
        if (hi > phi || lo < plo) return hi - phi;
        return 0;
      };
      const root = document.documentElement;
      for (let p = this.parentElement; p && p !== root && p !== document.body; p = p.parentElement) {
        const cs = getComputedStyle(p);
        if (!/(auto|scroll|hidden)/.test(cs.overflowX + ' ' + cs.overflowY)) continue;
        if (p.scrollHeight <= p.clientHeight && p.scrollWidth <= p.clientWidth) continue;
        const r = this.getBoundingClientRect(), pr = p.getBoundingClientRect();
        const top = pr.top + p.clientTop, left = pr.left + p.clientLeft;
        p.scrollTo({
          left: p.scrollLeft + delta(r.left, r.right, left, left + p.clientWidth, inline),
          top: p.scrollTop + delta(r.top, r.bottom, top, top + p.clientHeight, block),
        });
      }
      const r = this.getBoundingClientRect();
      g.scrollBy({ left: delta(r.left, r.right, 0, g.innerWidth, inline), top: delta(r.top, r.bottom, 0, g.innerHeight, block) });
    }
    // CSSOM View §6: (x, y) or a ScrollToOptions dictionary; scrolling is
    // instant (`behavior` is ignored).
    scrollTo(x, y) {
      if (x !== null && typeof x === 'object') viewportScrolled(H('scrollSet', me(this), x.left === undefined ? null : +x.left, x.top === undefined ? null : +x.top));
      else if (x !== undefined) viewportScrolled(H('scrollSet', me(this), +x, +y || 0));
    }
    scroll(x, y) { this.scrollTo(x, y); }
    scrollBy(x, y) {
      const o = x !== null && typeof x === 'object' ? x : { left: +x || 0, top: +y || 0 };
      this.scrollTo({ left: this.scrollLeft + (+o.left || 0), top: this.scrollTop + (+o.top || 0) });
    }
    focus() {
      if (!this.isConnected) return;
      moveFocus(this);
      H('focus', me(this));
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
  class HTMLElement extends Element {
    // HTML §3.2.3 "HTML element constructors": `super()` from a custom
    // element class creates the element, or during an upgrade returns the
    // element being upgraded.
    constructor(id) {
      if (id !== undefined) { super(id); return; }
      const def = ceByCtor.get(new.target);
      if (!def) throw new TypeError("Failed to construct 'HTMLElement': Illegal constructor");
      const stack = def.construction;
      if (stack.length) {
        const el = stack[stack.length - 1];
        if (el === CE_ALREADY) throw domError('InvalidStateError', "Failed to construct 'HTMLElement': This instance is already constructed");
        stack[stack.length - 1] = CE_ALREADY;
        Object.setPrototypeOf(el, new.target.prototype);
        return el;
      }
      const made = H('create', def.localName);
      super(made);
      remember(made, this);
      this[CE] = { state: 'custom', def };
      if (def.isName) this[$$is] = def.isName;
    }
    // CSSOM View §7: integers, relative to the offset parent's padding edge.
    get offsetParent() { const g = geometry(this); return g ? wrap(g[1]) : null; }
    get offsetLeft() { return geometryPart(this, 2, 0); }
    get offsetTop() { return geometryPart(this, 2, 1); }
    get offsetWidth() { return geometryPart(this, 2, 2); }
    get offsetHeight() { return geometryPart(this, 2, 3); }
  }

  // Reflected attributes (HTML §2.6.1) common to all HTML elements; the
  // element-specific ones are on their interfaces, below.
  for (const a of ['title', 'lang', 'dir']) {
    Object.defineProperty(HTMLElement.prototype, a, {
      get() { return aGet(this, a) || ''; },
      set(v) { aSet(this, a, v); },
      configurable: true, enumerable: true,
    });
  }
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
    HTMLOptionElement: ['option'], HTMLOptGroupElement: ['optgroup'], HTMLFieldSetElement: ['fieldset'], HTMLLabelElement: ['label'],
    HTMLOutputElement: ['output'], HTMLMeterElement: ['meter'], HTMLProgressElement: ['progress'], HTMLDataElement: ['data'],
    HTMLObjectElement: ['object'], HTMLEmbedElement: ['embed'], HTMLMapElement: ['map'], HTMLBaseElement: ['base'],
    HTMLTitleElement: ['title'], HTMLTrackElement: ['track'], HTMLOListElement: ['ol'], HTMLMenuElement: ['menu'],
    HTMLHeadingElement: ['h1', 'h2', 'h3', 'h4', 'h5', 'h6'], HTMLPreElement: ['pre', 'listing', 'xmp'], HTMLBRElement: ['br'],
    HTMLHRElement: ['hr'], HTMLTableRowElement: ['tr'], HTMLTableCellElement: ['td', 'th'],
    HTMLTableSectionElement: ['thead', 'tbody', 'tfoot'], HTMLTableCaptionElement: ['caption'], HTMLTableColElement: ['col', 'colgroup'],
    HTMLLegendElement: ['legend'], HTMLDListElement: ['dl'], HTMLPictureElement: ['picture'], HTMLDialogElement: ['dialog'],
    HTMLDetailsElement: ['details'], HTMLQuoteElement: ['blockquote', 'q'], HTMLModElement: ['ins', 'del'], HTMLTimeElement: ['time'],
    HTMLDataListElement: ['datalist'], HTMLParamElement: ['param'], HTMLFontElement: ['font'], HTMLDirectoryElement: ['dir'],
    HTMLFrameElement: ['frame'], HTMLFrameSetElement: ['frameset'],
  })) {
    const cls = { [name]: class extends HTMLElement {} }[name];
    g[name] = cls;
    for (const t of tags) elementClasses[t] = cls;
  }
  // Element-specific reflected attributes, on the interfaces HTML defines
  // them on (a member on HTMLElement would be seen on every element, and
  // libraries such as polymer-resin decide how to sanitize a binding by
  // whether the property exists on a plain element).
  {
    const on = (names) => names.map((n) => g[n].prototype);
    const str = (a, protos) => {
      for (const p of protos) Object.defineProperty(p, a, { get() { return aGet(this, a) || ''; }, set(v) { aSet(this, a, v); }, configurable: true, enumerable: true });
    };
    const url = (a, protos) => {
      for (const p of protos) {
        Object.defineProperty(p, a, {
          get() { const v = aGet(this, a); return v === null ? '' : H('resolve', v) || v; },
          set(v) { aSet(this, a, v); },
          configurable: true, enumerable: true,
        });
      }
    };
    const bool = (a, protos) => {
      const attr = a.toLowerCase();
      for (const p of protos) Object.defineProperty(p, a, { get() { return aHas(this, attr); }, set(v) { aToggle(this, attr, !!v); }, configurable: true, enumerable: true });
    };
    str('name', on(['HTMLAnchorElement', 'HTMLButtonElement', 'HTMLFieldSetElement', 'HTMLFormElement', 'HTMLIFrameElement', 'HTMLImageElement', 'HTMLInputElement',
      'HTMLMapElement', 'HTMLMetaElement', 'HTMLObjectElement', 'HTMLOutputElement', 'HTMLParamElement', 'HTMLSelectElement', 'HTMLTextAreaElement', 'HTMLEmbedElement']));
    str('type', on(['HTMLAnchorElement', 'HTMLButtonElement', 'HTMLEmbedElement', 'HTMLInputElement', 'HTMLLinkElement', 'HTMLObjectElement', 'HTMLOListElement',
      'HTMLScriptElement', 'HTMLSourceElement', 'HTMLStyleElement', 'HTMLUListElement', 'HTMLLIElement', 'HTMLMenuElement', 'HTMLParamElement']));
    for (const [n, t] of [['HTMLSelectElement', () => 'select-one'], ['HTMLTextAreaElement', () => 'textarea'], ['HTMLOutputElement', () => 'output'], ['HTMLFieldSetElement', () => 'fieldset']]) {
      Object.defineProperty(g[n].prototype, 'type', {
        get() { return n === 'HTMLSelectElement' && aHas(this, 'multiple') ? 'select-multiple' : t(); },
        configurable: true, enumerable: true,
      });
    }
    str('alt', on(['HTMLAreaElement', 'HTMLImageElement', 'HTMLInputElement']));
    str('srcdoc', on(['HTMLIFrameElement']));
    str('placeholder', on(['HTMLInputElement', 'HTMLTextAreaElement']));
    str('rel', on(['HTMLAnchorElement', 'HTMLAreaElement', 'HTMLLinkElement']));
    str('target', on(['HTMLAnchorElement', 'HTMLAreaElement', 'HTMLBaseElement', 'HTMLFormElement']));
    str('method', on(['HTMLFormElement']));
    str('content', on(['HTMLMetaElement']));
    str('charset', on(['HTMLScriptElement']));
    str('media', on(['HTMLLinkElement', 'HTMLMetaElement', 'HTMLSourceElement', 'HTMLStyleElement']));
    // A label's `htmlFor` reflects `for` (HTML §4.10.4).
    if (g.HTMLLabelElement) {
      Object.defineProperty(g.HTMLLabelElement.prototype, 'htmlFor', { get() { return aGet(this, 'for') || ''; }, set(v) { aSet(this, 'for', v); }, configurable: true, enumerable: true });
    }
    url('action', on(['HTMLFormElement']));
    url('src', on(['HTMLEmbedElement', 'HTMLIFrameElement', 'HTMLImageElement', 'HTMLInputElement', 'HTMLScriptElement', 'HTMLSourceElement', 'HTMLTrackElement',
      'HTMLVideoElement', 'HTMLAudioElement']));
    url('href', on(['HTMLAnchorElement', 'HTMLAreaElement', 'HTMLBaseElement', 'HTMLLinkElement']));
    bool('disabled', on(['HTMLButtonElement', 'HTMLFieldSetElement', 'HTMLInputElement', 'HTMLLinkElement', 'HTMLOptGroupElement', 'HTMLOptionElement',
      'HTMLSelectElement', 'HTMLStyleElement', 'HTMLTextAreaElement']));
    bool('checked', on(['HTMLInputElement']));
    bool('selected', on(['HTMLOptionElement']));
    bool('required', on(['HTMLInputElement', 'HTMLSelectElement', 'HTMLTextAreaElement']));
    bool('readOnly', on(['HTMLInputElement', 'HTMLTextAreaElement']));
    bool('multiple', on(['HTMLInputElement', 'HTMLSelectElement']));
    for (const p of on(['HTMLScriptElement'])) {
      Object.defineProperty(p, 'async', {
        get() { return forceAsync.has(this) || aHas(this, 'async'); },
        set(v) { forceAsync.delete(this); aToggle(this, 'async', !!v); H('scriptOrdered', nid(this), !v); },
        configurable: true, enumerable: true,
      });
      // HTML §4.12.1: the script types this browser runs.
      Object.defineProperty(p.constructor, 'supports', {
        value: function supports(type) { return ['classic', 'module', 'importmap', 'speculationrules'].includes(String(type)); },
        writable: true, configurable: true, enumerable: true,
      });
    }
    bool('defer', on(['HTMLScriptElement']));
    bool('noModule', on(['HTMLScriptElement']));
    for (const p of on(['HTMLButtonElement', 'HTMLDataElement', 'HTMLInputElement', 'HTMLLIElement', 'HTMLMeterElement', 'HTMLOptionElement', 'HTMLOutputElement',
      'HTMLParamElement', 'HTMLProgressElement', 'HTMLSelectElement', 'HTMLTextAreaElement'])) {
      Object.defineProperty(p, 'value', {
        get() { return this.localName === 'textarea' ? this.textContent : aGet(this, 'value') || (this.localName === 'option' ? this.textContent : ''); },
        set(v) { if (this.localName === 'textarea') this.textContent = v; else aSet(this, 'value', v); },
        configurable: true, enumerable: true,
      });
    }
    // Token-list attributes ([PutForwards=value]) with their supported
    // tokens (HTML §4.8.5 `sandbox`, §4.6.7 link types).
    const tokens = (prop, attr, protos, supported) => {
      for (const p of protos) {
        Object.defineProperty(p, prop, {
          get() { return new DOMTokenList(this, attr, supported); },
          set(v) { aSet(this, attr, v); },
          configurable: true, enumerable: true,
        });
      }
    };
    tokens('sandbox', 'sandbox', on(['HTMLIFrameElement']), ['allow-downloads', 'allow-forms', 'allow-modals', 'allow-orientation-lock', 'allow-pointer-lock',
      'allow-popups', 'allow-popups-to-escape-sandbox', 'allow-presentation', 'allow-same-origin', 'allow-scripts',
      'allow-storage-access-by-user-activation', 'allow-top-navigation', 'allow-top-navigation-by-user-activation', 'allow-top-navigation-to-custom-protocols']);
    tokens('relList', 'rel', on(['HTMLLinkElement']), ['alternate', 'dns-prefetch', 'icon', 'manifest', 'modulepreload', 'next', 'preconnect', 'prefetch',
      'preload', 'stylesheet']);
    tokens('relList', 'rel', on(['HTMLAnchorElement', 'HTMLAreaElement', 'HTMLFormElement']), ['noopener', 'noreferrer', 'opener']);
    for (const p of on(['HTMLAnchorElement', 'HTMLOptionElement', 'HTMLScriptElement', 'HTMLTitleElement'])) {
      Object.defineProperty(p, 'text', { get() { return this.textContent; }, set(v) { this.textContent = v; }, configurable: true, enumerable: true });
    }
    // The rest of HTML's reflected attributes (§2.6.1), by interface:
    // `name`, with the content attribute after `=` when it is not the
    // lower-case name, and the kind after `:` — none a string, `n` a string
    // where null is written as '', `b` a boolean, `u` a URL, `U` a URL that
    // is the document's when empty, `+d` an unsigned long with default d,
    // `^d` the same where zero is written as d too, `-d` a long with default
    // d, `len` a length (-1 when absent, IndexSizeError for a negative),
    // else the name of an enumeration below.
    const REFERRER = ['', ['no-referrer', 'no-referrer-when-downgrade', 'same-origin', 'origin', 'strict-origin', 'origin-when-cross-origin', 'strict-origin-when-cross-origin', 'unsafe-url'], ''];
    const ENCTYPES = ['application/x-www-form-urlencoded', 'multipart/form-data', 'text/plain'];
    // [value with no attribute, the known values, value for any other].
    const enums = {
      referrer: REFERRER, referrerNull: REFERRER, // a script's removes the attribute for null
      method: ['get', ['get', 'post', 'dialog'], 'get'], formMethod: ['', ['get', 'post', 'dialog'], 'get'],
      enctype: [ENCTYPES[0], ENCTYPES, ENCTYPES[0]], formEnctype: ['', ENCTYPES, ENCTYPES[0]],
      onOff: ['on', ['on', 'off'], 'on'], loading: ['auto', ['lazy', 'eager'], 'auto'], decoding: ['auto', ['sync', 'async', 'auto'], 'auto'],
      priority: ['auto', ['high', 'low', 'auto'], 'auto'], cors: [null, ['anonymous', 'use-credentials'], 'anonymous'],
      popover: ['toggle', ['toggle', 'show', 'hide'], 'toggle'], button: ['submit', ['submit', 'reset', 'button'], 'submit'],
      as: ['', ['fetch', 'font', 'image', 'script', 'style', 'track'], ''], scope: ['', ['row', 'col', 'rowgroup', 'colgroup'], ''],
      input: ['text', ('hidden text search tel url email password date month week time datetime-local number range color checkbox radio file submit image reset button').split(' '), 'text'],
      track: ['subtitles', ['subtitles', 'captions', 'descriptions', 'chapters', 'metadata'], 'metadata'],
    };
    const integer = (v) => { const m = /^[ \t\n\f\r]*([+-]?\d+)/.exec(v === null ? '' : v); return m ? +m[1] : null; };
    const inRange = (v, lo) => { const n = integer(v); return n !== null && n >= lo && n <= 0x7fffffff ? n : null; };
    const kindOf = (kind, attr, prop, name) => {
      if (kind === '' || kind === 'n') return [(el) => aGet(el, attr) || '', (el, v) => aSet(el, attr, kind && v === null ? '' : String(v))];
      if (kind === 'b') return [(el) => aHas(el, attr), (el, v) => aToggle(el, attr, !!v)];
      if (kind === 'u' || kind === 'U') {
        return [(el) => {
          const v = aGet(el, attr);
          if (kind === 'U' && !v) return document.URL;
          return v === null ? '' : H('resolve', v) || v;
        }, (el, v) => aSet(el, attr, String(v))];
      }
      if (kind[0] === '+' || kind[0] === '^') {
        const d = +kind.slice(1), lo = kind[0] === '^' ? 1 : 0;
        return [(el) => { const n = inRange(aGet(el, attr), lo); return n === null ? d : n; },
          (el, v) => { v >>>= 0; aSet(el, attr, String(v > 0x7fffffff || v < lo ? d : v)); }];
      }
      if (kind[0] === '-') {
        return [(el) => { const n = integer(aGet(el, attr)); return n === null || Math.abs(n) > 0x7fffffff ? +kind.slice(1) : n; },
          (el, v) => aSet(el, attr, String(v | 0))];
      }
      if (kind === 'len') {
        return [(el) => { const n = inRange(aGet(el, attr), 0); return n === null ? -1 : n; }, (el, v) => {
          v |= 0;
          if (v < 0) throw new DOMException(`Failed to set the '${prop}' property on '${name}': The value provided (${v}) is negative.`, 'IndexSizeError');
          aSet(el, attr, String(v));
        }];
      }
      const [missing, known, other] = enums[kind];
      return [(el) => {
        let v = aGet(el, attr);
        if (v === null) return missing;
        v = v.toLowerCase();
        return known.includes(v) ? v : other;
      }, (el, v) => { if (v === null && (kind === 'cors' || kind === 'referrerNull')) aRemove(el, attr); else aSet(el, attr, String(v)); }];
    };
    const reflected = {
      Anchor: 'charset coords download hrefTranslate hreflang ping referrerPolicy:referrer rev shape',
      Area: 'coords download noHref:b ping referrerPolicy:referrer shape',
      BR: 'clear', Body: 'aLink:n background bgColor:n link:n text:n vLink:n',
      Button: 'formAction:U formEnctype:formEnctype formMethod:formMethod formNoValidate:b formTarget popoverTargetAction:popover type:button',
      DList: 'compact:b', Directory: 'compact:b', Details: 'name open:b', Dialog: 'open:b', Div: 'align',
      Embed: 'align height width', Font: 'color:n face size',
      Form: 'acceptCharset=accept-charset encoding=enctype:enctype enctype:enctype noValidate:b rel method:method action:U autocomplete:onOff',
      Frame: 'frameBorder longDesc:u marginHeight:n marginWidth:n name noResize:b scrolling src:u', FrameSet: 'cols rows',
      HR: 'align color noShade:b size width', Heading: 'align', Html: 'version',
      IFrame: 'align allow allowFullscreen:b frameBorder height longDesc:u marginHeight:n marginWidth:n referrerPolicy:referrer scrolling width',
      Image: 'align border:n hspace:+0 longDesc:u lowsrc:u vspace:+0 decoding:decoding fetchPriority:priority isMap:b loading:loading referrerPolicy:referrer sizes srcset useMap',
      Input: 'accept align defaultChecked=checked:b defaultValue=value dirName formAction:U formEnctype:formEnctype formMethod:formMethod formNoValidate:b formTarget '
        + 'incremental:b max maxLength:len min minLength:len pattern popoverTargetAction:popover step type:input useMap webkitdirectory:b',
      LI: 'value:-0', Legend: 'align',
      Link: 'as:as charset crossOrigin:cors fetchPriority:priority hreflang imageSizes imageSrcset integrity referrerPolicy:referrer rev target',
      Menu: 'compact:b', Meta: 'httpEquiv=http-equiv scheme', Mod: 'cite:u dateTime', OList: 'compact:b reversed:b start:-1',
      Object: 'align archive border:n code codeBase:u codeType data:u declare:b height hspace:+0 standby useMap vspace:+0 width',
      OptGroup: 'label', Paragraph: 'align', Param: 'valueType', Pre: 'width:-0', Quote: 'cite:u',
      Script: 'crossOrigin:cors event fetchPriority:priority htmlFor=for integrity referrerPolicy:referrerNull',
      Select: 'size:+0', Source: 'height:+0 width:+0', TableCaption: 'align',
      TableCell: 'abbr align axis bgColor:n ch=char chOff=charoff headers height noWrap:b scope:scope vAlign width',
      TableCol: 'align ch=char chOff=charoff vAlign width',
      Table: 'align bgColor:n border cellPadding:n cellSpacing:n frame rules summary width',
      TableRow: 'align bgColor:n ch=char chOff=charoff vAlign', TableSection: 'align ch=char chOff=charoff vAlign',
      TextArea: 'cols:^20 dirName maxLength:len minLength:len rows:^2 wrap', Time: 'dateTime',
      Track: 'default:b kind:track label srclang', UList: 'compact:b',
    };
    const define = (p, name, get, set) => {
      const d = { get: { [name]() { return get(this); } }[name], set: { [name](v) { set(this, v); } }[name], configurable: true, enumerable: true };
      Object.defineProperty(p, name, d);
    };
    for (const [short, list] of Object.entries(reflected)) {
      const name = `HTML${short}Element`;
      for (const item of list.split(' ')) {
        const [, prop, attr, kind = ''] = /^(\w+)(?:=([\w-]+))?(?::(.+))?$/.exec(item);
        define(g[name].prototype, prop, ...kindOf(kind, attr || prop.toLowerCase(), prop, name));
      }
    }
    // Clamped to a range when read (HTML §4.9.11, §4.9.4).
    const clamped = (name, prop, lo, hi) => define(g[name].prototype, prop, (el) => {
      const n = inRange(aGet(el, prop.toLowerCase()), 0);
      return n === null ? 1 : Math.min(Math.max(n, lo), hi);
    }, (el, v) => { v >>>= 0; aSet(el, prop.toLowerCase(), String(v > 0x7fffffff ? 1 : v)); });
    clamped('HTMLTableCellElement', 'colSpan', 1, 1000);
    clamped('HTMLTableCellElement', 'rowSpan', 0, 65534);
    clamped('HTMLTableColElement', 'span', 1, 1000);
    // An input's size may not be zero (HTML §4.10.5.3.4).
    define(g.HTMLInputElement.prototype, 'size', (el) => inRange(aGet(el, 'size'), 1) || 20, (el, v) => {
      v >>>= 0;
      if (v === 0) throw new DOMException("Failed to set the 'size' property on 'HTMLInputElement': The value provided is 0, which is an invalid size.", 'IndexSizeError');
      aSet(el, 'size', String(v > 0x7fffffff ? 20 : v));
    });
    // A text area's default value is its text.
    define(g.HTMLTextAreaElement.prototype, 'defaultValue', (el) => el.textContent, (el, v) => { el.textContent = v; });
  }
  // The form owner of a form control (HTML §4.10.17.3): the form its `form`
  // attribute names, else its nearest form ancestor.
  for (const cls of [g.HTMLInputElement, g.HTMLButtonElement, g.HTMLSelectElement, g.HTMLTextAreaElement, g.HTMLFieldSetElement, g.HTMLOutputElement, g.HTMLObjectElement]) {
    Object.defineProperty(cls.prototype, 'form', {
      get() {
        const id = aGet(this, 'form');
        if (id !== null) {
          const f = this.isConnected ? document.getElementById(id) : null;
          return f && f.localName === 'form' ? f : null;
        }
        return this.closest('form');
      },
      enumerable: true,
      configurable: true,
    });
  }
  // Set below: whether a form's controls are valid, firing `invalid` on
  // those that are not (for `requestSubmit`).
  let formValidates = () => true;
  // Constraint validation (HTML §4.10.20.3): `validity` (one live
  // ValidityState per element), `willValidate`, `validationMessage`,
  // `setCustomValidity`, `checkValidity`/`reportValidity` (firing a
  // cancelable `invalid`; no bubble UI), on controls and on forms. Google's
  // sign-in reads `validity.badInput` in its "Next" handler.
  {
    const custom = new WeakMap();
    const states = new WeakMap();
    const inputType = (el) => {
      const t = (aGet(el, 'type') || '').toLowerCase();
      return /^(hidden|text|search|tel|url|email|password|date|month|week|time|datetime-local|number|range|color|checkbox|radio|file|submit|image|reset|button)$/.test(t) ? t : 'text';
    };
    const valueOf = (el) => (el.localName === 'textarea' ? el.value : aGet(el, 'value') || '');
    const selectOptions = (el) => qsa(el, 'option');
    // The selected option of a single select: the last with `selected`,
    // else the first that is not disabled (HTML §4.10.7 "selectedness").
    const selectedOptions = (el) => list(H('selectedOptions', nid(el)));
    const optionValue = (o) => { const v = aGet(o, 'value'); return v === null ? o.textContent.replace(/\s+/g, ' ').trim() : v; };
    // Barred from constraint validation (HTML §4.10.20.2 and the
    // per-element rules): disabled, read-only text controls, hidden,
    // reset and button inputs, non-submit buttons, inside a datalist;
    // fieldset, output and object never validate.
    const candidate = (el) => {
      const n = el.localName;
      if (!/^(input|select|textarea|button)$/.test(n)) return false;
      if (aHas(el, 'disabled') || (el.closest('fieldset[disabled]') && !inFirstLegend(el))) return false;
      if (el.closest('datalist')) return false;
      if (n === 'input') {
        const t = inputType(el);
        if (t === 'hidden' || t === 'reset' || t === 'button') return false;
        if (aHas(el, 'readonly') && !/^(checkbox|radio|file|color|range|submit|image)$/.test(t)) return false;
      }
      if (n === 'textarea' && aHas(el, 'readonly')) return false;
      if (n === 'button') { const t = (aGet(el, 'type') || 'submit').toLowerCase(); if (t === 'reset' || t === 'button') return false; }
      return true;
    };
    const inFirstLegend = (el) => {
      const fs = el.closest('fieldset[disabled]');
      const legend = fs && [...fs.children].find((c) => c.localName === 'legend');
      return !!(legend && legend.contains(el));
    };
    const emailRe = /^[a-zA-Z0-9.!#$%&'*+/=?^_`{|}~-]+@[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?(?:\.[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)*$/;
    const num = (s) => (s !== null && /^-?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?$/.test(s.trim()) && s.trim() === s ? parseFloat(s) : null);
    const textLike = (t) => /^(text|search|tel|url|email|password)$/.test(t);
    // Each flag, computed from the element's state now.
    const flags = (el) => {
      const f = { valueMissing: false, typeMismatch: false, patternMismatch: false, tooLong: false, tooShort: false,
        rangeUnderflow: false, rangeOverflow: false, stepMismatch: false, badInput: false, customError: false };
      if (!candidate(el)) return f;
      f.customError = !!custom.get(el);
      const n = el.localName;
      const required = aHas(el, 'required');
      if (n === 'select') {
        if (required) {
          const sel = selectedOptions(el);
          const opts = selectOptions(el);
          const size = parseInt(aGet(el, 'size') || '', 10);
          const placeholder = !aHas(el, 'multiple') && !(size > 1) && opts[0] && opts[0].parentNode === el && optionValue(opts[0]) === '' ? opts[0] : null;
          f.valueMissing = sel.length === 0 || (sel.length === 1 && sel[0] === placeholder);
        }
        return f;
      }
      if (n === 'textarea') {
        f.valueMissing = required && valueOf(el) === '';
        return f;
      }
      if (n !== 'input') return f;
      const t = inputType(el);
      const v = valueOf(el);
      if (t === 'checkbox') { f.valueMissing = required && !aHas(el, 'checked'); return f; }
      if (t === 'radio') {
        const name = aGet(el, 'name');
        const group = name ? qsa(el.form || nRoot(el, false), 'input').filter((r) => inputType(r) === 'radio' && aGet(r, 'name') === name && r.form === el.form) : [el];
        f.valueMissing = group.some((r) => aHas(r, 'required')) && !group.some((r) => aHas(r, 'checked'));
        return f;
      }
      if (t === 'submit' || t === 'image' || t === 'range' || t === 'color') return f;
      f.valueMissing = required && v === '';
      if (v === '') return f;
      if (t === 'email') {
        const parts = aHas(el, 'multiple') ? v.split(',').map((s) => s.trim()) : [v];
        f.typeMismatch = parts.some((p) => !emailRe.test(p));
      } else if (t === 'url') {
        try { new URL(v); } catch (e) { f.typeMismatch = true; }
      }
      const pattern = aGet(el, 'pattern');
      if (pattern !== null && textLike(t)) {
        let re = null;
        try { re = new RegExp('^(?:' + pattern + ')$', 'v'); } catch (e) { try { re = new RegExp('^(?:' + pattern + ')$', 'u'); } catch (e2) { re = null; } }
        if (re) {
          const vals = t === 'email' && aHas(el, 'multiple') ? v.split(',').map((s) => s.trim()) : [v];
          f.patternMismatch = vals.some((x) => !re.test(x));
        }
      }
      if (t === 'number') {
        const x = num(v);
        if (x === null) { f.badInput = true; return f; }
        const min = num(aGet(el, 'min'));
        const max = num(aGet(el, 'max'));
        if (min !== null && x < min) f.rangeUnderflow = true;
        if (max !== null && x > max) f.rangeOverflow = true;
        const stepAttr = aGet(el, 'step');
        if (!(stepAttr && stepAttr.toLowerCase() === 'any')) {
          const s = num(stepAttr);
          const step = s !== null && s > 0 ? s : 1;
          // The step base (HTML §4.10.5.3.8): `min`, else the `value`
          // attribute (the default value), else zero.
          const dflt = num(aGet(el, 'value'));
          const base = min !== null ? min : dflt !== null ? dflt : 0;
          const q = (x - base) / step;
          if (Math.abs(q - Math.round(q)) > 1e-9) f.stepMismatch = true;
        }
      }
      return f;
    };
    class ValidityState {
      constructor() { throw new TypeError('Illegal constructor'); }
      get valid() { const f = flags(this[$$el]); return !Object.keys(f).some((k) => f[k]); }
    }
    for (const k of ['valueMissing', 'typeMismatch', 'patternMismatch', 'tooLong', 'tooShort', 'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError']) {
      Object.defineProperty(ValidityState.prototype, k, { get() { return flags(this[$$el])[k]; }, configurable: true, enumerable: true });
    }
    Object.defineProperty(ValidityState.prototype, 'valid', { enumerable: true });
    Object.defineProperty(ValidityState.prototype, Symbol.toStringTag, { value: 'ValidityState', configurable: true });
    g.ValidityState = ValidityState;
    Object.defineProperty(g, 'ValidityState', { enumerable: false });
    const validityOf = (el) => {
      let v = states.get(el);
      if (!v) { v = Object.create(ValidityState.prototype); Object.defineProperty(v, $$el, { value: el }); states.set(el, v); }
      return v;
    };
    const invalid = (el) => candidate(el) && !validityOf(el).valid;
    // Chrome's messages for the common cases.
    const message = (el) => {
      if (!candidate(el)) return '';
      const f = flags(el);
      if (f.customError) return custom.get(el);
      const t = el.localName === 'input' ? inputType(el) : el.localName;
      if (f.valueMissing) {
        if (t === 'checkbox') return 'Please check this box if you want to proceed.';
        if (t === 'radio') return 'Please select one of these options.';
        if (t === 'select') return 'Please select an item in the list.';
        if (t === 'file') return 'Please select a file.';
        return 'Please fill out this field.';
      }
      if (f.typeMismatch) {
        if (t === 'url') return 'Please enter a URL.';
        const v = valueOf(el);
        const at = v.indexOf('@');
        if (at < 0) return "Please include an '@' in the email address. '" + v + "' is missing an '@'.";
        if (at === 0) return "Please enter a part followed by '@'. '" + v + "' is incomplete.";
        if (at === v.length - 1) return "Please enter a part following '@'. '" + v + "' is incomplete.";
        return 'Please enter an email address.';
      }
      if (f.badInput) return 'Please enter a number.';
      if (f.patternMismatch) return 'Please match the requested format.';
      if (f.rangeUnderflow) return 'Value must be greater than or equal to ' + aGet(el, 'min') + '.';
      if (f.rangeOverflow) return 'Value must be less than or equal to ' + aGet(el, 'max') + '.';
      if (f.stepMismatch) return 'Please enter a valid value.';
      return '';
    };
    const check = (el) => {
      if (!invalid(el)) return true;
      firePlatformEvent(el, 'invalid', { cancelable: true });
      return false;
    };
    const controls = ['HTMLInputElement', 'HTMLSelectElement', 'HTMLTextAreaElement', 'HTMLButtonElement', 'HTMLFieldSetElement', 'HTMLOutputElement', 'HTMLObjectElement'];
    for (const name of controls) {
      const p = g[name].prototype;
      Object.defineProperties(p, {
        validity: { get() { return validityOf(this); }, configurable: true, enumerable: true },
        willValidate: { get() { return candidate(this); }, configurable: true, enumerable: true },
        validationMessage: { get() { return message(this); }, configurable: true, enumerable: true },
        checkValidity: { value: function checkValidity() { return check(this); }, writable: true, configurable: true, enumerable: true },
        reportValidity: { value: function reportValidity() { return check(this); }, writable: true, configurable: true, enumerable: true },
        setCustomValidity: { value: function setCustomValidity(m) {
          if (arguments.length < 1) throw new TypeError("Failed to execute 'setCustomValidity' on '" + name + "': 1 argument required, but only 0 present.");
          custom.set(this, String(m));
        }, writable: true, configurable: true, enumerable: true },
      });
    }
    // A form's controls in tree order (its descendants and those whose
    // `form` attribute names it).
    const formControls = (form) => {
      const id = aGet(form, 'id');
      const scope = nRoot(form, false);
      return qsa(scope, 'input,select,textarea,button').filter((c) => c.form === form || (!id && form.contains(c) && !aHas(c, 'form')));
    };
    const checkForm = (form) => {
      let ok = true;
      for (const c of formControls(form)) if (!check(c)) ok = false;
      return ok;
    };
    Object.defineProperties(g.HTMLFormElement.prototype, {
      checkValidity: { value: function checkValidity() { return checkForm(this); }, writable: true, configurable: true, enumerable: true },
      reportValidity: { value: function reportValidity() { return checkForm(this); }, writable: true, configurable: true, enumerable: true },
    });
    formValidates = checkForm;
  }
  // Text control selection (HTML §4.10.20): tracked per element; the
  // embedder's caret is not mirrored, so it defaults to the value's end.
  for (const cls of [g.HTMLInputElement, g.HTMLTextAreaElement]) {
    const sel = (el) => {
      const n = el.value.length;
      const s = el[$$sel] || [n, n, 'none'];
      return [Math.min(s[0], n), Math.min(s[1], n), s[2]];
    };
    Object.defineProperties(cls.prototype, {
      selectionStart: { get() { return sel(this)[0]; }, set(v) { const s = sel(this); this[$$sel] = [v >>> 0, Math.max(v >>> 0, s[1]), s[2]]; }, configurable: true },
      selectionEnd: { get() { return sel(this)[1]; }, set(v) { const s = sel(this); this[$$sel] = [Math.min(s[0], v >>> 0), v >>> 0, s[2]]; }, configurable: true },
      selectionDirection: { get() { return sel(this)[2]; }, set(v) { const s = sel(this); this[$$sel] = [s[0], s[1], String(v)]; }, configurable: true },
    });
    Object.assign(cls.prototype, {
      setSelectionRange(a, b, dir) { a >>>= 0; b >>>= 0; this[$$sel] = [Math.min(a, b), b, dir || 'none']; },
      select() { this[$$sel] = [0, this.value.length, 'none']; },
      setRangeText(text, start, end) {
        const [s0, e0] = sel(this);
        const a = start === undefined ? s0 : start, b = end === undefined ? e0 : end;
        const v = this.value;
        this.value = v.slice(0, a) + text + v.slice(b);
        this[$$sel] = [a + String(text).length, a + String(text).length, 'none'];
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
    const src = aGet(el, 'src');
    const old = imgStates.get(el);
    const cors = aGet(el, 'crossorigin') !== null;
    if (old && old.src === src && old.cors === cors) return old;
    const st = { src, cors, status: 'none', w: 0, h: 0, url: '', waiters: [] };
    imgStates.set(el, st);
    H('imgDrop', nid(el));
    const finish = (r) => {
      if (imgStates.get(el) !== st) return; // superseded by a new src
      if (r) { st.status = 'ok'; st.w = r[0]; st.h = r[1]; } else st.status = 'error';
      const waiters = st.waiters.splice(0);
      firePlatformEvent(el, r ? 'load' : 'error');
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
      addTimer(() => finish(b ? H('imgBytes', nid(el), bytesToStr(b[$$bytes])) : null), 0, [], false);
      return st;
    }
    const id = H('imgStart', u.href, cors);
    whenArrived(id, () => finish(id === null ? null : H('imgTake', nid(el), id)));
    return st;
  }
  // For canvas.js: the state of an image, starting its load if needed.
  const imageState = (el) => imgStates.get(el) || imageLoad(el);
  // Images that script put into the document start loading (HTML
  // §4.8.4.3.4 "update the image data" on insertion): the host decodes
  // them and hands the pixels to the engine to paint. Parsed images are
  // the engine's own.
  function startImageLoads(nodes) {
    for (const n of nodes) {
      if (!n || n.nodeType !== 1) continue;
      if (n.localName === 'img' && aHas(n, 'src') && !imgStates.has(n)) imageLoad(n);
      for (const el of qsa(n, 'img[src]')) if (!imgStates.has(el)) imageLoad(el);
    }
  }
  // HTML §4.8.5 "iframe post-connection steps": a frame inserted into a
  // document that has a browsing context (this page's, or a frame's whose
  // document script reaches) with no `src`, or `about:blank`, gets its
  // blank document at once, and its `load` event fires before the
  // insertion returns. Frames with a URL load later (the engine fires their
  // `load`); inert documents' frames load nothing.
  const liveDocuments = new WeakSet();
  let noteChildFrames = null; // (see `namedProperties`)
  function blankFrameLoads(nodes, parent) {
    let frames = null;
    for (const n of nodes) {
      if (!n || n.nodeType !== 1) continue;
      const found = n.localName === 'iframe' ? [n] : qsa(n, 'iframe');
      if (found.length) (frames || (frames = [])).push(...found);
    }
    if (!frames) return;
    const root = nRoot(parent, true);
    if (root !== document && !liveDocuments.has(root)) return;
    if (root === document && noteChildFrames) noteChildFrames(frames);
    for (const f of frames) {
      if (!blankFrame(f)) continue;
      if (sandboxedOrigin(f)) sandboxedBlanks.add(f); else sandboxedBlanks.delete(f);
      firePlatformEvent(f, 'load');
    }
    jsUrlFrameLoads(frames);
  }
  // A frame whose `src` is a `javascript:` URL (HTML §7.4.6 "evaluate a
  // javascript: URL"), `srcdoc` aside: as a task, the URL's script runs
  // in the frame's initial about:blank window; a string result becomes
  // the frame's document (its URL stays about:blank), and the frame
  // fires `load`.
  const jsUrl = (el) => !aHas(el, 'srcdoc') && /^[\t\n\f\r ]*javascript:/i.test(aGet(el, 'src') || '');
  function jsUrlFrameLoads(frames) {
    if (!world) return;
    for (const f of frames) {
      if (!jsUrl(f)) continue;
      const src = aGet(f, 'src');
      addTimer(() => {
        if (!f.isConnected || aGet(f, 'src') !== src || !jsUrl(f)) return;
        const w = realmFrameWindow(f);
        const r = w && frameRealms.get(f);
        if (!r || r.closed || H('scriptsBlocked', nid(w.document))) return;
        let code = src.replace(/^[\t\n\f\r ]*javascript:/i, '');
        try { code = decodeURIComponent(code.replace(/%(?![0-9a-fA-F]{2})/g, '%25')); } catch (e) { /* bytes that are not UTF-8: as written */ }
        r.jsUrl(code);
      }, 0, [], false);
    }
  }
  const imgProto = g.HTMLImageElement.prototype;
  const imgNatural = (el, i) => { const st = imageState(el); return st.status === 'ok' ? (i ? st.h : st.w) : 0; };
  // A reflected unsigned long is at most 2³¹−1, else its default (HTML §2.6.1).
  const setSize = (el, attr, v, dflt = 0) => { v >>>= 0; aSet(el, attr, String(v > 0x7fffffff ? dflt : v)); };
  const imgSize = (el, attr, i) => {
    const v = parseInt(aGet(el, attr), 10);
    return Number.isFinite(v) && v >= 0 ? v : imgNatural(el, i);
  };
  Object.defineProperties(imgProto, {
    complete: { get() { const s = imageState(this).status; return s !== 'loading'; }, configurable: true, enumerable: true },
    naturalWidth: { get() { return imgNatural(this, 0); }, configurable: true, enumerable: true },
    naturalHeight: { get() { return imgNatural(this, 1); }, configurable: true, enumerable: true },
    width: { get() { return imgSize(this, 'width', 0); }, set(v) { setSize(this, 'width', v); }, configurable: true, enumerable: true },
    height: { get() { return imgSize(this, 'height', 1); }, set(v) { setSize(this, 'height', v); }, configurable: true, enumerable: true },
    currentSrc: { get() { const st = imageState(this); return st.status === 'ok' ? st.url : ''; }, configurable: true, enumerable: true },
    crossOrigin: {
      get() { const v = aGet(this, 'crossorigin'); return v === null ? null : v.toLowerCase() === 'use-credentials' ? 'use-credentials' : 'anonymous'; },
      set(v) { if (v === null || v === undefined) aRemove(this, 'crossorigin'); else aSet(this, 'crossorigin', v); },
      configurable: true, enumerable: true,
    },
    x: { get() { return 0; }, configurable: true, enumerable: true },
    y: { get() { return 0; }, configurable: true, enumerable: true },
  });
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
      get() { return this[$$h] && this[$$h][n] || null; },
      set(f) { (this[$$h] || (this[$$h] = Object.create(null)))[n] = typeof f === 'function' ? f : null; if (f) imageState(this); },
      configurable: true,
      enumerable: true,
    });
  }

  // ---- <video> and <audio> (HTML §4.8.11) ----------------------------------------------
  // Media elements. With the embedder's players (FR-MEDIA-2), a <video>
  // plays MP4/H.264: the host opens a player for the chosen source, and a
  // watcher mirrors its state into events (loadedmetadata … canplaythrough,
  // play/playing/pause/ended, timeupdate, seeking/seeked). Without players
  // (workers, or <audio>), every source fails as unsupported: the load
  // algorithm runs (loadstart, then error with MEDIA_ERR_SRC_NOT_SUPPORTED)
  // and `play()` rejects with NotSupportedError.
  class MediaError {
    get code() { return this[$$code]; }
    get message() { return this[$$msg]; }
  }
  Object.assign(MediaError, { MEDIA_ERR_ABORTED: 1, MEDIA_ERR_NETWORK: 2, MEDIA_ERR_DECODE: 3, MEDIA_ERR_SRC_NOT_SUPPORTED: 4 });
  for (const [k, v] of Object.entries(MediaError)) Object.defineProperty(MediaError.prototype, k, { value: v, enumerable: true });
  // `dataset`'s interface (HTML §3.2.6.6): not constructible by script.
  const DOMStringMap = { DOMStringMap: function () { throw new TypeError("Failed to construct 'DOMStringMap': Illegal constructor"); } }.DOMStringMap;
  Object.defineProperty(DOMStringMap.prototype, Symbol.toStringTag, { value: 'DOMStringMap', configurable: true });
  Object.defineProperty(g, 'DOMStringMap', { value: DOMStringMap, writable: true, configurable: true, enumerable: false });
  const datasets = new WeakMap();
  class TimeRanges {
    get length() { return (this[$$r] || []).length; }
    start(i) {
      const r = this[$$r] || [];
      if (!(i >>> 0 < r.length)) throw domError('IndexSizeError', `Failed to execute 'start' on 'TimeRanges': The index provided (${i >>> 0}) is greater than or equal to the maximum bound (${r.length}).`);
      return r[i >>> 0][0];
    }
    end(i) {
      const r = this[$$r] || [];
      if (!(i >>> 0 < r.length)) throw domError('IndexSizeError', `Failed to execute 'end' on 'TimeRanges': The index provided (${i >>> 0}) is greater than or equal to the maximum bound (${r.length}).`);
      return r[i >>> 0][1];
    }
  }
  // A TimeRanges of [start, end] pairs, or of the host's flat list.
  const timeRanges = (pairs) => {
    const t = Object.create(TimeRanges.prototype);
    Object.defineProperty(t, $$r, { value: pairs });
    return t;
  };
  const flatRanges = (flat) => { const out = []; for (let i = 0; flat && i + 1 < flat.length; i += 2) out.push([flat[i], flat[i + 1]]); return out; };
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
  // User activation (HTML §6.4): whether the user has used the window
  // (a click, a key), and until when the last use counts as a gesture
  // (Chrome's 5 s). As in Chrome a use counts for every window of this
  // origin in the page, and opening a window uses it up for all.
  // A window made later (a frame's is when script first reaches it)
  // starts as the others are.
  let [stickyActivation, activeUntil] = (world && world.activation) || [false, -Infinity];
  const pageNow = () => (world && world.now ? world.now() : vnow); // one clock for all windows
  const activated = (on) => {
    if (on) stickyActivation = true;
    activeUntil = on ? pageNow() + 5000 : -Infinity;
  };
  const activateAll = (on) => {
    if (!world) activated(on);
    else for (const r of world.realms.values()) r.activated(on);
    if (world) world.activation = [stickyActivation, activeUntil];
  };
  // Chrome's autoplay policy (Autoplay Policy Detection; Chrome's
  // AutoplayPolicy::IsDocumentAllowedToPlay): media may play with sound
  // once the user has interacted with the page, or on a site with high
  // media engagement. A new profile has no engagement yet, so Chrome
  // seeds it with a preloaded list of sites where people usually play
  // media (YouTube among them): there a video starts with sound unasked.
  const mediaLog = H('apiLog') ? {} : null;
  const mayPlayWithSound = () => stickyActivation || H('highMediaEngagement');
  function mediaState(el) {
    let st = mediaStates.get(el);
    if (!st) {
      st = { network: 0, error: null, paused: true, time: 0, volume: 1, muted: aHas(el, 'muted'), rate: 1, defaultRate: 1, pending: [], gen: 0, currentSrc: '' };
      mediaStates.set(el, st);
    }
    return st;
  }
  const fireMedia = (el, type) => {
    if (mediaLog && (type !== 'timeupdate' || Date.now() - (mediaLog.last || 0) >= 2000) && type !== 'progress') {
      if (type === 'timeupdate') mediaLog.last = Date.now();
      H('log', 'info', `[media] event ${type} t=${el.currentTime} ready=${el.readyState}`);
    }
    return firePlatformEvent(el, type);
  };
  // Opens the player for the source the load algorithm chose.
  function openPlayer(el, autoplay) {
    const st = mediaState(el);
    st.deferred = false;
    // play() during the load (§4.8.11.8: `paused` is already false)
    // starts the player as soon as it has data, as autoplay does.
    if (!H('mediaOpen', nid(el), st.src, autoplay || !st.paused, aHas(el, 'loop'))) return false;
    st.attached = true;
    H('mediaVolume', nid(el), st.volume, st.muted);
    watchMedia(el);
    return true;
  }
  // The load algorithm for media elements the parser created, as their
  // insertion would have started it (§4.8.11.5).
  function startParserMedia() {
    for (const el of document.querySelectorAll('video, audio')) {
      const st = mediaState(el);
      if (st.network === 0 && st.gen === 0 && (aHas(el, 'src') || el.querySelector('source'))) mediaLoad(el);
    }
  }
  // The player's state: [readyState, currentTime, duration, videoWidth,
  // videoHeight, paused, ended, seeking, error], or null without one.
  const playerStatus = (el) => (el.localName === 'video' || el.localName === 'audio' ? H('mediaStatus', nid(el)) : null);
  // Tells the player the element's volume and muted state.
  const sendVolume = (el) => { const st = mediaState(el); if (st.attached) H('mediaVolume', nid(el), st.volume, st.muted); };
  // A player opened for this element (by script, or by the engine for a
  // parser-inserted <video src>).
  function attachedStatus(el) {
    const st = mediaState(el);
    const s = playerStatus(el);
    if (s && !st.attached) {
      st.attached = true;
      if (st.network === 0) { st.network = 2; addTimer(() => fireMedia(el, 'loadstart'), 0, [], false); }
      st.paused = s[5];
      H('mediaVolume', nid(el), st.volume, st.muted);
      watchMedia(el);
    }
    return s;
  }
  // Mirrors a player's state changes into the media events (HTML
  // §4.8.11.7–9), polling while it loads, plays or seeks.
  const watched = new Set();
  // Often enough for prompt events (timeupdate is every 250 ms); a
  // shorter tick only burns time while a video plays.
  const MEDIA_TICK = 50;
  let mediaTimer = false;
  function watchMedia(el) {
    watched.add(el);
    if (mediaTimer) return;
    mediaTimer = true;
    addTimer(mediaTick, MEDIA_TICK, [], false);
  }
  function mediaTick() {
    mediaTimer = false;
    for (const el of [...watched]) {
      const st = mediaState(el);
      const s = st.attached ? playerStatus(el) : null;
      if (!s) { watched.delete(el); continue; }
      const [ready, time, , , , paused, ended, seeking, error] = s;
      const was = st.ready || 0;
      if (error !== null && !st.error) {
        const err = Object.create(MediaError.prototype);
        Object.defineProperties(err, { [$$code]: { value: /^(network|HTTP)/.test(error) ? 2 : 4 }, [$$msg]: { value: 'MEDIA_ELEMENT_ERROR: ' + error } });
        st.error = err;
        st.network = 3;
        for (const p of st.pending.splice(0)) p.reject(domError('NotSupportedError', 'The element has no supported sources.'));
        fireMedia(el, 'error');
        watched.delete(el);
        continue;
      }
      st.ready = ready;
      // The duration changed after the metadata (a MediaSource's).
      if (was >= 1 && ready >= 1 && s[2] !== st.dur && !(Number.isNaN(s[2]) && Number.isNaN(st.dur))) fireMedia(el, 'durationchange');
      st.dur = s[2];
      // Playback ran out of data (§4.8.11.7): `waiting`, then `canplay`
      // and `playing` again once there is more.
      if (was >= 3 && ready < 3 && !st.paused && !ended && !seeking) { fireMedia(el, 'waiting'); st.playingDue = true; }
      if (st.source && ready >= 1 && vnow - (st.lastProgress || 0) >= 350) { st.lastProgress = vnow; fireMedia(el, 'progress'); }
      // Chrome's order: … loadedmetadata, progress, suspend (the whole file
      // is fetched), loadeddata, canplay, play, playing, canplaythrough.
      if (was < 1 && ready >= 1) {
        for (const t of ['durationchange', 'resize', 'loadedmetadata', 'progress', 'suspend']) fireMedia(el, t);
        st.network = 1;
      }
      if (was < 2 && ready >= 2) fireMedia(el, 'loadeddata');
      if (was < 3 && ready >= 3) { fireMedia(el, 'canplay'); if (!st.paused) st.playingDue = true; }
      // Playback started by the player itself (autoplay).
      // Autoplay (§4.8.11.8): playback starts once there is enough data.
      if (!paused && st.paused && ready >= 3) { st.paused = false; fireMedia(el, 'play'); st.playingDue = true; }
      if (st.playingDue && !st.paused && ready >= 3 && !seeking && !st.seekingFired) {
        st.playingDue = false;
        fireMedia(el, 'playing');
        for (const p of st.pending.splice(0)) p.resolve();
      }
      if (was < 4 && ready >= 4) fireMedia(el, 'canplaythrough');
      // A seek ends (HTML §4.8.11.9 steps 12–17) after its `seeking`
      // event, once there is a frame at the new position: Chrome fires
      // `seeked` when its pipeline has data there, so a seek into a
      // stream not appended yet waits for the append.
      if (st.seekingFired && st.seekingSent && !seeking && ready >= 2) {
        st.seekingFired = false;
        fireMedia(el, 'timeupdate');
        fireMedia(el, 'seeked');
        st.lastUpdate = vnow;
      }
      if (st.playingDue && !st.paused && ready >= 3 && !seeking) {
        st.playingDue = false;
        fireMedia(el, 'playing');
        for (const p of st.pending.splice(0)) p.resolve();
      }
      if (!st.paused && !paused && vnow - (st.lastUpdate || 0) >= 250) { st.lastUpdate = vnow; fireMedia(el, 'timeupdate'); }
      if (ended && !st.endedFired) {
        st.endedFired = true;
        st.paused = true;
        fireMedia(el, 'timeupdate');
        fireMedia(el, 'pause');
        fireMedia(el, 'ended');
      }
      if (!ended) st.endedFired = false;
      const idle = st.paused && ready >= 4 && !seeking && !st.seekingFired && !st.source;
      if (idle) watched.delete(el);
      void time;
    }
    if (watched.size) { mediaTimer = true; addTimer(mediaTick, MEDIA_TICK, [], false); }
  }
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
    if (st.source) detachSource(el);
    if (st.attached) { H('mediaClose', nid(el)); st.attached = false; st.ready = 0; }
    st.network = 3; // NETWORK_NO_SOURCE until a source is chosen
    const srcAttr = aGet(el, 'src');
    const source = srcAttr === null ? Array.from(el.children).find((c) => H('name', nid(c)) === 'source' && aGet(c, 'src')) : null;
    if (srcAttr === null && !source) {
      // No source: NETWORK_NO_SOURCE until the stable state, then empty.
      nativeThen.call(resolvedPromise, () => { if (st.gen === gen) st.network = 0; });
      return;
    }
    const raw = srcAttr !== null ? srcAttr : aGet(source, 'src');
    nativeThen.call(resolvedPromise, () => {
      if (st.gen !== gen) return;
      let abs = '';
      try { abs = raw === '' ? '' : String(H('resolve', raw) || ''); } catch (e) { abs = ''; }
      st.currentSrc = abs;
      st.network = 2;
      addTimer(() => {
        if (st.gen !== gen) return;
        fireMedia(el, 'loadstart');
        // A MediaSource's object URL (MSE §2.4.1).
        if (abs && blobUrls.get(abs) instanceof MediaSource && H('mediaSupported')) {
          attachSource(el, blobUrls.get(abs), aHas(el, 'autoplay') && (st.muted || mayPlayWithSound()));
          return;
        }
        if (abs && (el.localName === 'video' || el.localName === 'audio') && H('mediaSupported')) {
          st.src = abs;
          const autoplay = aHas(el, 'autoplay') && (st.muted || mayPlayWithSound());
          // preload="none": nothing is fetched until play() (§4.8.11.5).
          if (el.preload === 'none' && !autoplay) {
            st.network = 1;
            st.deferred = true;
            fireMedia(el, 'suspend');
            return;
          }
          openPlayer(el, autoplay);
          return;
        }
        addTimer(() => {
          if (st.gen !== gen) return;
          const err = Object.create(MediaError.prototype);
          Object.defineProperties(err, { [$$code]: { value: 4 }, [$$msg]: { value: abs ? 'MEDIA_ELEMENT_ERROR: Format error' : 'MEDIA_ELEMENT_ERROR: Empty src attribute' } });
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
    get() { return aHas(this, attr); },
    set(v) { if (v) aSet(this, attr, ''); else aRemove(this, attr); },
    configurable: true, enumerable: true,
  });
  for (const [prop, attr] of [['autoplay', 'autoplay'], ['loop', 'loop'], ['controls', 'controls'], ['defaultMuted', 'muted']]) boolAttr(mediaProto, prop, attr);
  boolAttr(g.HTMLVideoElement.prototype, 'playsInline', 'playsinline');
  boolAttr(g.HTMLVideoElement.prototype, 'disablePictureInPicture', 'disablepictureinpicture');
  const urlAttr = (proto, prop) => Object.defineProperty(proto, prop, {
    get() { const v = aGet(this, prop); if (v === null) return ''; try { return String(H('resolve', v) || v); } catch (e) { return v; } },
    set(v) { aSet(this, prop, String(v)); },
    configurable: true, enumerable: true,
  });
  urlAttr(mediaProto, 'src');
  urlAttr(g.HTMLVideoElement.prototype, 'poster');
  urlAttr(g.HTMLSourceElement.prototype, 'src');
  for (const k of ['type', 'media', 'srcset', 'sizes']) {
    Object.defineProperty(g.HTMLSourceElement.prototype, k, { get() { return aGet(this, k) || ''; }, set(v) { aSet(this, k, String(v)); }, configurable: true, enumerable: true });
  }
  Object.defineProperties(mediaProto, {
    preload: {
      get() { const v = (aGet(this, 'preload') || '').toLowerCase(); return ['none', 'metadata', 'auto'].includes(v) ? v : v === '' && aHas(this, 'preload') ? 'auto' : 'metadata'; },
      set(v) { aSet(this, 'preload', String(v)); }, configurable: true, enumerable: true,
    },
    crossOrigin: {
      get() { const v = aGet(this, 'crossorigin'); return v === null ? null : v.toLowerCase() === 'use-credentials' ? 'use-credentials' : 'anonymous'; },
      set(v) { if (v === null) aRemove(this, 'crossorigin'); else aSet(this, 'crossorigin', String(v)); }, configurable: true, enumerable: true,
    },
    currentSrc: { get() { return mediaState(this).currentSrc; }, configurable: true, enumerable: true },
    networkState: { get() { return mediaState(this).network; }, configurable: true, enumerable: true },
    readyState: { get() { const s = attachedStatus(this); return s && !mediaState(this).error ? s[0] : 0; }, configurable: true, enumerable: true },
    error: { get() { return mediaState(this).error; }, configurable: true, enumerable: true },
    paused: { get() { attachedStatus(this); return mediaState(this).paused; }, configurable: true, enumerable: true },
    ended: { get() { const s = attachedStatus(this); return s ? s[6] : false; }, configurable: true, enumerable: true },
    seeking: { get() { const s = attachedStatus(this); return s ? s[7] || !!mediaState(this).seekingFired : false; }, configurable: true, enumerable: true },
    duration: { get() { const s = attachedStatus(this); return s && s[0] >= 1 ? s[2] : NaN; }, configurable: true, enumerable: true },
    currentTime: {
      get() { const s = attachedStatus(this); return s ? s[1] : mediaState(this).time; },
      set(v) {
        v = Number(v);
        if (!Number.isFinite(v)) throw new TypeError("Failed to set the 'currentTime' property on 'HTMLMediaElement': The provided double value is non-finite.");
        const st = mediaState(this);
        st.time = v;
        if (attachedStatus(this)) {
          H('mediaSeek', me(this), v);
          st.seekingFired = true;
          st.seekingSent = false;
          st.endedFired = false;
          addTimer(() => { st.seekingSent = true; fireMedia(this, 'seeking'); watchMedia(this); }, 0, [], false);
          watchMedia(this);
        }
      }, configurable: true, enumerable: true,
    },
    volume: {
      get() { return mediaState(this).volume; },
      set(v) {
        v = Number(v);
        if (!Number.isFinite(v)) throw new TypeError("Failed to set the 'volume' property on 'HTMLMediaElement': The provided double value is non-finite.");
        if (v < 0 || v > 1) throw domError('IndexSizeError', `Failed to set the 'volume' property on 'HTMLMediaElement': The volume provided (${v}) is outside the range [0, 1].`);
        if (v !== mediaState(this).volume) { mediaState(this).volume = v; sendVolume(this); addTimer(() => fireMedia(this, 'volumechange'), 0, [], false); }
      }, configurable: true, enumerable: true,
    },
    muted: {
      get() { return mediaState(this).muted; },
      set(v) { v = !!v; if (v !== this.muted) { mediaState(this).muted = v; sendVolume(this); addTimer(() => fireMedia(this, 'volumechange'), 0, [], false); } }, configurable: true, enumerable: true,
    },
    playbackRate: { get() { return mediaState(this).rate; }, set(v) { mediaState(this).rate = Number(v); }, configurable: true, enumerable: true },
    defaultPlaybackRate: { get() { return mediaState(this).defaultRate; }, set(v) { mediaState(this).defaultRate = Number(v); }, configurable: true, enumerable: true },
    // What a file's player has fetched of it; a MediaSource's what its
    // buffers hold in common.
    buffered: {
      get() {
        const s = attachedStatus(this);
        if (!s) return timeRanges([]);
        return timeRanges(flatRanges(H('mseRanges', me(this), null)));
      }, configurable: true, enumerable: true,
    },
    played: { get() { const s = attachedStatus(this); return timeRanges(s && s[1] > 0 ? [[0, s[1]]] : []); }, configurable: true, enumerable: true },
    seekable: {
      get() {
        const s = attachedStatus(this);
        if (!s || s[0] < 1) return timeRanges([]);
        if (Number.isFinite(s[2])) return timeRanges(s[2] > 0 ? [[0, s[2]]] : []);
        const b = flatRanges(H('mseRanges', me(this), null));
        return timeRanges(b.length ? [[0, b[b.length - 1][1]]] : []);
      }, configurable: true, enumerable: true,
    },
    textTracks: { get() { return Object.assign(Object.create(null), { length: 0 }); }, configurable: true, enumerable: true },
  });
  Object.assign(mediaProto, {
    load() { mediaLoad(this); },
    // With players: MP4 with H.264 (or, where the hardware decodes it,
    // AV1) video and AAC-LC sound, answered as Chrome answers for them;
    // '' for what the players cannot play (Chrome says "probably" for
    // HE-AAC, Opus, MP3 and ADTS too).
    canPlayType(type) {
      const answer = canPlay(type);
      if (mediaLog) H('log', 'info', `[media] canPlayType(${type}) = '${answer}'`);
      return answer;
    },
    play() {
      const st = mediaState(this);
      if (mediaLog) H('log', 'info', `[media] play() muted=${this.muted} sticky=${stickyActivation} engaged=${H('highMediaEngagement')} attached=${!!st.attached} src=${String(st.src || st.currentSrc || '').slice(0, 60)}`);
      return new Promise((resolve, reject) => {
        // Autoplay policy: sound needs a user gesture first.
        if (!this.muted && !mayPlayWithSound()) {
          reject(domError('NotAllowedError', "play() failed because the user didn't interact with the document first. https://goo.gl/xX8pDD"));
          return;
        }
        if (st.error && st.error.code === 4) { reject(domError('NotSupportedError', 'The element has no supported sources.')); return; }
        if (st.deferred) openPlayer(this, false);
        const s = attachedStatus(this);
        if (s) {
          // A player: start it; the promise resolves at `playing`.
          H('mediaPlay', me(this));
          if (st.paused) {
            st.paused = false;
            st.playingDue = true;
            st.endedFired = false;
            addTimer(() => fireMedia(this, 'play'), 0, [], false);
          }
          if (s[0] >= 3 && !s[7]) { st.playingDue = false; addTimer(() => { fireMedia(this, 'playing'); resolve(); }, 0, [], false); }
          else st.pending.push({ resolve, reject });
          watchMedia(this);
          return;
        }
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
      if (attachedStatus(this)) H('mediaPause', me(this));
      else if (st.network === 0) mediaLoad(this);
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
    videoWidth: { get() { const s = attachedStatus(this); return s && s[0] >= 1 ? s[3] : 0; }, configurable: true, enumerable: true },
    videoHeight: { get() { const s = attachedStatus(this); return s && s[0] >= 1 ? s[4] : 0; }, configurable: true, enumerable: true },
    width: { get() { return Math.max(Number.parseInt(aGet(this, 'width'), 10) || 0, 0); }, set(v) { setSize(this, 'width', v); }, configurable: true, enumerable: true },
    height: { get() { return Math.max(Number.parseInt(aGet(this, 'height'), 10) || 0, 0); }, set(v) { setSize(this, 'height', v); }, configurable: true, enumerable: true },
  });
  Object.assign(g.HTMLVideoElement.prototype, {
    // Frames decoded so far; none dropped (decoded ahead, shown through a
    // layer as they come). Sites lower their quality on a dropped share.
    getVideoPlaybackQuality() {
      const s = attachedStatus(this);
      return { creationTime: performance.now(), droppedVideoFrames: 0, totalVideoFrames: (s && s[9]) || 0, corruptedVideoFrames: 0 };
    },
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
    const m = /^[\t\n\f\r ]*\+?(\d+)/.exec(aGet(el, attr) || '');
    return m ? Number(m[1]) : def;
  };
  let canvasApi = null; // canvas.js's installer result, once loaded
  const lazyGlobals = new Map(); // what canvas.js defines for the window
  function lazyGlobal(k) {
    loadCanvas();
    const d = lazyGlobals.get(k);
    // Recorded either way: the first WebGL or WebGPU global loads its file,
    // which defines the others as plain values.
    const v = d.get ? d.get() : d.value;
    if (recordNative) recordNative({ [k]: v }, k);
    return v;
  }
  function loadCanvas() {
    // Built here: some of these are defined further down the prelude.
    if (!canvasApi) {
      canvasApi = (0, eval)(H('canvasSource'))({
        H, g, domError, addTimer, Blob, bytesToStr, strToBytes, document, imageState,
        // With V8 the window has lazy properties for them (`lazyGlobal`).
        define: (k, d) => { if (lazyProperty && !isWorker) lazyGlobals.set(k, d); else Object.defineProperty(g, k, d); },
        nid, canvasSize: (el) => [canvasDim(el, 'width', 300), canvasDim(el, 'height', 150)],
      });
      if (recordNative) {
        for (const [o, k] of lazyCanvas) if (o !== g || !lazyGlobals.size) recordNative(o, k);
        for (const [k, d] of lazyGlobals) if ('value' in d) recordNative({ [k]: d.value }, k);
      }
    }
    return canvasApi;
  }
  let recordNative = null; // set when the prelude ends
  // Attribute changes on a canvas with a context reset it.
  const canvasResized = (el) => { if (canvasApi) canvasApi.resized(el); };
  Object.defineProperties(canvasProto, {
    width: { get() { return canvasDim(this, 'width', 300); }, set(v) { setSize(this, 'width', v, 300); }, configurable: true, enumerable: true },
    height: { get() { return canvasDim(this, 'height', 150); }, set(v) { setSize(this, 'height', v, 150); }, configurable: true, enumerable: true },
  });
  // Installed lazily: these accessors load canvas.js, which replaces them.
  const lazyCanvas = [
    [canvasProto, 'getContext'], [canvasProto, 'toDataURL'], [canvasProto, 'toBlob'], [canvasProto, 'captureStream'], [canvasProto, 'transferControlToOffscreen'],
    [g, 'CanvasRenderingContext2D'], [g, 'CanvasGradient'], [g, 'CanvasPattern'], [g, 'ImageData'], [g, 'Path2D'], [g, 'TextMetrics'],
    [g, 'DOMMatrix'], [g, 'DOMMatrixReadOnly'], [g, 'DOMPoint'], [g, 'DOMPointReadOnly'], [g, 'ImageBitmap'], [g, 'createImageBitmap'],
    // WebGL (FR-WEBGL-1): canvas.js loads webgl.js when one is used.
    ...['WebGLRenderingContext', 'WebGL2RenderingContext', 'WebGLObject', 'WebGLBuffer', 'WebGLFramebuffer', 'WebGLProgram', 'WebGLRenderbuffer',
      'WebGLShader', 'WebGLTexture', 'WebGLUniformLocation', 'WebGLActiveInfo', 'WebGLShaderPrecisionFormat', 'WebGLVertexArrayObject', 'WebGLQuery',
      'WebGLSampler', 'WebGLSync', 'WebGLTransformFeedback', 'WebGLContextEvent'].map((k) => [g, k]),
    // WebGPU (FR-WEBGPU-1): canvas.js loads webgpu.js when one is used.
    ...["GPU", "GPUAdapter", "GPUAdapterInfo", "GPUBindGroup", "GPUBindGroupLayout", "GPUBuffer", "GPUBufferUsage", "GPUCanvasContext", "GPUColorWrite", "GPUCommandBuffer", "GPUCommandEncoder", "GPUCompilationInfo", "GPUCompilationMessage", "GPUComputePassEncoder", "GPUComputePipeline", "GPUDevice", "GPUDeviceLostInfo", "GPUError", "GPUExternalTexture", "GPUInternalError", "GPUMapMode", "GPUOutOfMemoryError", "GPUPipelineError", "GPUPipelineLayout", "GPUQuerySet", "GPUQueue", "GPURenderBundle", "GPURenderBundleEncoder", "GPURenderPassEncoder", "GPURenderPipeline", "GPUSampler", "GPUShaderModule", "GPUShaderStage", "GPUSupportedFeatures", "GPUSupportedLimits", "GPUTexture", "GPUTextureUsage", "GPUTextureView", "GPUUncapturedErrorEvent", "GPUValidationError"].map((k) => [g, k]),
  ];
  for (const [o, k] of lazyCanvas) {
    Object.defineProperty(o, k, {
      configurable: true,
      enumerable: o !== g || /^[a-z]/.test(k),
      get() { loadCanvas(); return o[k]; },
      set(v) { loadCanvas(); Object.defineProperty(o, k, { value: v, writable: true, configurable: true, enumerable: o !== g }); },
    });
  }

  // Form submission (HTML §4.10.21.3): the host builds the request from
  // the form's controls, as for a user submission.
  // Submission from a submit button, implicit submission (Enter) or
  // requestSubmit(): interactive validation first (HTML §4.10.21.3 step
  // 6.2) unless the form or the submitter opts out, then a cancelable
  // `submit` event; the host submits only if no handler canceled it.
  function submitSteps(form, submitter) {
    const skip = aHas(form, 'novalidate') || (submitter && aHas(submitter, 'formnovalidate'));
    if (!skip && !formValidates(form)) return;
    const e = new Event('submit', { bubbles: true, cancelable: true });
    e.submitter = submitter || null;
    if (form.dispatchEvent(e)) H('submitForm', nid(form), submitter ? nid(submitter) : null);
  }
  Object.assign(g.HTMLFormElement.prototype, {
    submit() { H('submitForm', me(this), null); },
    requestSubmit(submitter) { submitSteps(this, submitter); },
    // HTML §4.10.21.3 reset: selects go back to their `selected` options.
    // (Inputs keep their values: they are their attributes here.)
    reset() {
      if (!firePlatformEvent(this, 'reset', { bubbles: true, cancelable: true })) return;
      for (const s of qsa(this, 'select')) H('resetSelect', nid(s));
    },
  });
  Object.defineProperty(g.HTMLFormElement.prototype, 'elements', { get() { return formElementsOf(this); }, enumerable: true, configurable: true });
  function formElementsOf(form) {
    // HTML §4.10.3: the listed elements whose form owner this is, in
    // tree order (image buttons excluded).
    return cachedCollection(form, 'elements', () => {
      const items = liveItems(() => {
        const id = aGet(form, 'id');
        const sel = 'button,fieldset,input,object,output,select,textarea';
        const owned = (e) => { const f = aGet(e, 'form'); return f === null ? e.closest('form') === form : !!id && f === id; };
        const all = id ? qsa(document, sel) : qsa(form, sel);
        return all.filter((e) => !(e.localName === 'input' && String(aGet(e, 'type')).toLowerCase() === 'image') && owned(e));
      });
      const matching = (n) => items().filter((e) => aGet(e, 'id') === n || aGet(e, 'name') === n);
      const radios = new Map(); // one RadioNodeList per name, as Chrome keeps
      return collectionProxy(HTMLFormControlsCollection.prototype, {
        items,
        named: (n) => {
          if (n === '') return null;
          const m = matching(n);
          if (m.length < 2) return m[0] || null;
          if (!radios.has(n)) radios.set(n, collectionProxy(RadioNodeList.prototype, { items: liveItems(() => matching(n)) }));
          return radios.get(n);
        },
        names: () => supportedNames(items()),
      });
    });
  }
  // Checking a radio button unchecks the others in its group (HTML
  // §4.10.5.1.15): same name, same form owner, same tree.
  {
    const d = Object.getOwnPropertyDescriptor(g.HTMLInputElement.prototype, 'checked');
    Object.defineProperty(g.HTMLInputElement.prototype, 'checked', Object.assign({}, d, {
      set(v) {
        d.set.call(this, v);
        if (!v || String(aGet(this, 'type')).toLowerCase() !== 'radio') return;
        const name = aGet(this, 'name');
        if (!name) return;
        const form = this.form;
        for (const r of qsa(form || nRoot(this, false), 'input')) {
          if (r !== this && String(aGet(r, 'type')).toLowerCase() === 'radio' && aGet(r, 'name') === name && r.form === form && aHas(r, 'checked')) d.set.call(r, false);
        }
      },
    }));
  }
  // Form-associated elements that can have labels (HTML §4.10.2), and
  // the <label>s that label them (HTML §4.10.4).
  const LABELABLE = new Set(['button', 'input', 'meter', 'output', 'progress', 'select', 'textarea']);
  const labelable = (e) => LABELABLE.has(e.localName) && !(e.localName === 'input' && String(aGet(e, 'type')).toLowerCase() === 'hidden');
  function labeledControl(label) {
    const f = aGet(label, 'for');
    if (f !== null) {
      const t = nRoot(label, false).getElementById ? nRoot(label, false).getElementById(f) : null;
      return t && labelable(t) ? t : null;
    }
    return qsa(label, 'button,input,meter,output,progress,select,textarea').find(labelable) || null;
  }
  Object.defineProperties(g.HTMLLabelElement.prototype, {
    control: { get() { return labeledControl(this); }, enumerable: true, configurable: true },
    form: { get() { const c = labeledControl(this); return (c && c.form) || null; }, enumerable: true, configurable: true },
  });
  Object.defineProperty(g.HTMLLegendElement.prototype, 'form', {
    get() { const p = nParent(this); return p && p.localName === 'fieldset' ? p.form : null; }, enumerable: true, configurable: true,
  });
  Object.defineProperty(g.HTMLFormElement.prototype, 'length', { get() { return formElementsOf(this).length; }, enumerable: true, configurable: true });
  Object.defineProperty(g.HTMLFormElement.prototype, Symbol.iterator, { value: function values() { return formElementsOf(this)[Symbol.iterator](); }, writable: true, configurable: true });
  for (const C of ['HTMLButtonElement', 'HTMLInputElement', 'HTMLMeterElement', 'HTMLOutputElement', 'HTMLProgressElement', 'HTMLSelectElement', 'HTMLTextAreaElement']) {
    if (!g[C]) continue;
    Object.defineProperty(g[C].prototype, 'labels', {
      get() {
        if (!labelable(this)) return null;
        return cachedCollection(this, 'labels', () => nodeList(liveItems(() => qsa(nRoot(this, false), 'label').filter((l) => labeledControl(l) === this))));
      },
      enumerable: true, configurable: true,
    });
  }
  // ---- Selects, options, tables, fieldsets, datalists, maps -----------
  // HTML §4.10.7 (select), §4.10.10 (option), §4.9 (tables), §4.10.15
  // (fieldset), §4.10.8 (datalist), §4.8.13 (map). An option's selectedness
  // is its `selected` attribute, as layout and form submission read it;
  // `noSelection` marks a select script left with nothing selected.
  const isOption = (e) => e instanceof g.HTMLOptionElement;
  const isA = (e, n) => e instanceof Element && e.namespaceURI === 'http://www.w3.org/1999/xhtml' && e.localName === n;
  const elKids = (n) => nKids(n).filter((c) => nType(c) === 1);
  // The select's list of options: option children, and option children of
  // optgroup children, in tree order.
  function optionList(sel) {
    const out = [];
    for (const c of elKids(sel)) {
      if (isA(c, 'option')) out.push(c);
      else if (isA(c, 'optgroup')) for (const o of elKids(c)) if (isA(o, 'option')) out.push(o);
    }
    return out;
  }
  // The selected options, as the document keeps them (script's choices,
  // else the `selected` attributes, else a drop-down's first option).
  const selectedIn = (sel) => list(H('selectedOptions', nid(sel)));
  const selectOf = (o) => {
    const p = nParent(o);
    if (p && isA(p, 'select')) return p;
    if (p && isA(p, 'optgroup')) { const q = nParent(p); if (q && isA(q, 'select')) return q; }
    return null;
  };
  // Select `o` alone (or nothing, for null).
  const selectOnly = (sel, o) => H('selectOnly', nid(sel), o ? nid(o) : null);
  const collapse = (t) => t.replace(/[\t\n\f\r ]+/g, ' ').replace(/^ | $/g, '');
  const optionText = (o) => collapse(qsa(o, 'script').reduce((t, sc) => t.replace(sc.textContent, ''), o.textContent));
  const optionValue = (o) => { const v = aGet(o, 'value'); return v === null ? optionText(o) : v; };
  function selectAdd(sel, el, before, where) {
    if (!isOption(el) && !(el instanceof g.HTMLOptGroupElement)) {
      throw new TypeError(`Failed to execute 'add' on '${where}': The provided value is not of type '(HTMLOptGroupElement or HTMLOptionElement)'.`);
    }
    let parent = sel, ref = null;
    if (typeof before === 'number' || (before !== null && before !== undefined && !isNodeV(before))) {
      const o = optionList(sel)[Number(before) | 0];
      if (o) { ref = o; parent = nParent(o); }
    } else if (before) {
      if (nParent(before) !== sel) throw domError('NotFoundError', `Failed to execute 'add' on '${where}': The node before which the new node is to be inserted is not a child of this node.`);
      ref = before;
    }
    if (el === ref) return;
    parent.insertBefore(el, ref);
  }
  function selectRemoveAt(sel, i) {
    const o = optionList(sel)[i];
    if (o && i >= 0) o.remove();
  }
  function setSelectLength(sel, n) {
    n = n >>> 0;
    const opts = optionList(sel);
    if (n > 100000) return;
    if (n > opts.length) {
      const f = document.createDocumentFragment();
      for (let i = opts.length; i < n; i++) f.appendChild(document.createElement('option'));
      sel.appendChild(f);
    } else for (let i = opts.length - 1; i >= n; i--) opts[i].remove();
  }
  // `options[i] = v` and `select[i] = v` (HTML §4.10.7 "setter").
  function setOptionAt(sel, i, v, where) {
    if (v === null || v === undefined) { selectRemoveAt(sel, i); return; }
    if (!isOption(v)) throw new TypeError(`Failed to set an indexed property [${i}] on '${where}': parameter 2 is not of type 'HTMLOptionElement'.`);
    const opts = optionList(sel);
    let before = null;
    if (i < opts.length) {
      before = opts[i + 1] || null;
      if (before && nParent(before) !== sel) throw domError('NotFoundError', `Failed to set an indexed property [${i}] on '${where}': The node before which the new node is to be inserted is not a child of this node.`);
      opts[i].remove();
    } else if (i > opts.length) setSelectLength(sel, i);
    sel.insertBefore(v, before);
  }
  function selectedIndexOf(sel) {
    const s = selectedIn(sel)[0];
    return s ? optionList(sel).indexOf(s) : -1;
  }
  function setSelectedIndex(sel, i) { selectOnly(sel, optionList(sel)[i | 0] || null); }
  class HTMLOptionsCollection extends HTMLCollection {
    get length() { return collectionOf(this).items().length; }
    set length(n) { setSelectLength(collectionOf(this).sel, n); }
    get selectedIndex() { return selectedIndexOf(collectionOf(this).sel); }
    set selectedIndex(i) { setSelectedIndex(collectionOf(this).sel, i); }
    add(el, before = null) { selectAdd(collectionOf(this).sel, el, before, 'HTMLOptionsCollection'); }
    remove(i) { selectRemoveAt(collectionOf(this).sel, i | 0); }
  }
  Object.defineProperty(HTMLOptionsCollection.prototype, Symbol.toStringTag, { value: 'HTMLOptionsCollection', configurable: true });
  for (const k of Object.getOwnPropertyNames(HTMLOptionsCollection.prototype)) {
    if (k === 'constructor') continue;
    const d = Object.getOwnPropertyDescriptor(HTMLOptionsCollection.prototype, k);
    Object.defineProperty(HTMLOptionsCollection.prototype, k, Object.assign(d, { enumerable: true }));
  }
  const optionsOf = (sel) => cachedCollection(sel, 'options', () => {
    const items = liveItems(() => optionList(sel));
    return collectionProxy(HTMLOptionsCollection.prototype, {
      sel, items, enumNamed: true,
      named: (n) => namedIn(items(), n), names: () => supportedNames(items()),
      setIndex: (i, v) => setOptionAt(sel, i, v, 'HTMLOptionsCollection'),
    });
  });
  // A form indexes like its `elements`, and has them (and its images) by
  // id and name (HTML §4.10.3); the names hide the form's own members
  // ([LegacyOverrideBuiltIns]), as `form.action` does with a control so named.
  function formProxy(el) {
    // Finding the controls reads the form too: not by its names.
    let finding = false;
    const items = () => {
      if (finding) return [];
      finding = true;
      try { return [...formElementsOf(p)]; } finally { finding = false; }
    };
    const named = (k) => {
      if (typeof k !== 'string' || k === '') return undefined;
      const of = (l) => l.filter((e) => aGet(e, 'id') === k || aGet(e, 'name') === k);
      const m = of(items());
      if (m.length === 1) return m[0];
      if (m.length) return formElementsOf(p).namedItem(k);
      return of(qsa(p, 'img'))[0];
    };
    const p = new Proxy(el, {
      get(t, k, r) {
        const i = arrayIndex(k);
        if (i >= 0) return items()[i];
        const n = named(k);
        return n === undefined ? Reflect.get(t, k, r) : n;
      },
      has(t, k) { const i = arrayIndex(k); return i >= 0 ? i < items().length : named(k) !== undefined || Reflect.has(t, k); },
      getOwnPropertyDescriptor(t, k) {
        const i = arrayIndex(k);
        const value = i >= 0 ? items()[i] : named(k);
        if (value !== undefined) return { value, writable: false, enumerable: i >= 0, configurable: true };
        return i >= 0 ? undefined : Reflect.getOwnPropertyDescriptor(t, k);
      },
      ownKeys(t) {
        const keys = items().map((_, i) => String(i)).concat([...supportedNames(items())]);
        return [...new Set(keys.concat(Reflect.ownKeys(t)))];
      },
      defineProperty(t, k, d) { return arrayIndex(k) >= 0 ? false : Reflect.defineProperty(t, k, d); },
      deleteProperty(t, k) { const i = arrayIndex(k); return i >= 0 ? i >= items().length : Reflect.deleteProperty(t, k); },
    });
    proxiedNodes.set(p, el);
    return p;
  }
  // A select indexes like its options (`select[0]`, `select[0] = opt`).
  function selectProxy(el) {
    const p = new Proxy(el, {
      get(t, k, r) { const i = arrayIndex(k); return i >= 0 ? optionList(p)[i] : Reflect.get(t, k, r); },
      has(t, k) { const i = arrayIndex(k); return i >= 0 ? i < optionList(p).length : Reflect.has(t, k); },
      getOwnPropertyDescriptor(t, k) {
        const i = arrayIndex(k);
        if (i < 0) return Reflect.getOwnPropertyDescriptor(t, k);
        const o = optionList(p)[i];
        return o ? { value: o, writable: true, enumerable: true, configurable: true } : undefined;
      },
      ownKeys(t) { return optionList(p).map((_, i) => String(i)).concat(Reflect.ownKeys(t)); },
      set(t, k, v, r) { const i = arrayIndex(k); if (i < 0) return Reflect.set(t, k, v, r); setOptionAt(p, i, v, 'HTMLSelectElement'); return true; },
      defineProperty(t, k, d) { return arrayIndex(k) >= 0 ? false : Reflect.defineProperty(t, k, d); },
      deleteProperty(t, k) { const i = arrayIndex(k); return i >= 0 ? i >= optionList(p).length : Reflect.deleteProperty(t, k); },
    });
    proxiedNodes.set(p, el);
    return p;
  }
  {
    const childRemove = Object.getOwnPropertyDescriptor(Element.prototype, 'remove') || Object.getOwnPropertyDescriptor(Node.prototype, 'remove');
    const S = g.HTMLSelectElement.prototype;
    const members = {
      get options() { return optionsOf(this); },
      get length() { return optionList(this).length; },
      set length(n) { setSelectLength(this, n); },
      get type() { return aHas(this, 'multiple') ? 'select-multiple' : 'select-one'; },
      get selectedIndex() { return selectedIndexOf(this); },
      set selectedIndex(i) { setSelectedIndex(this, i); },
      get selectedOptions() { return liveHTMLCollection(this, 'selectedOptions', () => selectedIn(this)); },
      get value() { const o = selectedIn(this)[0]; return o ? optionValue(o) : ''; },
      set value(v) { v = String(v); selectOnly(this, optionList(this).find((o) => optionValue(o) === v) || null); },
      item(i) { return optionList(this)[i >>> 0] || null; },
      namedItem(n) { return namedIn(optionList(this), String(n)); },
      add(el, before = null) { selectAdd(this, el, before, 'HTMLSelectElement'); },
      remove(...a) { if (a.length === 0) return childRemove.value.call(this); selectRemoveAt(this, a[0] | 0); },
    };
    for (const k of Object.keys(Object.getOwnPropertyDescriptors(members))) {
      const d = Object.getOwnPropertyDescriptor(members, k);
      Object.defineProperty(S, k, Object.assign(d, { enumerable: true, configurable: true }, 'value' in d ? { writable: true } : {}));
    }
    const O = g.HTMLOptionElement.prototype;
    const opt = {
      get index() { const s = selectOf(this); return s ? optionList(s).indexOf(this) : 0; },
      get text() { return optionText(this); },
      set text(v) { this.textContent = v; },
      get label() { const l = aGet(this, 'label'); return l !== null ? l : optionText(this); },
      set label(v) { aSet(this, 'label', v); },
      get value() { return optionValue(this); },
      set value(v) { aSet(this, 'value', v); },
      get defaultSelected() { return aHas(this, 'selected'); },
      set defaultSelected(v) { if (v) aSet(this, 'selected', ''); else aRemove(this, 'selected'); },
      get selected() { return H('optionSelected', me(this)); },
      set selected(v) { H('setOptionSelected', me(this), !!v); },
      get form() { const s = selectOf(this); return s ? s.form : null; },
    };
    for (const k of Object.keys(Object.getOwnPropertyDescriptors(opt))) {
      Object.defineProperty(O, k, Object.assign(Object.getOwnPropertyDescriptor(opt, k), { enumerable: true, configurable: true }));
    }
    // new Option(text, value, defaultSelected, selected) (HTML §4.10.10).
    const Option = function Option(text = undefined, value = undefined, defaultSelected = false, selected = false) {
      if (!new.target) throw new TypeError("Failed to construct 'Option': Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
      const o = document.createElement('option');
      if (text !== undefined && String(text) !== '') o.appendChild(document.createTextNode(String(text)));
      if (value !== undefined) aSet(o, 'value', String(value));
      if (defaultSelected) aSet(o, 'selected', '');
      if (selected) H('setOptionSelected', nid(o), true);
      return o;
    };
    Object.defineProperty(Option, 'prototype', { value: O, writable: false });
    Object.defineProperty(g, 'Option', { value: Option, writable: true, configurable: true });
    Object.defineProperty(g, 'HTMLOptionsCollection', { value: HTMLOptionsCollection, writable: true, configurable: true });
    const def = (C, members) => {
      for (const k of Object.keys(Object.getOwnPropertyDescriptors(members))) {
        const d = Object.getOwnPropertyDescriptor(members, k);
        Object.defineProperty(C.prototype, k, Object.assign(d, { enumerable: true, configurable: true }, 'value' in d ? { writable: true } : {}));
      }
    };
    // Fieldsets, datalists, maps.
    def(g.HTMLFieldSetElement, {
      get elements() { return liveHTMLCollection(this, 'elements', () => qsa(this, 'button,fieldset,input,object,output,select,textarea')); },
      get type() { return 'fieldset'; },
    });
    def(g.HTMLDataListElement, { get options() { return liveHTMLCollection(this, 'options', () => qsa(this, 'option')); } });
    def(g.HTMLMapElement, {
      get areas() { return liveHTMLCollection(this, 'areas', () => qsa(this, 'area')); },
      get name() { return aGet(this, 'name') || ''; },
      set name(v) { aSet(this, 'name', v); },
    });
    // Tables (HTML §4.9.1).
    const kidsNamed = (n, names) => elKids(n).filter((c) => names.some((x) => isA(c, x)));
    const tableRows = (t) => {
      const out = [];
      for (const s of kidsNamed(t, ['thead'])) out.push(...kidsNamed(s, ['tr']));
      for (const c of elKids(t)) {
        if (isA(c, 'tr')) out.push(c);
        else if (isA(c, 'tbody')) out.push(...kidsNamed(c, ['tr']));
      }
      for (const s of kidsNamed(t, ['tfoot'])) out.push(...kidsNamed(s, ['tr']));
      return out;
    };
    const firstKid = (t, n) => kidsNamed(t, [n])[0] || null;
    const indexError = (m) => domError('IndexSizeError', m);
    const setPart = (t, n, v, prop, place) => {
      if (v !== null && !isA(v, n)) throw domError('HierarchyRequestError', `Failed to set the '${prop}' property on 'HTMLTableElement': Not a ${n} element.`);
      const old = firstKid(t, n);
      if (old) old.remove();
      if (v) place(v);
    };
    const theadPlace = (t) => (v) => t.insertBefore(v, elKids(t).find((c) => !isA(c, 'caption') && !isA(c, 'colgroup')) || null);
    def(g.HTMLTableElement, {
      get caption() { return firstKid(this, 'caption'); },
      set caption(v) { setPart(this, 'caption', v, 'caption', (c) => this.insertBefore(c, this.firstChild)); },
      get tHead() { return firstKid(this, 'thead'); },
      set tHead(v) { setPart(this, 'thead', v, 'tHead', theadPlace(this)); },
      get tFoot() { return firstKid(this, 'tfoot'); },
      set tFoot(v) { setPart(this, 'tfoot', v, 'tFoot', (f) => this.appendChild(f)); },
      get tBodies() { return liveHTMLCollection(this, 'tBodies', () => kidsNamed(this, ['tbody'])); },
      get rows() { return liveHTMLCollection(this, 'rows', () => tableRows(this)); },
      createCaption() { return this.caption || this.insertBefore(document.createElement('caption'), this.firstChild); },
      deleteCaption() { const c = this.caption; if (c) c.remove(); },
      createTHead() { const h = this.tHead; if (h) return h; const n = document.createElement('thead'); theadPlace(this)(n); return n; },
      deleteTHead() { const h = this.tHead; if (h) h.remove(); },
      createTFoot() { return this.tFoot || this.appendChild(document.createElement('tfoot')); },
      deleteTFoot() { const f = this.tFoot; if (f) f.remove(); },
      createTBody() {
        const b = document.createElement('tbody');
        const last = kidsNamed(this, ['tbody']).pop();
        return this.insertBefore(b, last ? last.nextSibling : null);
      },
      insertRow(index = -1) {
        index = index | 0;
        const rows = tableRows(this);
        if (index < -1) throw indexError(`Failed to execute 'insertRow' on 'HTMLTableElement': The index provided (${index}) is less than the minimum bound (-1).`);
        if (index > rows.length) throw indexError(`Failed to execute 'insertRow' on 'HTMLTableElement': The index provided (${index}) is greater than the number of rows in the table (${rows.length}).`);
        const tr = document.createElement('tr');
        if (rows.length === 0) {
          const bodies = kidsNamed(this, ['tbody']);
          if (bodies.length) bodies[bodies.length - 1].appendChild(tr);
          else this.appendChild(document.createElement('tbody')).appendChild(tr);
        } else if (index === -1 || index === rows.length) nParent(rows[rows.length - 1]).appendChild(tr);
        else nParent(rows[index]).insertBefore(tr, rows[index]);
        return tr;
      },
      deleteRow(index) {
        index = index | 0;
        const rows = tableRows(this);
        if (index === -1) { if (rows.length) rows[rows.length - 1].remove(); return; }
        if (index < -1) throw indexError(`Failed to execute 'deleteRow' on 'HTMLTableElement': The index provided (${index}) is less than the minimum bound (-1).`);
        if (index >= rows.length) throw indexError(`Failed to execute 'deleteRow' on 'HTMLTableElement': The index provided (${index}) is greater than the number of rows in the table (${rows.length}).`);
        rows[index].remove();
      },
    });
    def(g.HTMLTableSectionElement, {
      get rows() { return liveHTMLCollection(this, 'rows', () => kidsNamed(this, ['tr'])); },
      insertRow(index = -1) {
        index = index | 0;
        const rows = kidsNamed(this, ['tr']);
        if (index < -1 || index > rows.length) throw indexError(`Failed to execute 'insertRow' on 'HTMLTableSectionElement': The index provided (${index}) is outside the range [-1, ${rows.length}].`);
        return this.insertBefore(document.createElement('tr'), index === -1 || index === rows.length ? null : rows[index]);
      },
      deleteRow(index) {
        index = index | 0;
        const rows = kidsNamed(this, ['tr']);
        if (index === -1) { if (rows.length) rows[rows.length - 1].remove(); return; }
        if (index < -1 || index >= rows.length) throw indexError(`Failed to execute 'deleteRow' on 'HTMLTableSectionElement': The index provided (${index}) is outside the range [-1, ${rows.length}].`);
        rows[index].remove();
      },
    });
    const cellsOf = (tr) => kidsNamed(tr, ['td', 'th']);
    def(g.HTMLTableRowElement, {
      get cells() { return liveHTMLCollection(this, 'cells', () => cellsOf(this)); },
      get rowIndex() {
        const p = nParent(this);
        if (!p) return -1;
        let t = null;
        if (isA(p, 'table')) t = p;
        else if (isA(p, 'thead') || isA(p, 'tbody') || isA(p, 'tfoot')) { const q = nParent(p); if (q && isA(q, 'table')) t = q; }
        return t ? tableRows(t).indexOf(this) : -1;
      },
      get sectionRowIndex() {
        const p = nParent(this);
        if (!p) return -1;
        if (isA(p, 'table')) return tableRows(p).indexOf(this);
        if (isA(p, 'thead') || isA(p, 'tbody') || isA(p, 'tfoot')) return kidsNamed(p, ['tr']).indexOf(this);
        return -1;
      },
      insertCell(index = -1) {
        index = index | 0;
        const cells = cellsOf(this);
        if (index < -1 || index > cells.length) throw indexError(`Failed to execute 'insertCell' on 'HTMLTableRowElement': The value provided (${index}) is outside the range [-1, ${cells.length}].`);
        return this.insertBefore(document.createElement('td'), index === -1 || index === cells.length ? null : cells[index]);
      },
      deleteCell(index) {
        index = index | 0;
        const cells = cellsOf(this);
        if (index === -1) { if (cells.length) cells[cells.length - 1].remove(); return; }
        if (index < 0 || index >= cells.length) throw indexError(`Failed to execute 'deleteCell' on 'HTMLTableRowElement': The value provided (${index}) is outside the range [0, ${cells.length}).`);
        cells[index].remove();
      },
    });
    def(g.HTMLTableCellElement, {
      get cellIndex() { const p = nParent(this); return p && isA(p, 'tr') ? cellsOf(p).indexOf(this) : -1; },
    });
  }
  // HTMLHyperlinkElementUtils (HTML §4.6.1): URL parts of `href` on <a>
  // and <area>; libraries (axios's isURLSameOrigin) parse URLs this way.
  for (const cls of [g.HTMLAnchorElement, g.HTMLAreaElement]) {
    const parsed = (el) => {
      const v = aGet(el, 'href');
      if (v === null) return null;
      const abs = H('resolve', v);
      try { return abs === null ? null : new URL(abs); } catch (e) { return null; }
    };
    for (const f of ['protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'origin']) {
      Object.defineProperty(cls.prototype, f, {
        get() { const u = parsed(this); return u ? u[f] : f === 'protocol' ? ':' : ''; },
        // `origin` is read-only (HTML §4.6.3).
        set: f === 'origin' ? undefined : function (v) {
          const u = parsed(this);
          if (!u) return;
          u[f] = v;
          aSet(this, 'href', u.href);
        },
        configurable: true,
      });
    }
    cls.prototype.toString = function () { return this.href; };
  }
  class SVGElement extends Element {
    constructor(id) {
      if (id === undefined) throw new TypeError(`Failed to construct '${new.target.name}': Illegal constructor`);
      super(id);
    }
    get namespaceURI() { return 'http://www.w3.org/2000/svg'; }
  }
  // The outer `<svg>` (none for itself when it is one), and the nearest.
  for (const k of ['ownerSVGElement', 'viewportElement']) {
    Object.defineProperty(SVGElement.prototype, k, {
      get() {
        for (let p = this.parentNode; p && p.nodeType === 1 && p.localName !== 'foreignObject'; p = p.parentNode) if (p instanceof g.SVGSVGElement) return p;
        return null;
      },
      enumerable: true, configurable: true,
    });
  }
  // `SVGRect`: what `getBBox()` gives, a plain value.
  const svgRects = new WeakMap();
  class SVGRect {
    constructor(v) { if (!Array.isArray(v)) throw new TypeError("Failed to construct 'SVGRect': Illegal constructor"); svgRects.set(this, v); }
  }
  ['x', 'y', 'width', 'height'].forEach((k, i) => Object.defineProperty(SVGRect.prototype, k, {
    get() { const v = svgRects.get(this); if (!v) throw new TypeError('Illegal invocation'); return v[i]; },
    set(n) { const v = svgRects.get(this); if (!v) throw new TypeError('Illegal invocation'); v[i] = +n; },
    enumerable: true, configurable: true,
  }));
  idl(SVGRect);
  g.SVGRect = SVGRect;
  // SVG's element interfaces (SVG 2), parents first: `Name<Parent: tags`.
  const svgClasses = Object.create(null);
  const svgInterfaces = { SVGElement };
  for (const line of ('Graphics Animation Gradient ComponentTransferFunction ClipPath:clipPath Desc:desc Filter:filter Marker:marker Mask:mask '
    + 'Metadata:metadata MPath:mpath Pattern:pattern Script Stop:stop Style Title:title View:view '
    + 'FEBlend:feBlend FEColorMatrix:feColorMatrix FEComponentTransfer:feComponentTransfer FEComposite:feComposite '
    + 'FEConvolveMatrix:feConvolveMatrix FEDiffuseLighting:feDiffuseLighting FEDisplacementMap:feDisplacementMap '
    + 'FEDistantLight:feDistantLight FEDropShadow:feDropShadow FEFlood:feFlood FEGaussianBlur:feGaussianBlur FEImage:feImage '
    + 'FEMerge:feMerge FEMergeNode:feMergeNode FEMorphology:feMorphology FEOffset:feOffset FEPointLight:fePointLight '
    + 'FESpecularLighting:feSpecularLighting FESpotLight:feSpotLight FETile:feTile FETurbulence:feTurbulence '
    + 'Geometry<Graphics TextContent<Graphics A<Graphics:a Defs<Graphics:defs ForeignObject<Graphics:foreignObject G<Graphics:g '
    + 'Image<Graphics:image SVG<Graphics:svg Symbol<Graphics:symbol Switch<Graphics:switch Use<Graphics:use '
    + 'Circle<Geometry:circle Ellipse<Geometry:ellipse Line<Geometry:line Path<Geometry:path Polygon<Geometry:polygon '
    + 'Polyline<Geometry:polyline Rect<Geometry:rect TextPath<TextContent:textPath TextPositioning<TextContent '
    + 'Text<TextPositioning:text TSpan<TextPositioning:tspan Animate<Animation:animate AnimateMotion<Animation:animateMotion '
    + 'AnimateTransform<Animation:animateTransform Set<Animation:set LinearGradient<Gradient:linearGradient RadialGradient<Gradient:radialGradient '
    + 'FEFuncA<ComponentTransferFunction:feFuncA FEFuncB<ComponentTransferFunction:feFuncB FEFuncG<ComponentTransferFunction:feFuncG '
    + 'FEFuncR<ComponentTransferFunction:feFuncR').split(' ')) {
    const [, n, up, tag] = /^(\w+)(?:<(\w+))?(?::(\w+))?$/.exec(line);
    const name = `SVG${n}Element`;
    const cls = { [name]: class extends svgInterfaces[`SVG${up || ''}Element`] {} }[name];
    Object.defineProperty(cls.prototype, Symbol.toStringTag, { value: name, configurable: true });
    svgInterfaces[name] = cls;
    g[name] = cls;
    if (tag) svgClasses[tag] = cls;
  }
  elementClasses.svg = svgInterfaces.SVGSVGElement;
  // getBBox() (SVG 2 §4.6.4): the geometry in the element's user space.
  Object.defineProperty(g.SVGGraphicsElement.prototype, 'getBBox', {
    value: { getBBox() { return new SVGRect(H('svgBBox', nid(this)) || [0, 0, 0, 0]); } }.getBBox,
    writable: true, enumerable: true, configurable: true,
  });

  // ---- document -------------------------------------------------------------
  // The document's element collections (HTML §3.1.3), as snapshots with
  // item() and namedItem() (by id, then name).
  const collection = (sel) => liveHTMLCollection(document, 'sel:' + sel, () => qsa(document, sel));
  // `document.all` (HTML §2.7.2.1, HTMLAllCollection): every element in
  // tree order, indexable, callable and looked up by id or name; it has
  // [[IsHTMLDDA]], so it is falsy and `typeof` gives "undefined" (code
  // such as polymer-resin tells `undefined` from it with `!==`).
  const allCollections = new WeakMap();
  class HTMLAllCollection {}
  function documentAll(doc) {
    let p = allCollections.get(doc);
    if (p) return p;
    const items = () => qsa(doc, '*');
    const named = (k) => items().filter((e) => e.id === k || (aGet(e, 'name') === k && /^(a|button|embed|form|frame|frameset|iframe|img|input|map|meta|object|select|textarea)$/.test(e.localName)));
    const byKey = (k) => {
      k = String(k);
      if (/^(0|[1-9]\d*)$/.test(k)) return items()[+k] || null;
      const m = named(k);
      return m.length === 0 ? null : m.length === 1 ? m[0] : htmlCollectionOf(() => m);
    };
    const methods = {
      item(k) { return k === undefined ? null : byKey(k); },
      namedItem(k) { const m = named(String(k)); return m.length === 0 ? null : m.length === 1 ? m[0] : htmlCollectionOf(() => m); },
    };
    const target = function () {};
    p = new Proxy(target, {
      get(t, k) {
        if (k === 'length') return items().length;
        if (k === Symbol.iterator) return () => items()[Symbol.iterator]();
        if (k === Symbol.toStringTag) return 'HTMLAllCollection';
        if (k === 'item' || k === 'namedItem') return methods[k];
        if (typeof k === 'string') { const v = byKey(k); return v === null ? undefined : v; }
        return HTMLAllCollection.prototype[k];
      },
      has(t, k) { return k === 'length' || k === 'item' || k === 'namedItem' || (typeof k === 'string' && byKey(k) !== null); },
      apply(t, self, args) { return args.length && args[0] !== undefined ? byKey(args[0]) : null; },
      getPrototypeOf() { return HTMLAllCollection.prototype; },
    });
    // QuickJS marks the proxy itself; V8 makes an undetectable callable
    // object, which gets the proxy as its prototype.
    if (markHTMLDDA) markHTMLDDA(p);
    else p = newHTMLDDA(p, function (k) { return arguments.length && k !== undefined ? byKey(k) : null; });
    allCollections.set(doc, p);
    return p;
  }
  const parsedTypes = new WeakMap(); // a DOMParser's document -> its type
  class Document extends Node {
    // CSSOM View §5: the topmost element at a viewport point, the root
    // when nothing else is there, null outside the viewport.
    elementFromPoint(x, y) {
      x = +x; y = +y;
      if (!(x >= 0 && y >= 0 && x <= g.innerWidth && y <= g.innerHeight)) return null;
      return wrap(H('geomAt', x, y)) || this.documentElement;
    }
    elementsFromPoint(x, y) {
      const top = this.elementFromPoint(x, y);
      const out = [];
      for (let n = top; n; n = n.parentElement) out.push(n);
      return out;
    }
    get scripts() { return collection('script'); }
    get images() { return collection('img'); }
    get links() { return collection('a[href], area[href]'); }
    get forms() { return collection('form'); }
    get anchors() { return collection('a[name]'); }
    get embeds() { return collection('embed'); }
    get plugins() { return collection('embed'); }
    get applets() { return collection('applet'); }
    // Only when the engine can give it [[IsHTMLDDA]]: a truthy
    // `document.all` would send legacy pages down their old-IE paths.
    get all() { return markHTMLDDA || newHTMLDDA ? documentAll(this) : undefined; }
    get nodeName() { return '#document'; }
    get documentElement() { return wrap(H('documentElement')); }
    get head() { return wrap(H('head')); }
    get body() { return wrap(H('body')); }
    set body(v) {
      if (!(v instanceof Element) || !/^(body|frameset)$/.test(v.localName) || v.namespaceURI !== 'http://www.w3.org/1999/xhtml') {
        throw domError('HierarchyRequestError', "Failed to set the 'body' property on 'Document': The new body element is of type '" + (v && v.nodeName) + "'. It must be either a 'BODY' or 'FRAMESET' element.");
      }
      const old = this.body, root = this.documentElement;
      if (v === old) return;
      if (old) old.parentNode.replaceChild(v, old);
      else if (!root) throw domError('HierarchyRequestError', "Failed to set the 'body' property on 'Document': No document element exists.");
      else root.appendChild(v);
    }
    get currentScript() { return wrap(H('currentScript')); }
    // A document whose window is gone (its frame removed, or its window
    // taken over by the frame's next document) has none (HTML §3.1.1).
    get defaultView() { return realmClosed ? null : g; }
    get fonts() { return fonts; }
    get URL() { return location.href; }
    get documentURI() { return location.href; }
    get title() { const t = this.querySelector('title'); return t ? t.textContent.trim() : ''; }
    set title(v) {
      let t = this.querySelector('title');
      if (!t && this.head) { t = this.createElement('title'); this.head.appendChild(t); }
      if (t) t.textContent = v;
    }
    // Quirks mode (HTML §13.2.6.4.1): an HTML document without a doctype.
    get compatMode() { return this.contentType === 'text/html' && !this.doctype ? 'BackCompat' : 'CSS1Compat'; }
    get characterSet() { return 'UTF-8'; }
    get charset() { return 'UTF-8'; }
    get visibilityState() { return this === document && unloadingDoc ? 'hidden' : 'visible'; }
    get hidden() { return this === document && unloadingDoc; }
    get referrer() { return this === document ? docReferrer() : ''; }
    get scrollingElement() { return this.documentElement; }
    get activeElement() { return active && active.isConnected ? active : this.body; }
    getSelection() { return selection; }
    createRange() { return new Range(); }
    getElementById(id) { return wrap(H('byId', String(id))); }
    createElement(tag) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'createElement' on 'Document': 1 argument required, but only 0 present.");
      // DOM §4.5: a valid element local name, else InvalidCharacterError.
      const n = String(tag);
      if (!(/^[A-Za-z][^\t\n\f\r \0/>]*$/.test(n) || /^[:_\u0080-\u{10FFFF}][-.:_A-Za-z0-9\u0080-\u{10FFFF}]*$/u.test(n))) {
        throw domError('InvalidCharacterError', `Failed to execute 'createElement' on 'Document': The tag name provided ('${n}') is not a valid name.`);
      }
      const id = H('create', n);
      if (id === null) throw domError('InvalidCharacterError', `'${tag}' is not a valid name.`);
      const el = wrap(id);
      // A media element's `muted` starts from its attribute at creation.
      if (el instanceof HTMLMediaElement) mediaState(el);
      if (el instanceof HTMLScriptElement) forceAsync.add(el);
      return el;
    }
    // The document keeps no namespaces; an SVG element's names keep
    // their case (DOM §4.5, §4.9).
    createElementNS(ns, tag) {
      const local = String(tag).replace(/^.*:/, '');
      if (ns !== 'http://www.w3.org/2000/svg') return this.createElement(local);
      const id = H('create', local, true);
      if (id === null) throw domError('InvalidCharacterError', `'${tag}' is not a valid name.`);
      return wrap(id);
    }
    createTextNode(s) { return wrap(H('text', String(s))); }
    createComment(s) { return wrap(H('comment', String(s))); }
    createDocumentFragment() { return wrap(H('fragment')); }
    // DOM §4.5 createEvent: an uninitialized event of the named
    // interface, for the legacy init*Event methods.
    createEvent(name) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'createEvent' on 'Document': 1 argument required, but only 0 present.");
      const k = String(name).toLowerCase();
      const cls = {
        event: Event, events: Event, htmlevents: Event, svgevents: Event, customevent: CustomEvent, uievent: UIEvent, uievents: UIEvent,
        mouseevent: MouseEvent, mouseevents: MouseEvent, keyboardevent: KeyboardEvent, focusevent: FocusEvent, messageevent: MessageEvent,
        textevent: UIEvent, compositionevent: CompositionEvent, dragevent: DragEvent, touchevent: TouchEvent, hashchangeevent: HashChangeEvent,
        storageevent: StorageEvent, beforeunloadevent: BeforeUnloadEvent, devicemotionevent: Event, deviceorientationevent: DeviceOrientationEvent,
      }[k];
      if (!cls) throw domError('NotSupportedError', `Failed to execute 'createEvent' on 'Document': The provided event type ('${name}') is invalid.`);
      return new cls('');
    }
    // A frame's document has the focus when its <iframe> is its parent's
    // focused element, in a focused document (HTML §6.6.3).
    hasFocus() {
      if (this !== document) return false;
      if (!joined) return true;
      try { return joined.parent.document.activeElement === joined.frameElement && joined.parent.document.hasFocus(); } catch (e) { return false; }
    }
    // HTML §8.4.3 `document.write`: the text goes into the parser's input
    // at the insertion point and is parsed at once (ADR-0067). Inline
    // scripts it contains run before `write` returns; an external one
    // blocks the parser until the running script is done. Without an
    // insertion point, a write from an external script does nothing and
    // any other opens the document anew.
    write(...parts) { docWrite(this, parts.map(String).join('')); }
    writeln(...parts) { docWrite(this, parts.map(String).join('') + '\n'); }
    open() {
      if (this === document && H('docOpen')) {
        docState = 'loading';
        // HTML §8.4.1 step 12: the document takes the entry document's URL.
        // Only its creator's scripts reach a frame's initial about:blank
        // document, so that is its parent's.
        if (joined && H('url') === 'about:blank') {
          try { setDocumentUrl(String(joined.parent.location.href)); } catch (e) { /* closed parent */ }
        }
      }
      return this;
    }
    close() {
      if (this !== document) return;
      runWritten(H('docClose'));
      if (!H('parserFinished') || docState !== 'loading') return;
      // HTML §13.2.7 "the end", for the script-created parser: the
      // document's DOMContentLoaded and load, and a frame's `load` at its
      // element (HTML §4.8.5).
      docState = 'interactive';
      firePlatformEvent(document, 'readystatechange');
      firePlatformEvent(document, 'DOMContentLoaded', { bubbles: true });
      docState = 'complete';
      firePlatformEvent(document, 'readystatechange');
      firePlatformEvent(g, 'load');
      if (joined && joined.frameElement && !realmClosed) {
        try { joined.frameLoad(joined.frameElement); } catch (e) { reportError(e); }
      }
    }
  }
  defineMixin(Document, parentNodeMixin);
  // Runs the scripts the parser stops at while parsing written text,
  // each before the parser goes on (`docWriteResume`).
  function runWritten(r) {
    while (r) {
      const [id, text] = r;
      const previous = H('setCurrentScript', id);
      try { (0, eval)(text); } catch (e) { reportError(e); } finally { H('setCurrentScript', previous); }
      r = H('docWriteResume');
    }
  }
  function docWrite(doc, text) {
    if (doc !== document) return;
    const state = H('parserState');
    if (state === 'ignore') return;
    if (state === 'legacy') {
      // A document parsed whole up front (no source): after the script.
      const frag = wrap(H('parseFragment', text));
      const s = doc.currentScript;
      if (s && s.parentNode) insert(s.parentNode, frag, s.nextSibling);
      else if (doc.body) insert(doc.body, frag, null);
      return;
    }
    if (state === 'open') doc.open();
    runWritten(H('docWrite', text));
  }
  Object.defineProperty(Document.prototype, 'cookie', {
    get() {
      if (opaqueOrigin) throw domError('SecurityError', "Failed to read the 'cookie' property from 'Document': The document is sandboxed and lacks the 'allow-same-origin' flag.");
      return H('cookieGet');
    },
    set(v) {
      if (opaqueOrigin) throw domError('SecurityError', "Failed to set the 'cookie' property on 'Document': The document is sandboxed and lacks the 'allow-same-origin' flag.");
      H('cookieSet', String(v));
    },
    enumerable: true,
    configurable: true,
  });
  // An HTML document is an HTMLDocument (HTML §3.1.1; every document here
  // is one). Its `readyState` is the prototype's accessor and `location`
  // its own property, as in browsers.
  class HTMLDocument extends Document {}
  // A frame realm's document has been loaded already (ADR-0070), unless
  // the realm runs the frame's scripts, which load it.
  let docState = joined && !joined.scripts ? 'complete' : 'loading';
  Object.defineProperty(Document.prototype, 'readyState', { get() { return this === document ? docState : 'complete'; }, enumerable: true, configurable: true });
  const docRootId = joined ? H('docRoot') : 0;
  const document = new HTMLDocument(docRootId);
  Object.defineProperty(document, 'location', { get() { return location; }, set(v) { location.assign(v); }, enumerable: true });
  cache.set(docRootId, document);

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
  // Web IDL §3.14.1's legacy codes, by name and constant.
  const LEGACY_CODES = [['IndexSizeError', 'INDEX_SIZE_ERR', 1], ['', 'DOMSTRING_SIZE_ERR', 2], ['HierarchyRequestError', 'HIERARCHY_REQUEST_ERR', 3],
    ['WrongDocumentError', 'WRONG_DOCUMENT_ERR', 4], ['InvalidCharacterError', 'INVALID_CHARACTER_ERR', 5], ['', 'NO_DATA_ALLOWED_ERR', 6],
    ['NoModificationAllowedError', 'NO_MODIFICATION_ALLOWED_ERR', 7], ['NotFoundError', 'NOT_FOUND_ERR', 8], ['NotSupportedError', 'NOT_SUPPORTED_ERR', 9],
    ['InUseAttributeError', 'INUSE_ATTRIBUTE_ERR', 10], ['InvalidStateError', 'INVALID_STATE_ERR', 11], ['SyntaxError', 'SYNTAX_ERR', 12],
    ['InvalidModificationError', 'INVALID_MODIFICATION_ERR', 13], ['NamespaceError', 'NAMESPACE_ERR', 14], ['InvalidAccessError', 'INVALID_ACCESS_ERR', 15],
    ['', 'VALIDATION_ERR', 16], ['TypeMismatchError', 'TYPE_MISMATCH_ERR', 17], ['SecurityError', 'SECURITY_ERR', 18], ['NetworkError', 'NETWORK_ERR', 19],
    ['AbortError', 'ABORT_ERR', 20], ['URLMismatchError', 'URL_MISMATCH_ERR', 21], ['QuotaExceededError', 'QUOTA_EXCEEDED_ERR', 22],
    ['TimeoutError', 'TIMEOUT_ERR', 23], ['InvalidNodeTypeError', 'INVALID_NODE_TYPE_ERR', 24], ['DataCloneError', 'DATA_CLONE_ERR', 25]];
  const exceptions = new WeakMap(); // DOMException → { name, message }
  const exceptionOf = (e) => { const s = exceptions.get(e); if (!s) throw new TypeError('Illegal invocation'); return s; };
  class DOMException extends Error {
    constructor(message, name) {
      super();
      exceptions.set(this, { message: message === undefined ? '' : String(message), name: name === undefined ? 'Error' : String(name) });
      if (Error.captureStackTrace) Error.captureStackTrace(this, new.target); // headed by the name and message
    }
    get name() { return exceptionOf(this).name; }
    get message() { return exceptionOf(this).message; }
    get code() { const { name } = exceptionOf(this); const c = LEGACY_CODES.find((x) => x[0] === name); return c ? c[2] : 0; }
  }
  for (const [, k, value] of LEGACY_CODES) {
    for (const o of [DOMException, DOMException.prototype]) Object.defineProperty(o, k, { value, enumerable: true });
  }

  // application/x-www-form-urlencoded (URL §5).
  const formEncode = (s) => encodeURIComponent(s).replace(/%20/g, '+').replace(/[!'()~]/g, (c) => '%' + c.charCodeAt(0).toString(16).toUpperCase());
  const formDecode = (s) => { try { return decodeURIComponent(s.replace(/\+/g, ' ')); } catch (e) { return s; } };
  class URLSearchParams {
    constructor(init) {
      this[$$p] = [];
      this[$$url] = null;
      if (init === undefined || init === null) return;
      if (typeof init === 'object' && typeof init[Symbol.iterator] === 'function') {
        for (const pair of init) {
          const a = Array.from(pair);
          if (a.length !== 2) throw new TypeError('Each query pair must be an iterable [name, value] tuple');
          this[$$p].push([String(a[0]), String(a[1])]);
        }
      } else if (typeof init === 'object') {
        for (const k of Object.keys(init)) this[$$p].push([k, String(init[k])]);
      } else {
        hm(this, $$parse).call(this, String(init));
      }
    }
    [$$parse](s) {
      this[$$p] = [];
      for (const part of s.replace(/^\?/, '').split('&')) {
        if (!part) continue;
        const i = part.indexOf('=');
        this[$$p].push(i < 0 ? [formDecode(part), ''] : [formDecode(part.slice(0, i)), formDecode(part.slice(i + 1))]);
      }
    }
    [$$update]() { if (this[$$url]) hm(this[$$url], $$setSearch).call(this[$$url], this.toString()); }
    get size() { return this[$$p].length; }
    append(k, v) { this[$$p].push([String(k), String(v)]); hm(this, $$update).call(this); }
    delete(k) { k = String(k); this[$$p] = this[$$p].filter((p) => p[0] !== k); hm(this, $$update).call(this); }
    get(k) { const p = this[$$p].find((x) => x[0] === String(k)); return p ? p[1] : null; }
    getAll(k) { return this[$$p].filter((x) => x[0] === String(k)).map((x) => x[1]); }
    has(k) { return this[$$p].some((x) => x[0] === String(k)); }
    set(k, v) {
      k = String(k);
      const i = this[$$p].findIndex((x) => x[0] === k);
      if (i < 0) this[$$p].push([k, String(v)]);
      else { this[$$p][i][1] = String(v); this[$$p] = this[$$p].filter((x, j) => j <= i || x[0] !== k); }
      hm(this, $$update).call(this);
    }
    sort() { this[$$p].sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0)); hm(this, $$update).call(this); }
    forEach(fn, self) { for (const [k, v] of this[$$p]) fn.call(self, v, k, this); }
    *entries() { for (const p of this[$$p]) yield [p[0], p[1]]; }
    *keys() { for (const p of this[$$p]) yield p[0]; }
    *values() { for (const p of this[$$p]) yield p[1]; }
    [Symbol.iterator]() { return this.entries(); }
    toString() { return this[$$p].map(([k, v]) => formEncode(k) + '=' + formEncode(v)).join('&'); }
  }

  const URL_FIELDS = ['href', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'origin'];
  class URL {
    constructor(url, base) {
      const parts = H('urlParts', String(url), base === undefined ? null : String(base));
      if (parts === null) throw new TypeError(`Failed to construct 'URL': Invalid URL`);
      hm(this, $$set).call(this, parts);
    }
    [$$set](parts) {
      URL_FIELDS.forEach((f, i) => { this[Symbol.for('chrominos.' + f)] = parts[i]; });
      if (this[$$sp]) hm(this[$$sp], $$parse).call(this[$$sp], this[$$search]); // keep the live searchParams
    }
    [$$reparse](href) { const p = H('urlParts', href, null); if (p !== null) hm(this, $$set).call(this, p); }
    [$$build](o) {
      const v = (f) => (o[f] !== undefined ? o[f] : this[Symbol.for('chrominos.' + f)]);
      const auth = v('username') ? v('username') + (v('password') ? ':' + v('password') : '') + '@' : '';
      const special = /^(https?|wss?|ftp|file):$/.test(v('protocol'));
      return v('protocol') + (special || this[$$host] ? '//' : '') + auth + v('host') + v('pathname') + v('search') + v('hash');
    }
    [$$setSearch](s) { hm(this, $$reparse).call(this, hm(this, $$build).call(this, { search: s ? '?' + s : '' })); }
    static canParse(url, base) { return H('urlParts', String(url), base === undefined ? null : String(base)) !== null; }
    static parse(url, base) { try { return new URL(url, base); } catch (e) { return null; } }
    get searchParams() {
      if (!this[$$sp]) { this[$$sp] = new URLSearchParams(this[$$search]); this[$$sp][$$url] = this; }
      return this[$$sp];
    }
    get origin() { return this[$$origin]; }
    get href() { return this[$$href]; }
    set href(v) { const p = H('urlParts', String(v), null); if (p === null) throw new TypeError(`Failed to set the 'href' property on 'URL': Invalid URL`); hm(this, $$set).call(this, p); }
    toString() { return this[$$href]; }
    toJSON() { return this[$$href]; }
  }
  for (const f of URL_FIELDS.slice(1, 10)) {
    Object.defineProperty(URL.prototype, f, {
      get() { return this[Symbol.for('chrominos.' + f)]; },
      set(v) {
        v = String(v);
        if (f === 'protocol') v = v.replace(/:?$/, ':');
        else if (f === 'search') v = v && !v.startsWith('?') ? '?' + v : v === '?' ? '' : v;
        else if (f === 'hash') v = v && !v.startsWith('#') ? '#' + v : v === '#' ? '' : v;
        else if (f === 'pathname') v = v.startsWith('/') ? v : '/' + v;
        const o = { [f]: v };
        if (f === 'hostname') o.host = v + (this[$$port] ? ':' + this[$$port] : '');
        if (f === 'port') o.host = this[$$hostname] + (v ? ':' + v : '');
        hm(this, $$reparse).call(this, hm(this, $$build).call(this, o));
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
  // TextDecoder (Encoding §7.2) with the UTF-8 decoder of §9.1.1: invalid
  // sequences become U+FFFD (or throw when `fatal`), a leading BOM is
  // dropped unless `ignoreBOM`, and `{stream: true}` keeps a partial
  // sequence for the next call.
  const DEC = Symbol('decoder');
  // Encoding §4.2's labels of the encodings decoded here.
  const TEXT_LABELS = { __proto__: null };
  for (const l of ['unicode-1-1-utf-8', 'unicode11utf8', 'unicode20utf8', 'utf-8', 'utf8', 'x-unicode20utf8']) TEXT_LABELS[l] = 'utf-8';
  for (const l of ['unicodefffe', 'utf-16be']) TEXT_LABELS[l] = 'utf-16be';
  for (const l of ['csunicode', 'iso-10646-ucs-2', 'ucs-2', 'unicode', 'unicodefeff', 'utf-16', 'utf-16le']) TEXT_LABELS[l] = 'utf-16le';
  class TextDecoder {
    constructor(label, options) {
      // Encoding §4.2: labels are trimmed of ASCII whitespace only.
      const l = String(label === undefined ? 'utf-8' : label).replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, '').toLowerCase();
      const enc = TEXT_LABELS[l];
      if (!enc) throw new RangeError(`Failed to construct 'TextDecoder': The encoding label provided ('${label}') is invalid.`);
      const o = options == null ? {} : options;
      this[DEC] = { enc, fatal: !!o.fatal, ignoreBOM: !!o.ignoreBOM, need: 0, seen: 0, cp: 0, lower: 0x80, upper: 0xbf, bomSeen: false, lead: -1, surrogate: -1 };
    }
    get encoding() { return this[DEC].enc; }
    get fatal() { return this[DEC].fatal; }
    get ignoreBOM() { return this[DEC].ignoreBOM; }
    decode(buf, options) {
      const d = this[DEC];
      const stream = !!(options && options.stream);
      let b;
      if (buf === undefined || buf === null) b = new Uint8Array(0);
      else if (buf instanceof ArrayBuffer) b = new Uint8Array(buf);
      else if (ArrayBuffer.isView(buf)) b = new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
      else throw new TypeError("Failed to execute 'decode' on 'TextDecoder': The provided value is not of type '(ArrayBuffer or ArrayBufferView)'.");
      const units = [];
      let out = '';
      const flush = () => { out += String.fromCharCode.apply(null, units); units.length = 0; };
      const emit = (cp) => {
        if (!d.bomSeen) {
          d.bomSeen = true;
          if (cp === 0xfeff && !d.ignoreBOM) return;
        }
        if (cp > 0xffff) { cp -= 0x10000; units.push(0xd800 + (cp >> 10), 0xdc00 + (cp & 0x3ff)); } else units.push(cp);
        if (units.length > 8000) flush();
      };
      const error = () => {
        d.need = 0; d.seen = 0; d.cp = 0; d.lower = 0x80; d.upper = 0xbf;
        if (d.fatal) { d.bomSeen = false; throw new TypeError("Failed to execute 'decode' on 'TextDecoder': The encoded data was not valid."); }
        emit(0xfffd);
      };
      if (d.enc !== 'utf-8') {
        // The UTF-16 decoder (Encoding §14.2.1): code units from byte
        // pairs; a lone surrogate or a trailing odd byte is an error.
        const be = d.enc === 'utf-16be';
        const bad = () => {
          if (d.fatal) { d.lead = -1; d.surrogate = -1; d.bomSeen = false; throw new TypeError("Failed to execute 'decode' on 'TextDecoder': The encoded data was not valid."); }
          emit(0xfffd);
        };
        for (let i = 0; i < b.length; i++) {
          if (d.lead < 0) { d.lead = b[i]; continue; }
          const unit = be ? (d.lead << 8) | b[i] : (b[i] << 8) | d.lead;
          d.lead = -1;
          if (d.surrogate >= 0) {
            const lead = d.surrogate;
            d.surrogate = -1;
            if (unit >= 0xdc00 && unit <= 0xdfff) { emit(0x10000 + ((lead - 0xd800) << 10) + (unit - 0xdc00)); continue; }
            bad();
          }
          if (unit >= 0xd800 && unit <= 0xdbff) d.surrogate = unit;
          else if (unit >= 0xdc00 && unit <= 0xdfff) bad();
          else emit(unit);
        }
        if (!stream) {
          if (d.lead >= 0 || d.surrogate >= 0) { d.lead = -1; d.surrogate = -1; bad(); }
          d.bomSeen = false;
        }
        flush();
        return out;
      }
      for (let i = 0; i < b.length; i++) {
        const c = b[i];
        if (d.need === 0) {
          if (c <= 0x7f) emit(c);
          else if (c >= 0xc2 && c <= 0xdf) { d.need = 1; d.cp = c & 0x1f; }
          else if (c >= 0xe0 && c <= 0xef) {
            if (c === 0xe0) d.lower = 0xa0;
            if (c === 0xed) d.upper = 0x9f;
            d.need = 2; d.cp = c & 0xf;
          } else if (c >= 0xf0 && c <= 0xf4) {
            if (c === 0xf0) d.lower = 0x90;
            if (c === 0xf4) d.upper = 0x8f;
            d.need = 3; d.cp = c & 0x7;
          } else error();
          continue;
        }
        if (c < d.lower || c > d.upper) { error(); i--; continue; } // the byte is looked at again
        d.lower = 0x80; d.upper = 0xbf;
        d.cp = (d.cp << 6) | (c & 0x3f);
        if (++d.seen !== d.need) continue;
        const cp = d.cp;
        d.need = 0; d.seen = 0; d.cp = 0;
        emit(cp);
      }
      if (!stream) {
        if (d.need !== 0) error();
        d.bomSeen = false;
      }
      flush();
      return out;
    }
  }

  // AbortController / AbortSignal (DOM §3.1).
  class AbortSignal extends EventTarget {
    constructor() { super(); this.aborted = false; this.reason = undefined; this.onabort = null; }
    throwIfAborted() { if (this.aborted) throw this.reason; }
    [$$abort](reason) {
      if (this.aborted) return;
      this.aborted = true;
      this.reason = reason === undefined ? new DOMException('signal is aborted without reason', 'AbortError') : reason;
      firePlatformEvent(this, 'abort');
    }
    static abort(reason) { const s = new AbortSignal(); hm(s, $$abort).call(s, reason); return s; }
    static timeout(ms) {
      const s = new AbortSignal();
      addTimer(() => hm(s, $$abort).call(s, new DOMException('signal timed out', 'TimeoutError')), ms, [], false);
      return s;
    }
    static any(signals) {
      const s = new AbortSignal();
      for (const x of signals) {
        if (x.aborted) { hm(s, $$abort).call(s, x.reason); break; }
        x.addEventListener('abort', () => hm(s, $$abort).call(s, x.reason));
      }
      return s;
    }
  }
  class AbortController {
    constructor() { this.signal = new AbortSignal(); }
    abort(reason) { hm(this.signal, $$abort).call(this.signal, reason); }
  }

  // Headers (Fetch §5.2): case-insensitive, combined with ", ".
  // Headers with the "request-no-cors" guard (Fetch §5.1) take only what a
  // form could send; the rest is left out without a word.
  const guard = Symbol('guard');
  const noCorsSafe = (name, value) => value.length <= 128 && (name === 'content-type'
    ? ['application/x-www-form-urlencoded', 'multipart/form-data', 'text/plain'].includes(value.split(';')[0].trim().toLowerCase())
    : name === 'accept' || name === 'accept-language' || name === 'content-language');
  class Headers {
    constructor(init) {
      Object.defineProperty(this, guard, { value: init && init[guard] || null });
      if (init && init[guard]) init = init.from;
      this[$$h] = [];
      if (init instanceof Headers) init.forEach((v, k) => this.append(k, v));
      else if (init && typeof init[Symbol.iterator] === 'function') for (const [k, v] of init) this.append(k, v);
      else if (init && typeof init === 'object') for (const k of Object.keys(init)) this.append(k, init[k]);
    }
    append(k, v) {
      const name = String(k).toLowerCase(), value = String(v).trim();
      if (this[guard] === 'no-cors') {
        const all = this.get(name);
        if (!noCorsSafe(name, all === null ? value : all + ', ' + value)) return;
      }
      this[$$h].push([name, value]);
    }
    set(k, v) {
      if (this[guard] === 'no-cors' && !noCorsSafe(String(k).toLowerCase(), String(v).trim())) return;
      this.delete(k); this.append(k, v);
    }
    delete(k) { k = String(k).toLowerCase(); this[$$h] = this[$$h].filter((x) => x[0] !== k); }
    get(k) {
      k = String(k).toLowerCase();
      const v = this[$$h].filter((x) => x[0] === k).map((x) => x[1]);
      return v.length ? v.join(', ') : null;
    }
    has(k) { k = String(k).toLowerCase(); return this[$$h].some((x) => x[0] === k); }
    getSetCookie() { return []; }
    *entries() {
      const names = [...new Set(this[$$h].map((x) => x[0]))].sort();
      for (const n of names) yield [n, this.get(n)];
    }
    *keys() { for (const [k] of this.entries()) yield k; }
    *values() { for (const [, v] of this.entries()) yield v; }
    forEach(fn, self) { for (const [k, v] of this.entries()) fn.call(self, v, k, this); }
    [Symbol.iterator]() { return this.entries(); }
  }

  // Request bodies: strings, URLSearchParams, typed arrays, JSON-able
  // objects stringified like Chrome's `String(body)`.
  // A body of bytes, kept as a binary string (one char per byte): what
  // crosses to the host unchanged. Text bodies stay strings (UTF-8 on the
  // wire).
  class Bin { constructor(str) { this.str = str; } }
  const binOf = (u8) => {
    let out = '';
    for (let i = 0; i < u8.length; i += 8192) out += String.fromCharCode.apply(null, u8.subarray(i, i + 8192));
    return new Bin(out);
  };
  const bytesOfBin = (str) => {
    const b = new Uint8Array(str.length);
    for (let i = 0; i < str.length; i++) b[i] = str.charCodeAt(i);
    return b;
  };
  // Fetch §5.2 "extract a body": a string, or a Bin for bytes (BufferSource,
  // Blob), setting the default Content-Type. `null` for no body.
  function bodyText(body, headers) {
    if (body === undefined || body === null) return null;
    if (body instanceof Bin) return body;
    const type = (t) => { if (t && !headers.has('content-type')) headers.set('content-type', t); };
    if (body instanceof URLSearchParams) {
      type('application/x-www-form-urlencoded;charset=UTF-8');
      return body.toString();
    }
    if (body instanceof ArrayBuffer) return binOf(new Uint8Array(body));
    if (ArrayBuffer.isView(body)) return binOf(new Uint8Array(body.buffer, body.byteOffset, body.byteLength));
    if (body instanceof Blob) { type(body.type); return binOf(body[$$bytes]); }
    if (body instanceof FormData) {
      const [bytes, boundary] = multipart(body);
      type('multipart/form-data; boundary=' + boundary);
      return binOf(bytes);
    }
    type('text/plain;charset=UTF-8');
    return String(body);
  }
  // netStart's body and binary-flag arguments for a body from bodyText.
  const wireBody = (b) => (b instanceof Bin ? [b.str, true] : [b, false]);
  // A body's bytes: the raw response bytes when the host sent them (they
  // differ from the text), else the body's own.
  const bodyBytes = (body, raw) => (raw != null ? bytesOfBin(raw) : body instanceof Bin ? bytesOfBin(body.str) : new TextEncoder().encode(body));

  // ---- WHATWG Streams (default readers and writers; no byte streams,
  // BYOB readers or transferring). Enough for libraries that build and
  // consume streams (Next.js's server-component payload, fetch bodies).
  const sKey = Symbol('stream');
  const resolved = (v) => Promise.resolve(v);
  const sizeOf = (strategy) => {
    const s = strategy && strategy.size;
    if (s !== undefined && typeof s !== 'function') throw new TypeError('Failed to construct: size must be a function');
    return s ? (c) => s(c) : () => 1;
  };
  const hwmOf = (strategy, d) => {
    const h = strategy && strategy.highWaterMark !== undefined ? Number(strategy.highWaterMark) : d;
    if (Number.isNaN(h) || h < 0) throw new RangeError('Failed to construct: highWaterMark must be a non-negative number');
    return h;
  };
  const deferred = () => { let resolve, reject; const promise = new Promise((a, b) => { resolve = a; reject = b; }); return { promise, resolve, reject }; };
  const quiet = (p) => { p.catch(() => {}); return p; };

  class ReadableStreamDefaultController {
    constructor() { throw new TypeError('Illegal constructor'); }
    get desiredSize() { const s = this[sKey]; return s.state === 'errored' ? null : s.state === 'closed' ? 0 : s.hwm - s.queueSize; }
    enqueue(chunk) {
      const s = this[sKey];
      if (s.closeRequested || s.state !== 'readable') throw new TypeError('Failed to execute \'enqueue\' on \'ReadableStreamDefaultController\': Cannot enqueue a chunk into a readable stream that is closed or has been requested to be closed');
      if (s.reader && s.reader.requests.length) s.reader.requests.shift().resolve({ done: false, value: chunk });
      else {
        let size;
        try { size = s.size(chunk); } catch (e) { rsError(s, e); throw e; }
        s.queue.push([chunk, size]);
        s.queueSize += size;
      }
      rsPullIfNeeded(s);
    }
    close() {
      const s = this[sKey];
      if (s.closeRequested || s.state !== 'readable') throw new TypeError('Failed to execute \'close\' on \'ReadableStreamDefaultController\': Cannot close a readable stream that has already been requested to be closed');
      s.closeRequested = true;
      if (!s.queue.length) rsClose(s);
    }
    error(e) { const s = this[sKey]; if (s.state === 'readable') rsError(s, e); }
  }
  function rsClose(s) {
    s.state = 'closed';
    const r = s.reader;
    if (r) { for (const q of r.requests.splice(0)) q.resolve({ done: true, value: undefined }); r.closedP.resolve(undefined); }
  }
  function rsError(s, e) {
    s.state = 'errored'; s.storedError = e; s.queue = []; s.queueSize = 0;
    const r = s.reader;
    if (r) { for (const q of r.requests.splice(0)) q.reject(e); r.closedP.reject(e); quiet(r.closedP.promise); }
  }
  function rsPullIfNeeded(s) {
    if (!s.started || s.state !== 'readable' || s.closeRequested || !s.source.pull) return;
    const wanted = (s.reader && s.reader.requests.length > 0) || s.hwm - s.queueSize > 0;
    if (!wanted) return;
    if (s.pulling) { s.pullAgain = true; return; }
    s.pulling = true;
    let p;
    try { p = resolved(s.source.pull.call(s.underlying, s.controller)); } catch (e) { p = Promise.reject(e); }
    p.then(() => { s.pulling = false; if (s.pullAgain) { s.pullAgain = false; rsPullIfNeeded(s); } }, (e) => { if (s.state === 'readable') rsError(s, e); });
  }
  function rsCancel(s, reason) {
    s.disturbed = true;
    if (s.state === 'closed') return resolved(undefined);
    if (s.state === 'errored') return Promise.reject(s.storedError);
    s.queue = []; s.queueSize = 0;
    rsClose(s);
    let p;
    try { p = resolved(s.source.cancel ? s.source.cancel.call(s.underlying, reason) : undefined); } catch (e) { p = Promise.reject(e); }
    return p.then(() => undefined);
  }
  function rsRead(s) {
    s.disturbed = true;
    if (s.state === 'closed') return resolved({ done: true, value: undefined });
    if (s.state === 'errored') return Promise.reject(s.storedError);
    if (s.queue.length) {
      const [chunk, size] = s.queue.shift();
      s.queueSize -= size;
      if (s.closeRequested && !s.queue.length) rsClose(s); else rsPullIfNeeded(s);
      return resolved({ done: false, value: chunk });
    }
    const d = deferred();
    s.reader.requests.push(d);
    rsPullIfNeeded(s);
    return d.promise;
  }

  class ReadableStreamDefaultReader {
    constructor(stream) {
      if (!(stream instanceof ReadableStream)) throw new TypeError('Failed to construct \'ReadableStreamDefaultReader\': parameter 1 is not of type \'ReadableStream\'.');
      const s = stream[sKey];
      if (s.reader) throw new TypeError('Failed to construct \'ReadableStreamDefaultReader\': ReadableStream is locked');
      this[sKey] = { stream: s, requests: [], closedP: deferred() };
      s.reader = this[sKey];
      if (s.state === 'closed') this[sKey].closedP.resolve(undefined);
      else if (s.state === 'errored') { this[sKey].closedP.reject(s.storedError); quiet(this[sKey].closedP.promise); }
    }
    get closed() { return this[sKey].closedP.promise; }
    read() {
      const r = this[sKey];
      if (!r.stream) return Promise.reject(new TypeError('Failed to execute \'read\' on \'ReadableStreamDefaultReader\': This readable stream reader has been released and cannot be used to read from its previous owner stream'));
      return rsRead(r.stream);
    }
    cancel(reason) { const r = this[sKey]; return r.stream ? rsCancel(r.stream, reason) : Promise.reject(new TypeError('This readable stream reader has been released')); }
    releaseLock() {
      const r = this[sKey];
      if (!r.stream) return;
      const err = new TypeError('Releasing reader');
      for (const q of r.requests.splice(0)) q.reject(err);
      if (r.stream.state === 'readable') { r.closedP.reject(err); quiet(r.closedP.promise); }
      r.closedP = deferred(); r.closedP.reject(err); quiet(r.closedP.promise);
      r.stream.reader = null; r.stream = null;
    }
  }

  class ReadableStream {
    constructor(source, strategy) {
      source = source === undefined || source === null ? {} : source;
      if (source.type !== undefined && String(source.type) !== 'bytes') throw new TypeError('Failed to construct \'ReadableStream\': The provided value \'' + source.type + '\' is not a valid enum value of type ReadableStreamType.');
      const s = {
        state: 'readable', queue: [], queueSize: 0, started: false, pulling: false, pullAgain: false, closeRequested: false, disturbed: false,
        reader: null, storedError: undefined, underlying: source,
        source: { pull: source.pull, cancel: source.cancel },
        size: sizeOf(strategy), hwm: hwmOf(strategy, source.type === 'bytes' ? 0 : 1),
      };
      this[sKey] = s;
      const c = Object.create(ReadableStreamDefaultController.prototype);
      c[sKey] = s;
      s.controller = c;
      let start;
      try { start = source.start ? source.start.call(source, c) : undefined; } catch (e) { throw e; }
      resolved(start).then(() => { s.started = true; rsPullIfNeeded(s); }, (e) => { if (s.state === 'readable') rsError(s, e); });
    }
    get locked() { return !!this[sKey].reader; }
    cancel(reason) { return this.locked ? Promise.reject(new TypeError('Failed to execute \'cancel\' on \'ReadableStream\': Cannot cancel a locked stream')) : rsCancel(this[sKey], reason); }
    getReader(opts) {
      if (opts && opts.mode !== undefined) throw new TypeError('Failed to execute \'getReader\' on \'ReadableStream\': BYOB readers are not supported');
      return new ReadableStreamDefaultReader(this);
    }
    tee() {
      const reader = this.getReader();
      let canceled = 0;
      const branches = [];
      const pump = () => reader.read().then(({ value, done }) => {
        for (const b of branches) {
          if (b.dead) continue;
          try { done ? b.c.close() : b.c.enqueue(value); } catch (e) { /* branch closed */ }
        }
      }, (e) => { for (const b of branches) if (!b.dead) b.c.error(e); });
      const make = () => {
        const b = { dead: false, c: null };
        branches.push(b);
        return new ReadableStream({
          start(c) { b.c = c; },
          pull() { return pump(); },
          cancel() { b.dead = true; if (++canceled === 2) return reader.cancel(); },
        }, { highWaterMark: 0 });
      };
      return [make(), make()];
    }
    pipeTo(dest, opts) {
      opts = opts || {};
      if (this.locked) return Promise.reject(new TypeError('Failed to execute \'pipeTo\' on \'ReadableStream\': Cannot pipe a locked stream'));
      if (!(dest instanceof WritableStream)) return Promise.reject(new TypeError('Failed to execute \'pipeTo\' on \'ReadableStream\': parameter 1 is not of type \'WritableStream\'.'));
      if (dest.locked) return Promise.reject(new TypeError('Failed to execute \'pipeTo\' on \'ReadableStream\': Cannot pipe to a locked stream'));
      const reader = this.getReader();
      const writer = dest.getWriter();
      const signal = opts.signal;
      return new Promise((resolve, reject) => {
        let done = false;
        const finish = (err, isErr) => {
          if (done) return;
          done = true;
          reader.releaseLock(); writer.releaseLock();
          if (isErr) reject(err); else resolve(undefined);
        };
        if (signal) {
          const onAbort = () => {
            const reason = signal.reason;
            const tasks = [];
            if (!opts.preventAbort) tasks.push(dest[sKey].state === 'writable' ? wsAbort(dest[sKey], reason) : resolved());
            if (!opts.preventCancel) tasks.push(rsCancel(this[sKey], reason));
            Promise.all(tasks).then(() => finish(reason, true), (e) => finish(e, true));
          };
          if (signal.aborted) { onAbort(); return; }
          signal.addEventListener('abort', onAbort, { once: true });
        }
        const step = () => {
          if (done) return;
          writer.ready.then(() => reader.read()).then(({ value, done: end }) => {
            if (end) {
              if (opts.preventClose) finish();
              else writer.close().then(() => finish(), (e) => finish(e, true));
              return;
            }
            quiet(writer.write(value));
            step();
          }, (e) => {
            // The source errored (or the destination did).
            if (this[sKey].state === 'errored') {
              if (!opts.preventAbort) quiet(writer.abort(e));
              finish(e, true);
            } else {
              if (!opts.preventCancel) quiet(reader.cancel(e));
              finish(e, true);
            }
          });
        };
        writer.closed.catch((e) => { if (!done) { if (!opts.preventCancel) quiet(reader.cancel(e)); finish(e, true); } });
        step();
      });
    }
    pipeThrough(pair, opts) {
      if (!pair || !(pair.writable instanceof WritableStream) || !(pair.readable instanceof ReadableStream)) throw new TypeError('Failed to execute \'pipeThrough\' on \'ReadableStream\': Failed to read the \'readable\' property from \'ReadableWritablePair\'');
      if (this.locked) throw new TypeError('Failed to execute \'pipeThrough\' on \'ReadableStream\': Cannot pipe a locked stream');
      quiet(this.pipeTo(pair.writable, opts));
      return pair.readable;
    }
    values(opts) {
      const reader = this.getReader();
      const preventCancel = !!(opts && opts.preventCancel);
      const it = {
        next() { return reader.read().then((r) => { if (r.done) reader.releaseLock(); return r; }); },
        return(value) {
          const p = preventCancel ? resolved() : reader.cancel(value);
          return p.then(() => { reader.releaseLock(); return { done: true, value }; });
        },
        [Symbol.asyncIterator]() { return this; },
      };
      Object.setPrototypeOf(it, Object.getPrototypeOf(Object.getPrototypeOf((async function* () {})())));
      return it;
    }
    [Symbol.asyncIterator](opts) { return this.values(opts); }
  }

  // Writable streams: chunks are written one at a time, in order.
  class WritableStreamDefaultController {
    constructor() { throw new TypeError('Illegal constructor'); }
    get signal() { return this[sKey].abortController.signal; }
    error(e) { const s = this[sKey]; if (s.state === 'writable') wsError(s, e); }
  }
  function wsError(s, e) {
    if (s.state === 'errored') return;
    s.state = 'errored'; s.storedError = e;
    for (const w of s.queue.splice(0)) w.d.reject(e);
    const wr = s.writer;
    if (wr) { wr.closedP.reject(e); quiet(wr.closedP.promise); if (wr.readyP.settled) wr.readyP = deferred(); wr.readyP.reject(e); quiet(wr.readyP.promise); }
  }
  function wsBackpressure(s) {
    const wr = s.writer;
    if (!wr || s.state !== 'writable') return;
    const pressure = s.hwm - s.queueSize <= 0;
    if (pressure && wr.readyP.settled) { wr.readyP = deferred(); wr.readyP.settled = false; }
    else if (!pressure && !wr.readyP.settled) { wr.readyP.settled = true; wr.readyP.resolve(undefined); }
  }
  function wsAdvance(s) {
    if (!s.started || s.inFlight || s.state !== 'writable') return;
    const next = s.queue[0];
    if (!next) return;
    s.inFlight = true;
    let p;
    try {
      p = next.close ? resolved(s.sink.close ? s.sink.close.call(s.underlying) : undefined)
        : resolved(s.sink.write ? s.sink.write.call(s.underlying, next.chunk, s.controller) : undefined);
    } catch (e) { p = Promise.reject(e); }
    p.then(() => {
      s.inFlight = false;
      s.queue.shift();
      if (!next.close) s.queueSize -= next.size;
      next.d.resolve(undefined);
      if (next.close) {
        s.state = 'closed';
        if (s.writer) s.writer.closedP.resolve(undefined);
        return;
      }
      wsBackpressure(s);
      wsAdvance(s);
    }, (e) => { s.inFlight = false; s.queue.shift(); next.d.reject(e); wsError(s, e); });
  }
  function wsAbort(s, reason) {
    if (s.state === 'closed' || s.state === 'errored') return resolved(undefined);
    s.abortController.abort(reason);
    const err = reason;
    wsError(s, err);
    let p;
    try { p = resolved(s.sink.abort ? s.sink.abort.call(s.underlying, reason) : undefined); } catch (e) { p = Promise.reject(e); }
    return p.then(() => undefined);
  }
  class WritableStreamDefaultWriter {
    constructor(stream) {
      if (!(stream instanceof WritableStream)) throw new TypeError('Failed to construct \'WritableStreamDefaultWriter\': parameter 1 is not of type \'WritableStream\'.');
      const s = stream[sKey];
      if (s.writer) throw new TypeError('Failed to construct \'WritableStreamDefaultWriter\': WritableStream is locked');
      const readyP = deferred();
      readyP.settled = false;
      this[sKey] = { stream: s, closedP: deferred(), readyP };
      s.writer = this[sKey];
      if (s.state === 'errored') { this[sKey].closedP.reject(s.storedError); quiet(this[sKey].closedP.promise); readyP.reject(s.storedError); quiet(readyP.promise); }
      else if (s.state === 'closed') { this[sKey].closedP.resolve(undefined); readyP.settled = true; readyP.resolve(undefined); }
      else if (s.hwm - s.queueSize > 0) { readyP.settled = true; readyP.resolve(undefined); }
    }
    get closed() { return this[sKey].closedP.promise; }
    get ready() { return this[sKey].readyP.promise; }
    get desiredSize() { const w = this[sKey]; if (!w.stream) throw new TypeError('This writer has been released'); const s = w.stream; return s.state === 'errored' ? null : s.state === 'closed' ? 0 : s.hwm - s.queueSize; }
    write(chunk) {
      const w = this[sKey];
      if (!w.stream) return Promise.reject(new TypeError('Failed to execute \'write\' on \'WritableStreamDefaultWriter\': This writable stream writer has been released and cannot be used to write to its previous owner stream'));
      const s = w.stream;
      if (s.state === 'errored') return Promise.reject(s.storedError);
      if (s.state !== 'writable' || s.closing) return Promise.reject(new TypeError('Failed to execute \'write\' on \'WritableStreamDefaultWriter\': Cannot write to a closing writable stream'));
      let size;
      try { size = s.size(chunk); } catch (e) { wsError(s, e); return Promise.reject(e); }
      const d = deferred();
      s.queue.push({ chunk, size, d });
      s.queueSize += size;
      wsBackpressure(s);
      wsAdvance(s);
      return d.promise;
    }
    close() {
      const w = this[sKey];
      if (!w.stream) return Promise.reject(new TypeError('This writable stream writer has been released'));
      const s = w.stream;
      if (s.state !== 'writable' || s.closing) return Promise.reject(new TypeError('Failed to execute \'close\' on \'WritableStreamDefaultWriter\': Cannot close a writable stream that has already been requested to be closed'));
      s.closing = true;
      const d = deferred();
      s.queue.push({ close: true, d });
      wsAdvance(s);
      return d.promise;
    }
    abort(reason) { const w = this[sKey]; return w.stream ? wsAbort(w.stream, reason) : Promise.reject(new TypeError('This writable stream writer has been released')); }
    releaseLock() {
      const w = this[sKey];
      if (!w.stream) return;
      const err = new TypeError('Writer was released');
      w.closedP = deferred(); w.closedP.reject(err); quiet(w.closedP.promise);
      w.readyP = deferred(); w.readyP.reject(err); quiet(w.readyP.promise);
      w.stream.writer = null; w.stream = null;
    }
  }
  class WritableStream {
    constructor(sink, strategy) {
      sink = sink === undefined || sink === null ? {} : sink;
      if (sink.type !== undefined) throw new RangeError('Failed to construct \'WritableStream\': Invalid type is specified');
      const s = {
        state: 'writable', queue: [], queueSize: 0, started: false, inFlight: false, closing: false, writer: null, storedError: undefined,
        underlying: sink, sink: { write: sink.write, close: sink.close, abort: sink.abort },
        size: sizeOf(strategy), hwm: hwmOf(strategy, 1), abortController: new AbortController(),
      };
      this[sKey] = s;
      const c = Object.create(WritableStreamDefaultController.prototype);
      c[sKey] = s;
      s.controller = c;
      const start = sink.start ? sink.start.call(sink, c) : undefined;
      resolved(start).then(() => { s.started = true; wsAdvance(s); }, (e) => wsError(s, e));
    }
    get locked() { return !!this[sKey].writer; }
    getWriter() { return new WritableStreamDefaultWriter(this); }
    abort(reason) { return this.locked ? Promise.reject(new TypeError('Failed to execute \'abort\' on \'WritableStream\': Cannot abort a locked stream')) : wsAbort(this[sKey], reason); }
    close() {
      if (this.locked) return Promise.reject(new TypeError('Failed to execute \'close\' on \'WritableStream\': Cannot close a locked stream'));
      const w = this.getWriter();
      const p = w.close();
      w.releaseLock();
      return p;
    }
  }

  // Transform streams: writes run `transform`, whose output is read from
  // the readable side; closing runs `flush`.
  class TransformStreamDefaultController {
    constructor() { throw new TypeError('Illegal constructor'); }
    get desiredSize() { return this[sKey].rc.desiredSize; }
    enqueue(chunk) { this[sKey].rc.enqueue(chunk); }
    error(e) { const t = this[sKey]; t.rc.error(e); t.ws.controller.error(e); }
    terminate() { const t = this[sKey]; try { t.rc.close(); } catch (e) { /* already closed */ } t.ws.controller.error(new TypeError('TransformStream terminated')); }
  }
  class TransformStream {
    constructor(transformer, writableStrategy, readableStrategy) {
      transformer = transformer === undefined || transformer === null ? {} : transformer;
      const t = { rc: null, ws: null };
      const c = Object.create(TransformStreamDefaultController.prototype);
      c[sKey] = t;
      let startDone;
      const started = new Promise((r) => { startDone = r; });
      this.readable = new ReadableStream({
        start(rc) { t.rc = rc; },
        cancel(reason) { return transformer.cancel ? transformer.cancel.call(transformer, reason) : undefined; },
      }, readableStrategy === undefined ? { highWaterMark: 0 } : readableStrategy);
      this.writable = new WritableStream({
        start() { return started; },
        // A failed transform or flush errors both sides (Streams §6.4.3).
        write(chunk) {
          let p;
          try { p = resolved(transformer.transform ? transformer.transform.call(transformer, chunk, c) : c.enqueue(chunk)); } catch (e) { p = Promise.reject(e); }
          return p.then(undefined, (e) => { t.rc.error(e); throw e; });
        },
        close() {
          let p;
          try { p = resolved(transformer.flush ? transformer.flush.call(transformer, c) : undefined); } catch (e) { p = Promise.reject(e); }
          return p.then(() => { try { t.rc.close(); } catch (e) { /* closed */ } }, (e) => { t.rc.error(e); throw e; });
        },
        abort(reason) { t.rc.error(reason); return transformer.cancel ? transformer.cancel.call(transformer, reason) : undefined; },
      }, writableStrategy);
      t.ws = this.writable[sKey];
      resolved(transformer.start ? transformer.start.call(transformer, c) : undefined).then(startDone, (e) => { c.error(e); startDone(); });
    }
  }

  class ByteLengthQueuingStrategy {
    constructor(init) { this.highWaterMark = init.highWaterMark; }
    get size() { return function size(chunk) { return chunk.byteLength; }; }
  }
  class CountQueuingStrategy {
    constructor(init) { this.highWaterMark = init.highWaterMark; }
    get size() { return function size() { return 1; }; }
  }
  class TextEncoderStream {
    constructor() {
      const enc = new TextEncoder();
      let pending = '';
      const ts = new TransformStream({
        transform(chunk, c) {
          let s = pending + String(chunk);
          pending = '';
          const last = s.charCodeAt(s.length - 1);
          if (last >= 0xd800 && last <= 0xdbff) { pending = s.slice(-1); s = s.slice(0, -1); }
          if (s) c.enqueue(enc.encode(s));
        },
        flush(c) { if (pending) c.enqueue(enc.encode(pending)); },
      });
      this.readable = ts.readable; this.writable = ts.writable;
    }
    get encoding() { return 'utf-8'; }
  }
  class TextDecoderStream {
    constructor(label, opts) {
      const dec = new TextDecoder(label, opts);
      this[$$dec] = dec;
      const ts = new TransformStream({
        transform(chunk, c) {
          const s = dec.decode(chunk, { stream: true });
          if (s) c.enqueue(s);
        },
        flush(c) { const s = dec.decode(); if (s) c.enqueue(s); },
      });
      this.readable = ts.readable; this.writable = ts.writable;
    }
    get encoding() { return this[$$dec].encoding; }
    get fatal() { return this[$$dec].fatal; }
    get ignoreBOM() { return this[$$dec].ignoreBOM; }
  }
  // Compression Streams (WHATWG Compression): `gzip`, `deflate` (zlib)
  // and `deflate-raw`. The data is gathered and (de)compressed by the host
  // at the end of the stream, so the output comes as one chunk.
  const compressionFormat = (cls, format) => {
    const f = String(format);
    if (f !== 'gzip' && f !== 'deflate' && f !== 'deflate-raw') throw new TypeError("Failed to construct '" + cls + "': Unsupported compression format: '" + f + "'");
    return f;
  };
  const chunkBytes = (chunk) => {
    if (chunk instanceof ArrayBuffer) return new Uint8Array(chunk);
    if (ArrayBuffer.isView(chunk)) return new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    throw new TypeError("The provided value is not of type '(ArrayBuffer or ArrayBufferView)'");
  };
  const codecStream = (self, op, format) => {
    const parts = [];
    const ts = new TransformStream({
      transform(chunk) { parts.push(binOf(chunkBytes(chunk)).str); },
      flush(c) {
        const r = H(op, format, parts.join(''));
        if (Array.isArray(r)) throw new TypeError(r[0]);
        const out = bytesOfBin(r);
        if (out.length) c.enqueue(out);
      },
    });
    Object.defineProperty(self, $$ts, { value: ts });
  };
  class CompressionStream {
    constructor(format) { codecStream(this, 'compress', compressionFormat('CompressionStream', format)); }
    get readable() { return this[$$ts].readable; }
    get writable() { return this[$$ts].writable; }
  }
  class DecompressionStream {
    constructor(format) { codecStream(this, 'decompress', compressionFormat('DecompressionStream', format)); }
    get readable() { return this[$$ts].readable; }
    get writable() { return this[$$ts].writable; }
  }
  // Reads a stream of strings or byte chunks to the end, as a Bin.
  const readAllBytes = (stream) => {
    const reader = stream.getReader();
    const parts = [];
    const enc = new TextEncoder();
    const step = () => reader.read().then(({ value, done }) => {
      if (done) {
        const n = parts.reduce((a, p) => a + p.length, 0);
        const out = new Uint8Array(n);
        let o = 0;
        for (const p of parts) { out.set(p, o); o += p.length; }
        return binOf(out);
      }
      if (typeof value === 'string') parts.push(enc.encode(value));
      else if (value instanceof ArrayBuffer) parts.push(new Uint8Array(value));
      else if (ArrayBuffer.isView(value)) parts.push(new Uint8Array(value.buffer, value.byteOffset, value.byteLength));
      else return Promise.reject(new TypeError('Failed to execute on \'Response\': Received non-Uint8Array chunk'));
      return step();
    });
    return step();
  };

  class Response {
    constructor(body, init) {
      init = init || {};
      this.status = init.status === undefined ? 200 : init.status;
      this.statusText = init.statusText === undefined ? '' : String(init.statusText);
      this.headers = init.headers instanceof Headers ? init.headers : new Headers(init.headers);
      this.url = init[$$url] || '';
      this.redirected = !!init[$$redirected];
      this.type = init[$$type] || 'default';
      // A ReadableStream body is read when the body is consumed.
      this[$$stream] = !init[$$net] && body instanceof ReadableStream ? body : null;
      this[$$body] = init[$$net] ? body : this[$$stream] ? '' : bodyText(body, this.headers);
      this[$$hasBody] = init[$$net] || this[$$stream] !== null || this[$$body] !== null;
      if (this[$$body] === null) this[$$body] = '';
      // The response's bytes as a binary string when they are not the
      // UTF-8 of its text (binary data, a byte order mark).
      this[$$raw] = init[$$raw] == null ? null : init[$$raw];
      this[$$used] = false;
    }
    get ok() { return this.status >= 200 && this.status <= 299; }
    // Fetch §5.2: the body as a stream of Uint8Array chunks (`null` for a
    // response made without one).
    get body() {
      if (!this[$$hasBody]) return null;
      if (!this[$$stream]) {
        const bytes = () => bodyBytes(this[$$body], this[$$raw]);
        this[$$stream] = new ReadableStream({ start(c) { const b = bytes(); if (b.length) c.enqueue(b); c.close(); } });
      }
      return this[$$stream];
    }
    get bodyUsed() { return this[$$used] || !!(this[$$stream] && this[$$stream][sKey].disturbed); }
    [$$consume]() {
      if (this.bodyUsed) return Promise.reject(new TypeError('Failed to execute on \'Response\': body stream already read'));
      if (this[$$stream] && this[$$stream].locked) return Promise.reject(new TypeError('Failed to execute on \'Response\': body stream is locked'));
      if (!this[$$hasBody]) return Promise.resolve('');
      this[$$used] = true;
      if (this[$$stream]) return readAllBytes(this[$$stream]);
      return Promise.resolve(this[$$body]);
    }
    text() { return hm(this, $$consume).call(this).then((b) => (b instanceof Bin ? new TextDecoder().decode(bytesOfBin(b.str)) : b)); }
    json() { return this.text().then((t) => JSON.parse(t)); }
    arrayBuffer() { return hm(this, $$consume).call(this).then((b) => bodyBytes(b, this[$$raw]).buffer); }
    bytes() { return hm(this, $$consume).call(this).then((b) => bodyBytes(b, this[$$raw])); }
    blob() { return hm(this, $$consume).call(this).then((b) => new Blob([bodyBytes(b, this[$$raw])], { type: this.headers.get('content-type') || '' })); }
    clone() {
      if (this.bodyUsed) throw new TypeError('Failed to execute \'clone\' on \'Response\': Response body is already used');
      if (this[$$stream]) {
        const [a, b] = this[$$stream].tee();
        this[$$stream] = a;
        return new Response(b, { status: this.status, statusText: this.statusText, headers: new Headers(this.headers), [$$url]: this.url, [$$redirected]: this.redirected, [$$type]: this.type });
      }
      if (!this[$$hasBody]) return new Response(null, { status: this.status, statusText: this.statusText, headers: new Headers(this.headers), [$$url]: this.url, [$$redirected]: this.redirected, [$$type]: this.type });
      return new Response(this[$$body], { status: this.status, statusText: this.statusText, headers: new Headers(this.headers), [$$url]: this.url, [$$redirected]: this.redirected, [$$type]: this.type, [$$net]: true, [$$raw]: this[$$raw] });
    }
    static error() { const r = new Response(null, { status: 0, [$$type]: 'error' }); return r; }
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
      const mode = init.mode !== undefined ? String(init.mode) : from ? from.mode : 'cors';
      if (!['navigate', 'same-origin', 'no-cors', 'cors'].includes(mode)) {
        throw new TypeError(`Failed to construct 'Request': Failed to read the 'mode' property from 'RequestInit': The provided value '${mode}' is not a valid enum value of type RequestMode.`);
      }
      if (mode === 'navigate') throw new TypeError("Failed to construct 'Request': Cannot construct a Request with a RequestInit whose mode member is set as 'navigate'.");
      if (mode === 'no-cors' && !['GET', 'HEAD', 'POST'].includes(this.method)) {
        throw new TypeError(`Failed to construct 'Request': '${this.method}' is unsupported in no-cors mode.`);
      }
      this.mode = mode;
      const headers = init.headers || (from && from.headers);
      this.headers = new Headers(mode === 'no-cors' ? { [guard]: mode, from: headers } : headers);
      this.signal = init.signal || (from && from.signal) || new AbortSignal();
      // RequestCredentials (Fetch §5.3): which requests carry cookies.
      const credentials = init.credentials !== undefined ? String(init.credentials) : from ? from.credentials : 'same-origin';
      if (!['omit', 'same-origin', 'include'].includes(credentials)) {
        throw new TypeError(`Failed to construct 'Request': Failed to read the 'credentials' property from 'RequestInit': The provided value '${credentials}' is not a valid enum value of type RequestCredentials.`);
      }
      this.credentials = credentials;
      this.cache = init.cache || 'default';
      this.redirect = init.redirect || 'follow';
      this[$$body] = init.body !== undefined ? bodyText(init.body, this.headers) : from ? from[$$body] : null;
      if ((this.method === 'GET' || this.method === 'HEAD') && this[$$body] !== null) {
        throw new TypeError('Failed to construct \'Request\': Request with GET/HEAD method cannot have body.');
      }
    }
    clone() { return new Request(this); }
    [$$consume]() {
      if (this.bodyUsed) return Promise.reject(new TypeError("Failed to execute on 'Request': body stream already read"));
      this[$$used] = true;
      return Promise.resolve(this[$$body] === null ? '' : this[$$body]);
    }
  }
  // The Body mixin (Fetch §5.2): Request reads its body as Response does.
  Object.defineProperty(Request.prototype, 'bodyUsed', { get() { return !!this[$$used]; }, enumerable: true, configurable: true });
  for (const k of ['text', 'json', 'arrayBuffer', 'bytes', 'blob']) {
    Object.defineProperty(Request.prototype, k, { value: Response.prototype[k], writable: true, configurable: true });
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
  // finds it; the sheet is applied at the next rendering update. A sheet
  // still loading delays the window's `load` (HTML §4.2.4 "delay the load
  // event"): its `load` fires, and it applies, before the window's.
  const linkLoads = new WeakMap(); // element → href being loaded
  const linkPending = new Map(); // element → finishes its load in flight
  function linkHref(el) {
    if (el.nodeType !== 1 || H('name', nid(el)) !== 'link' || !el.isConnected) return null;
    const rel = String(aGet(el, 'rel') || '').toLowerCase().split(/\s+/);
    const href = aGet(el, 'href');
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
    let finished = false;
    const done = () => {
      if (finished) return;
      finished = true;
      if (linkPending.get(el) === done) linkPending.delete(el);
      const r = id === null ? null : H('netTake', id);
      if (linkLoads.get(el) !== href) return; // superseded by a new href
      // A network error or an error status fails the load (HTML §4.2.4.5).
      const ok = !!(r && r[0] >= 200 && r[0] < 300);
      let completed = false, rest = null;
      const complete = () => {
        completed = true;
        if (rest !== null && linkPending.get(el) === rest) linkPending.delete(el);
        if (linkLoads.get(el) !== href) return;
        H('touch'); // the sheet can now apply: restyle
        if (ok) linkSheets.set(el, { url: r[2], text: r[4] });
        else linkSheets.delete(el);
        const fire = () => firePlatformEvent(el, ok ? 'load' : 'error');
        if (immediate) addTimer(fire, 0, [], false); else fire();
      };
      // The sheets it `@import`s load first: the link's `load`, and the
      // window's, wait for them (CSSOM §6.3.2, as in Chrome).
      if (!ok || immediate) { complete(); return; }
      if (sync) { sheetImports(r[4], r[2], 0, () => {})(); complete(); return; }
      const finish = sheetImports(r[4], r[2], 0, complete);
      if (!completed) { rest = finish; linkPending.set(el, finish); }
    };
    if (sync || immediate) done();
    else {
      linkPending.set(el, done);
      whenArrived(id, done);
    }
  }
  const linkSheets = new WeakMap(); // element → { url, text } of its loaded sheet
  // Fetches the sheets `text` (at `base`) imports, and theirs, then calls
  // `then`. Returns what takes the rest at once (blocking), for the
  // window's `load`.
  function sheetImports(text, base, depth, then) {
    const urls = [];
    if (depth < 4) {
      const src = String(text).replace(/\/\*[\s\S]*?\*\//g, '');
      const re = /@import\s+(?:url\(\s*(['"]?)([^'")]*)\1\s*\)|(['"])([^'"]*)\3)/gi;
      for (let m; (m = re.exec(src));) {
        const u = m[2] !== undefined ? m[2] : m[4];
        try { urls.push(new URL(u, base).href); } catch (e) { /* not a URL */ }
      }
    }
    let left = urls.length + 1;
    const one = () => { if (--left === 0) then(); };
    const takers = [];
    for (const u of urls) {
      const id = H('subresourceStart', u);
      let taken = false;
      const take = () => {
        if (taken) return;
        taken = true;
        const r = id === null ? null : H('netTake', id);
        if (r && r[0] >= 200 && r[0] < 300) takers.push(sheetImports(r[4], r[2], depth + 1, one));
        else one();
      };
      takers.push(take);
      whenArrived(id, take);
    }
    one();
    return () => { for (let i = 0; i < takers.length; i++) takers[i](); };
  }

  // CSSOM (CSSOM §6): `link.sheet`, `style.sheet`, `document.styleSheets`.
  // A sheet object reads its rules from the source text; `insertRule`,
  // `deleteRule` and `disabled` on a <style>'s sheet restyle with the
  // rules as text (`sheetOverride`). Rules of a sheet from another origin
  // throw SecurityError.
  const sheetObjects = new WeakMap(); // owner element → CSSStyleSheet
  const sheetState = new WeakMap(); // CSSStyleSheet → { owner, text, rules }
  function sheetFor(el) {
    if (!el.isConnected) return null;
    const isLink = H('name', nid(el)) === 'link';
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
    for (const d of splitDecls(body)) {
      const k = d.indexOf(':');
      if (k > 0 && d.slice(0, k).trim()) parts.push(`${propName(ws(d.slice(0, k)))}: ${ws(d.slice(k + 1))};`);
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
      Object.defineProperty(t, $$items, { value: items });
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
      Object.defineProperty(st, $$rule, { value: r });
      // Properties by name too: `rule.style.backgroundColor`.
      d.style = new Proxy(st, {
        get(t, k, recv) {
          if (typeof k === 'string' && /^\d+$/.test(k)) return t.item(k) || undefined;
          if (typeof k !== 'string' || k in t || !isCssPropertyName(k)) return Reflect.get(t, k, recv);
          return t.getPropertyValue(kebab(k));
        },
        set(t, k, v, recv) {
          if (typeof k !== 'string' || k in t || !isCssPropertyName(k)) return Reflect.set(t, k, v, recv);
          t.setProperty(kebab(k), v);
          return true;
        },
        has(t, k) { return (typeof k === 'string' && isCssPropertyName(k)) || k in t; },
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
  for (const [k, v] of Object.entries(CSSRule)) Object.defineProperty(CSSRule.prototype, k, { value: v, enumerable: true });
  class CSSStyleRule extends CSSRule {
    get selectorText() { return RD(this).selector; }
    set selectorText(v) { RD(this).selector = ws(String(v)); }
    get style() { return styleDecl(this); }
    set style(v) { styleDecl(this).cssText = v; } // [PutForwards=cssText]
  }
  class CSSGroupingRule extends CSSRule {
    get cssRules() { return ruleList(childRules(this)); }
    insertRule(rule, index = 0) { const i = insertInto(childRules(this), String(rule), index, RD(this).sheet, this); if (RD(this).sheet) resyncAdopters(RD(this).sheet); return i; }
    deleteRule(index) { deleteFrom(childRules(this), index); if (RD(this).sheet) resyncAdopters(RD(this).sheet); }
  }
  class CSSConditionRule extends CSSGroupingRule { get conditionText() { return ws(RD(this).prelude); } }
  class CSSMediaRule extends CSSConditionRule {
    get media() { return mediaList(() => RD(this).prelude, (v) => { RD(this).prelude = v; ruleChanged(this); }); }
    set media(v) { this.media.mediaText = v; } // [PutForwards=mediaText]
  }
  class CSSSupportsRule extends CSSConditionRule {}
  class CSSImportRule extends CSSRule {
    get href() { return RD(this).href; }
    get media() { return mediaList(() => RD(this).media, (v) => { RD(this).media = v; ruleChanged(this); }); }
    set media(v) { this.media.mediaText = v; }
    get styleSheet() { return null; }
  }
  class CSSFontFaceRule extends CSSRule { get style() { return styleDecl(this); } }
  class CSSPageRule extends CSSRule {
    get selectorText() { return ws(RD(this).prelude); }
    set selectorText(v) { RD(this).prelude = ws(String(v)); }
    get style() { return styleDecl(this); }
    set style(v) { styleDecl(this).cssText = v; }
  }
  class CSSKeyframesRule extends CSSRule {
    get name() { return ws(RD(this).prelude); }
    set name(v) { RD(this).prelude = ws(String(v)); ruleChanged(this); }
    get cssRules() { return ruleList(childRules(this)); }
    get length() { return childRules(this).length; }
  }
  class CSSKeyframeRule extends CSSRule {
    // Keyframe selectors serialise as percentages (from → 0%, to → 100%).
    get keyText() { return RD(this).selector.split(',').map((k) => ({ from: '0%', to: '100%' })[ws(k).toLowerCase()] || ws(k)).join(', '); }
    // CSS Animations §7.2: an invalid keyframe selector is a SyntaxError.
    set keyText(v) {
      const keys = String(v).split(',').map(ws);
      if (!keys.every((k) => /^(from|to|\d*\.?\d+%)$/i.test(k) && (!k.endsWith('%') || parseFloat(k) <= 100))) throw domError('SyntaxError', `Failed to set the 'keyText' property on 'CSSKeyframeRule': The key '${v}' is invalid and cannot be parsed`);
      RD(this).selector = keys.join(', ');
      ruleChanged(this);
    }
    get style() { return styleDecl(this); }
    set style(v) { styleDecl(this).cssText = v; }
  }
  class CSSRuleList {
    get length() { return this[$$items].length; }
    item(i) { return this[$$items][i >>> 0] || null; }
    *[Symbol.iterator]() { yield* this[$$items]; }
  }
  // A rule's declarations (read side of CSSStyleDeclaration).
  class CSSStyleDeclaration {
    [$$d]() { return RD(this[$$rule]).decls; }
    get cssText() { return hm(this, $$d).call(this).join(' '); }
    // CSSOM §6.6.1: the declarations are replaced by the parsed text.
    set cssText(v) { const d = hm(this, $$d).call(this); d.splice(0, d.length, ...declText(String(v))); ruleChanged(this[$$rule]); }
    get length() { return hm(this, $$d).call(this).length; }
    item(i) { const d = hm(this, $$d).call(this)[i >>> 0]; return d ? d.slice(0, d.indexOf(':')) : ''; }
    getPropertyValue(name) {
      name = propName(name);
      for (const d of hm(this, $$d).call(this)) {
        const k = d.indexOf(':');
        if (d.slice(0, k) === name) return d.slice(k + 2, -1).replace(/\s*!important$/i, '');
      }
      return '';
    }
    getPropertyPriority(name) {
      name = propName(name);
      const d = hm(this, $$d).call(this).find((x) => x.slice(0, x.indexOf(':')) === name);
      return d && /!important;$/i.test(d) ? 'important' : '';
    }
    setProperty(name, value, priority = '') {
      name = propName(name);
      const decls = hm(this, $$d).call(this);
      const i = decls.findIndex((x) => x.slice(0, x.indexOf(':')) === name);
      if (value === null || value === '') { if (i >= 0) decls.splice(i, 1); return; }
      const t = `${name}: ${ws(String(value))}${priority === 'important' ? ' !important' : ''};`;
      if (i >= 0) decls[i] = t; else decls.push(t);
    }
    removeProperty(name) { const v = this.getPropertyValue(name); this.setProperty(name, ''); return v; }
    get parentRule() { return this[$$rule]; }
  }
  // Web IDL §3.7.9: an indexed getter makes the interface iterable.
  Object.defineProperty(CSSStyleDeclaration.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });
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
  // A rule's text changed: the sheet it is in is applied again.
  function ruleChanged(r) { const sh = RD(r).sheet; if (sh && sheetState.get(sh)) resyncAdopters(sh); }
  class MediaList {
    get mediaText() { return hm(this, $$get).call(this).split(',').map(ws).filter(Boolean).join(', '); }
    // CSSOM §4.1: null is the empty string.
    set mediaText(v) { if (this[$$set]) hm(this, $$set).call(this, v === null ? '' : String(v)); }
    get length() { return this.mediaText ? this.mediaText.split(', ').length : 0; }
    item(i) { return this.mediaText.split(', ')[i >>> 0] || null; }
    toString() { return this.mediaText; }
  }
  function mediaList(get, set) { const m = Object.create(MediaList.prototype); Object.defineProperty(m, $$get, { value: get }); if (set) Object.defineProperty(m, $$set, { value: set }); return m; }
  class StyleSheet {
    get type() { return 'text/css'; }
    get href() { const src = sheetState.get(this).source; return typeof src === 'string' ? null : src.url; }
    get ownerNode() { return sheetState.get(this).owner; }
    get parentStyleSheet() { return null; }
    get title() { const o = sheetState.get(this).owner; const t = o && aGet(o, 'title'); return t === null || t === '' ? null : t; }
    get media() { const st = sheetState.get(this); const el = st.owner; return mediaList(() => (el ? aGet(el, 'media') : st.media) || '', (v) => { if (el) aSet(el, 'media', v); else st.media = v; }); }
    set media(v) { this.media.mediaText = v; } // [PutForwards=mediaText]
    get disabled() { return sheetState.get(this).disabled; }
    set disabled(v) {
      const st = sheetState.get(this);
      if (st.disabled === !!v) return;
      st.disabled = !!v;
      resyncAdopters(this);
    }
  }
  class CSSStyleSheet extends StyleSheet {
    // CSSOM §6.1.2 constructed stylesheets (for `adoptedStyleSheets`).
    constructor(opts = {}) {
      super();
      sheetState.set(this, { owner: null, source: '', rules: null, list: null, disabled: !!(opts && opts.disabled), constructed: true, adopters: new Set(), media: opts && opts.media ? String(opts.media) : '' });
    }
    replaceSync(text) {
      const st = sheetState.get(this);
      if (!st.constructed) throw domError('NotAllowedError', "Failed to execute 'replaceSync' on 'CSSStyleSheet': Can't call replaceSync on non-constructed CSSStyleSheets.");
      st.source = String(text).replace(/@import[^;]*;/g, '');
      st.rules = null;
      resyncAdopters(this);
    }
    replace(text) {
      try { this.replaceSync(text); } catch (e) { return Promise.reject(e); }
      return Promise.resolve(this);
    }
    [$$rules](method) {
      if (sheetCrossOrigin(this)) throw domError('SecurityError', `Failed to ${method === 'cssRules' || method === 'rules' ? 'read' : 'execute'} the '${method}' ${method === 'cssRules' || method === 'rules' ? 'property from' : 'on'} 'CSSStyleSheet': Cannot access rules`);
      return sheetRules(this);
    }
    get cssRules() { return ruleList(hm(this, $$rules).call(this, 'cssRules')); }
    get rules() { return ruleList(hm(this, $$rules).call(this, 'rules')); }
    get ownerRule() { return null; }
    insertRule(rule, index = 0) { const i = insertInto(hm(this, $$rules).call(this, 'insertRule'), String(rule), index, this, null); resyncAdopters(this); return i; }
    deleteRule(index) { deleteFrom(hm(this, $$rules).call(this, 'deleteRule'), index); resyncAdopters(this); }
    addRule(selector = 'undefined', style = 'undefined', index) {
      const list = hm(this, $$rules).call(this, 'addRule');
      insertInto(list, `${selector} { ${style} }`, index === undefined ? list.length : index, this, null);
      resyncAdopters(this);
      return -1;
    }
    removeRule(index = 0) { this.deleteRule(index); }
  }
  class StyleSheetList {
    get length() { return hm(this, $$list).call(this).length; }
    item(i) { return hm(this, $$list).call(this)[i >>> 0] || null; }
    [$$list]() {
      const out = [];
      for (const el of qsa(document, 'link, style')) {
        const sh = sheetFor(el);
        if (sh) out.push(sh);
      }
      return out;
    }
    *[Symbol.iterator]() { yield* hm(this, $$list).call(this); }
  }
  const styleSheetList = new Proxy(Object.create(StyleSheetList.prototype), {
    get(t, k, recv) {
      if (typeof k === 'string' && /^\d+$/.test(k)) return hm(t, $$list).call(t)[Number(k)];
      return Reflect.get(t, k, recv);
    },
    has(t, k) { return typeof k === 'string' && /^\d+$/.test(k) ? Number(k) < hm(t, $$list).call(t).length : Reflect.has(t, k); },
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

  // ---- CSS Font Loading (CSS Font Loading 3) ------------------------------
  // `document.fonts` holds the page's `@font-face` rules (CSS-connected
  // faces, in document order, from sheets of any origin; rules inside
  // `@media` that does not match are left out) and the faces scripts add.
  // `load(font)` finds the faces the `font` shorthand would use (§2.5
  // "find the matching font faces": its named families, then style, then
  // weight, as CSS Fonts 4 §5.2 narrows them) and loads them; the
  // `fontLoad` host op fetches a source and checks it is a font the text
  // stack reads. Faces added by script do not change how text renders.
  const faceData = new WeakMap();
  const FFD = (f) => faceData.get(f);
  const GENERIC_STYLE = { normal: 0, italic: 1, oblique: 1 };
  // `src` descriptor → [{ url, format } | { local }], in priority order.
  function parseFontSrc(src, base) {
    const out = [];
    let depth = 0, q = null, start = 0;
    const parts = [];
    for (let i = 0; i <= src.length; i++) {
      const c = src[i];
      if (q) { if (c === q) q = null; continue; }
      if (c === '"' || c === "'") q = c;
      else if (c === '(') depth++;
      else if (c === ')') depth--;
      else if ((c === ',' || c === undefined) && depth <= 0) { parts.push(src.slice(start, i).trim()); start = i + 1; }
    }
    for (const p of parts) {
      const u = /^url\(\s*(["']?)(.*?)\1\s*\)\s*(?:format\(\s*(["']?)([^"')]*)\3\s*\))?/i.exec(p);
      if (u) {
        let url = null;
        try { url = new URL(u[2], base).href; } catch (e) { /* skipped */ }
        if (url) out.push({ url, format: u[4] ? u[4].toLowerCase() : null });
        continue;
      }
      const l = /^local\(\s*(["']?)(.*?)\1\s*\)/i.exec(p);
      if (l) out.push({ local: l[2] });
    }
    return out;
  }
  const FORMATS = ['truetype', 'opentype', 'woff', 'woff2', 'collection', 'truetype-variations', 'opentype-variations', 'woff-variations', 'woff2-variations'];
  const unquote = (s) => s.trim().replace(/^(["'])(.*)\1$/, '$2');
  function newFace(family, descriptors, sources, css) {
    const f = Object.create(FontFace.prototype);
    let resolve, reject;
    const loaded = new Promise((r, j) => { resolve = r; reject = j; });
    loaded.catch(() => {});
    const d = descriptors || {};
    const desc = (k, def) => (d[k] === undefined ? def : String(d[k]).trim() || def);
    faceData.set(f, {
      family: String(family), sources, css, status: 'unloaded', loaded, resolve, reject,
      style: desc('style', 'normal'), weight: desc('weight', 'normal'), stretch: desc('stretch', 'normal'),
      unicodeRange: desc('unicodeRange', 'U+0-10FFFF'), variant: desc('variant', 'normal'),
      featureSettings: desc('featureSettings', 'normal'), display: desc('display', 'auto'),
    });
    return f;
  }
  class FontFace {
    constructor(family, source, descriptors) {
      if (arguments.length < 2) throw new TypeError(`Failed to construct 'FontFace': 2 arguments required, but only ${arguments.length} present.`);
      const binary = source instanceof ArrayBuffer || ArrayBuffer.isView(source);
      const f = newFace(family, descriptors, binary ? [] : parseFontSrc(String(source), document.baseURI), false);
      Object.setPrototypeOf(f, new.target.prototype);
      // Binary data is not read: such a face fails to load.
      if (binary) { FFD(f).status = 'error'; FFD(f).reject(domError('SyntaxError', 'Failed to load font data.')); }
      return f;
    }
    get family() { return FFD(this).family; }
    set family(v) { FFD(this).family = String(v); }
    get style() { return FFD(this).style; }
    set style(v) { FFD(this).style = String(v); }
    get weight() { return FFD(this).weight; }
    set weight(v) { FFD(this).weight = String(v); }
    get stretch() { return FFD(this).stretch; }
    set stretch(v) { FFD(this).stretch = String(v); }
    get unicodeRange() { return FFD(this).unicodeRange; }
    set unicodeRange(v) { FFD(this).unicodeRange = String(v); }
    get variant() { return FFD(this).variant; }
    set variant(v) { FFD(this).variant = String(v); }
    get featureSettings() { return FFD(this).featureSettings; }
    set featureSettings(v) { FFD(this).featureSettings = String(v); }
    get display() { return FFD(this).display; }
    set display(v) { FFD(this).display = String(v); }
    get status() { return FFD(this).status; }
    get loaded() { return FFD(this).loaded; }
    load() {
      const d = FFD(this);
      if (d.status !== 'unloaded') return d.loaded;
      d.status = 'loading';
      // Sources are tried in order (CSS Fonts 4 §4.3); `local()` fonts
      // and unsupported formats are skipped.
      Promise.resolve().then(() => {
        const ok = d.sources.some((s) => s.url && (!s.format || FORMATS.includes(s.format)) && H('fontLoad', s.url));
        d.status = ok ? 'loaded' : 'error';
        if (ok) d.resolve(this); else d.reject(domError('NetworkError', 'A network error occurred.'));
      });
      return d.loaded;
    }
  }
  // Faces of the page's `@font-face` rules, kept per rule text so a face
  // keeps its status while its sheet stays the same.
  const cssFaces = new Map();
  function collectFaces(rules, base, out) {
    for (const r of rules) {
      const d = RD(r);
      if (d.type === 4) {
        if (g.matchMedia && !g.matchMedia(d.prelude).matches) continue;
        collectFaces(childRules(r), base, out);
      } else if (d.type === 12) {
        if (g.CSS && g.CSS.supports && !g.CSS.supports(d.prelude)) continue;
        collectFaces(childRules(r), base, out);
      } else if (d.type === 5) {
        const decls = {};
        for (const t of d.decls) { const k = t.indexOf(':'); decls[t.slice(0, k)] = t.slice(k + 1, -1).trim(); }
        if (!decls['font-family'] || !decls.src) continue;
        const key = base + '\n' + d.decls.join('');
        let f = cssFaces.get(key);
        if (!f) {
          const desc = { style: decls['font-style'], weight: decls['font-weight'], stretch: decls['font-stretch'], unicodeRange: decls['unicode-range'], display: decls['font-display'] };
          f = newFace(unquote(decls['font-family']), desc, parseFontSrc(decls.src, base), true);
          cssFaces.set(key, f);
        }
        out.push(f);
      }
    }
  }
  const addedFaces = new Set();
  function allFaces() {
    const out = [];
    for (const sh of hm(styleSheetList, $$list).call(styleSheetList)) {
      const src = sheetState.get(sh).source;
      const base = typeof src === 'string' ? document.baseURI : src.url;
      try { collectFaces(sheetRules(sh), base, out); } catch (e) { /* unreadable sheet */ }
    }
    return out.concat([...addedFaces]);
  }
  // A face's weight range from its descriptor.
  function weightRange(w) {
    const n = (t) => (t === 'normal' ? 400 : t === 'bold' ? 700 : Number(t));
    const parts = String(w).trim().split(/\s+/).map(n).filter((x) => !Number.isNaN(x));
    return parts.length ? [parts[0], parts[parts.length - 1]] : [400, 400];
  }
  // How far a face's weight is from `want`, in CSS Fonts 4 §5.2 step 4
  // order: smaller is preferred (0 when the range holds it).
  function weightDistance([lo, hi], want) {
    if (lo <= want && want <= hi) return 0;
    const below = hi < want, gap = below ? want - hi : lo - want;
    if (want >= 400 && want <= 500) {
      if (!below && lo <= 500) return gap;
      return below ? 1000 + gap : 2000 + gap;
    }
    if (want < 400) return below ? gap : 1000 + gap;
    return below ? 1000 + gap : gap;
  }
  function inUnicodeRange(range, text) {
    const spans = String(range).split(',').map((r) => {
      const m = /^\s*U\+([0-9A-F?]+)(?:-([0-9A-F]+))?\s*$/i.exec(r);
      if (!m) return null;
      if (m[1].includes('?')) return [parseInt(m[1].replace(/\?/g, '0'), 16), parseInt(m[1].replace(/\?/g, 'F'), 16)];
      return [parseInt(m[1], 16), parseInt(m[2] || m[1], 16)];
    }).filter(Boolean);
    for (const ch of text) {
      const c = ch.codePointAt(0);
      if (spans.some(([a, b]) => c >= a && c <= b)) return true;
    }
    return false;
  }
  function matchFaces(font, text, method) {
    const parts = H('cvFontParts', String(font));
    if (!parts) {
      const msg = `Could not resolve '${String(font)}' as a font.`;
      throw domError('SyntaxError', method === 'check' ? `Failed to execute 'check' on 'FontFaceSet': ${msg}` : msg);
    }
    const [italic, weight, families] = parts;
    const faces = allFaces();
    const matched = [];
    for (const [family, generic] of families) {
      if (generic) continue;
      let cands = faces.filter((f) => FFD(f).family.toLowerCase() === family.toLowerCase() && inUnicodeRange(FFD(f).unicodeRange, text));
      if (!cands.length) continue;
      // Style first: the requested style if present, else the other.
      const want = italic ? 1 : 0;
      const styleOf = (f) => GENERIC_STYLE[FFD(f).style.split(/\s/)[0].toLowerCase()] || 0;
      if (cands.some((f) => styleOf(f) === want)) cands = cands.filter((f) => styleOf(f) === want);
      // Then the nearest weight.
      const dist = (f) => weightDistance(weightRange(FFD(f).weight), weight);
      const best = Math.min(...cands.map(dist));
      for (const f of cands) if (dist(f) === best && !matched.includes(f)) matched.push(f);
    }
    return matched;
  }
  class FontFaceSet extends EventTarget {
    constructor() { super(); throw new TypeError('Illegal constructor'); }
    get size() { return allFaces().length; }
    get status() { return allFaces().some((f) => FFD(f).status === 'loading') ? 'loading' : 'loaded'; }
    get ready() {
      const pending = allFaces().filter((f) => FFD(f).status === 'loading').map((f) => FFD(f).loaded.catch(() => {}));
      return Promise.all(pending).then(() => fonts);
    }
    add(face) {
      if (!(face instanceof FontFace)) throw new TypeError("Failed to execute 'add' on 'FontFaceSet': parameter 1 is not of type 'FontFace'.");
      if (FFD(face).css) throw domError('InvalidModificationError', "Failed to execute 'add' on 'FontFaceSet': Cannot add a CSS-connected FontFace.");
      addedFaces.add(face);
      return this;
    }
    delete(face) { return !!face && !FFD(face)?.css && addedFaces.delete(face); }
    clear() { addedFaces.clear(); }
    has(face) { return allFaces().includes(face); }
    forEach(cb, thisArg) { for (const f of allFaces()) cb.call(thisArg, f, f, this); }
    values() { return allFaces()[Symbol.iterator](); }
    keys() { return this.values(); }
    entries() { return allFaces().map((f) => [f, f])[Symbol.iterator](); }
    [Symbol.iterator]() { return this.values(); }
    load(font, text = ' ') {
      let faces;
      try { faces = matchFaces(font, String(text), 'load'); } catch (e) { return Promise.reject(e); }
      return Promise.all(faces.map((f) => f.load()));
    }
    check(font, text = ' ') {
      return matchFaces(font, String(text), 'check').every((f) => FFD(f).status === 'loaded');
    }
  }
  // (Event handler attributes: defined once `handlerAttributes` is, below.)
  const fonts = Object.create(FontFaceSet.prototype);
  for (const C of [FontFace, FontFaceSet]) {
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    Object.defineProperty(g, C.name, { value: C, writable: true, configurable: true, enumerable: false });
  }

  function startLinkLoads(root, sync) {
    if (!root || typeof nid(root) !== 'number') return;
    if (root.nodeType === 1) startLinkLoad(root, sync);
    if (root.nodeType === 1 || root.nodeType === 9 || root.nodeType === 11) {
      for (const el of qsa(root, 'link')) startLinkLoad(el, sync);
    }
  }
  // A response body read from the network as it arrives (Fetch §4.6
  // step 12): chunks are pulled from the host while script reads, so a
  // streamed body (YouTube's video, sent at the pace it plays) is usable
  // from its first bytes. Aborting the signal, or cancelling the stream,
  // stops the download.
  function netBodyStream(id, signal) {
    let finished = false;
    let ctrl = null;
    const stop = () => { finished = true; if (signal) signal.removeEventListener('abort', onAbort); };
    const onAbort = () => {
      if (finished) return;
      stop();
      H('netAbort', id);
      try { ctrl.error(signal.reason); } catch (e) { /* already closed */ }
    };
    return new ReadableStream({
      start(c) { ctrl = c; if (signal) signal.addEventListener('abort', onAbort); },
      pull(c) {
        return new Promise((resolve) => {
          const poll = () => {
            if (finished) { resolve(); return; }
            const r = H('netRead', id);
            if (r[0].length) c.enqueue(bytesOfBin(r[0]));
            if (r[1] === 1) { stop(); c.close(); resolve(); return; }
            if (r[1] === 2) { stop(); if (r[2]) H('log', 'error', r[2]); c.error(new TypeError('network error')); resolve(); return; }
            if (r[0].length) { resolve(); return; }
            addTimer(poll, NET_POLL_MS, [], false);
          };
          poll();
        });
      },
      cancel() { if (!finished) { stop(); H('netAbort', id); } },
    });
  }
  function fetch(input, init) {
    let req, priority;
    try { req = new Request(input, init); priority = init && init.priority; } catch (e) {
      if (e instanceof TypeError) e.message = e.message.replace("Failed to construct 'Request'", `Failed to execute 'fetch' on '${isWorker ? 'WorkerGlobalScope' : 'Window'}'`);
      return Promise.reject(e);
    }
    const signal = req.signal;
    if (signal.aborted) return Promise.reject(signal.reason);
    return new Promise((resolve, reject) => {
      const id = H('netStart', req.method, req.url, headerPairs(req.headers), ...wireBody(req[$$body]), req.credentials, priority === 'low' ? 'fetchlow' : 'fetch', req.mode);
      if (id === null) { reject(new TypeError('Failed to fetch')); return; }
      let done = false;
      const onAbort = () => { if (!done) { done = true; H('netAbort', id); reject(signal.reason); } };
      signal.addEventListener('abort', onAbort);
      const fail = (msg) => {
        if (msg) H('log', 'error', msg);
        reject(new TypeError('Failed to fetch'));
      };
      // The promise resolves at the response's headers, as in Chrome; the
      // body follows on `response.body`.
      whenArrived(id, () => {
        signal.removeEventListener('abort', onAbort);
        if (done) return;
        done = true;
        const h = H('netHead', id);
        if (!h || h[0] === 0) { fail(h && h[1]); return; }
        if (h[4] === 'opaque') {
          // Script learns only that an answer came; the rest of it is
          // still received, then dropped.
          const drop = () => { if (H('netDone', id)) H('netAbort', id); else addTimer(drop, 100, [], false); };
          drop();
          resolve(new Response(null, { status: 0, [$$type]: 'opaque' }));
          return;
        }
        const init = { status: h[0], statusText: h[1], headers: new Headers(h[3]), [$$url]: h[2], [$$redirected]: h[2] !== req.url, [$$type]: h[4] };
        if (H('netDone', id)) {
          // All of the body is already here: hand it over whole.
          const r = H('netTake', id);
          if (!r || r[0] === 0) { fail(r && r[1]); return; }
          init[$$net] = true;
          init[$$raw] = r[5];
          resolve(new Response(r[4], init));
          return;
        }
        resolve(new Response(netBodyStream(id, signal), init));
      });
    });
  }

  // XMLHttpRequest (XHR §3). Asynchronous requests deliver in a task;
  // synchronous ones block, as in browsers.
  class XMLHttpRequestEventTarget extends EventTarget {}
  class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {}
  Object.defineProperty(XMLHttpRequestUpload.prototype, Symbol.toStringTag, { value: 'XMLHttpRequestUpload', configurable: true });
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
      this.upload = new XMLHttpRequestUpload();
      this[$$text] = '';
      this[$$headers] = null;
      this[$$req] = null;
      this[$$id] = null;
      this[$$gen] = 0;
    }
    // readystatechange is a plain Event; the others are ProgressEvents.
    [$$event](type) {
      if (type === 'readystatechange') { firePlatformEvent(this, type); return; }
      const total = this[$$total] || 0;
      this.dispatchEvent(new ProgressEvent(type, { loaded: this[$$loaded] || 0, total, lengthComputable: total > 0 }));
    }
    [$$state](n) { this.readyState = n; hm(this, $$event).call(this, 'readystatechange'); }
    open(method, url, async) {
      this.abort();
      this[$$gen]++;
      this[$$req] = { method: String(method).toUpperCase(), url: resolveUrl(url), async: async !== false, headers: new Headers() };
      this.status = 0;
      this.statusText = '';
      this[$$text] = '';
      this[$$headers] = null;
      this.responseURL = '';
      hm(this, $$state).call(this, 1);
    }
    setRequestHeader(k, v) {
      if (this.readyState !== 1 || this[$$id] !== null) throw new DOMException('The object\'s state must be OPENED.', 'InvalidStateError');
      this[$$req].headers.append(k, v);
    }
    overrideMimeType() {}
    send(body) {
      if (this.readyState !== 1 || this[$$id] !== null) throw new DOMException('The object\'s state must be OPENED.', 'InvalidStateError');
      const req = this[$$req];
      const b = req.method === 'GET' || req.method === 'HEAD' ? null : bodyText(body, req.headers);
      // withCredentials: cookies on cross-origin requests too (XHR §3.5.4).
      this[$$id] = H('netStart', req.method, req.url, headerPairs(req.headers), ...wireBody(b), this.withCredentials ? 'include' : 'same-origin', req.async ? 'xhr' : 'xhrsync');
      const gen = this[$$gen];
      if (!req.async) { hm(this, $$deliver).call(this, gen); return; }
      hm(this, $$event).call(this, 'loadstart');
      if (this.timeout > 0) {
        addTimer(() => {
          if (gen !== this[$$gen] || this.readyState === 4) return;
          this[$$gen]++;
          if (this[$$id] !== null) { H('netAbort', this[$$id]); this[$$id] = null; }
          hm(this, $$finish).call(this, null, 'timeout');
        }, this.timeout, [], false);
      }
      whenArrived(this[$$id], () => hm(this, $$deliver).call(this, gen));
    }
    [$$deliver](gen) {
      const id = this[$$id];
      if (gen !== this[$$gen] || id === null) return; // aborted or re-opened meanwhile
      // Synchronous, or the body all here with the headers: deliver it
      // whole.
      if (!this[$$req].async || H('netDone', id)) {
        const r = H('netTake', id);
        this[$$id] = null;
        if (!r || r[0] === 0) {
          if (r && r[1]) H('log', 'error', r[1]);
          hm(this, $$finish).call(this, null, 'error');
          return;
        }
        hm(this, $$head).call(this, r);
        this[$$text] = r[4];
        this[$$raw] = r[5] == null ? null : r[5];
        this[$$loaded] = this[$$raw] != null ? this[$$raw].length : new TextEncoder().encode(this[$$text]).length;
        hm(this, $$state).call(this, 3);
        hm(this, $$event).call(this, 'progress');
        hm(this, $$finish).call(this, r, 'load');
        return;
      }
      // XHR §3.6.1 "process response": HEADERS_RECEIVED at the headers,
      // then LOADING with readystatechange and progress as the body
      // arrives (at most every 50 ms, as Chrome throttles them), DONE at
      // its end.
      const h = H('netHead', id);
      if (!h || h[0] === 0) {
        this[$$id] = null;
        if (h && h[1]) H('log', 'error', h[1]);
        hm(this, $$finish).call(this, null, 'error');
        return;
      }
      hm(this, $$head).call(this, h);
      const decode = this.responseType === '' || this.responseType === 'text' || this.responseType === 'json';
      const decoder = new TextDecoder();
      let bin = '';
      let lastProgress = -Infinity;
      let reported = 0;
      const progress = () => {
        lastProgress = performance.now();
        reported = bin.length;
        hm(this, $$state).call(this, 3);
        hm(this, $$event).call(this, 'progress');
      };
      const pump = () => {
        if (gen !== this[$$gen]) return;
        const r = H('netRead', id);
        if (r[0].length) {
          bin += r[0];
          this[$$loaded] = bin.length;
          if (decode) this[$$text] += decoder.decode(bytesOfBin(r[0]), { stream: true });
        }
        if (r[1] === 2) {
          this[$$id] = null;
          if (r[2]) H('log', 'error', r[2]);
          hm(this, $$finish).call(this, null, 'error');
          return;
        }
        if (r[1] === 1) {
          this[$$id] = null;
          if (decode) this[$$text] += decoder.decode();
          this[$$raw] = bin;
          // Bytes a throttled event left unreported get one at the end,
          // as Chrome's throttle sends its deferred event.
          if (this.readyState !== 3 || bin.length !== reported) progress();
          hm(this, $$finish).call(this, h, 'load');
          return;
        }
        if (r[0].length && performance.now() - lastProgress >= 50) progress();
        addTimer(pump, NET_POLL_MS, [], false);
      };
      pump();
    }
    [$$head](r) {
      this.status = r[0];
      this.statusText = r[1];
      this.responseURL = r[2];
      this[$$headers] = new Headers(r[3]);
      const total = Number(this[$$headers].get('content-length'));
      this[$$total] = Number.isFinite(total) && total > 0 && !this[$$headers].has('content-encoding') ? total : 0;
      this[$$text] = '';
      this[$$raw] = null;
      this[$$loaded] = 0;
      hm(this, $$state).call(this, 2);
    }
    [$$finish](r, kind) {
      if (kind !== 'load') { this.status = 0; this.statusText = ''; this[$$text] = ''; this[$$headers] = null; }
      hm(this, $$state).call(this, 4);
      if (this[$$req] && !this[$$req].async && kind === 'error') throw new DOMException('Failed to execute \'send\' on \'XMLHttpRequest\'.', 'NetworkError');
      hm(this, $$event).call(this, kind);
      hm(this, $$event).call(this, 'loadend');
    }
    abort() {
      const active = this.readyState >= 1 && this.readyState < 4 && this[$$id] !== null;
      this[$$gen]++;
      if (this[$$id] !== null) H('netAbort', this[$$id]);
      this[$$id] = null;
      if (active) {
        this.status = 0;
        hm(this, $$state).call(this, 4);
        hm(this, $$event).call(this, 'abort');
        hm(this, $$event).call(this, 'loadend');
      }
      if (this.readyState === 4) this.readyState = 0;
    }
    getResponseHeader(k) { return this[$$headers] ? this[$$headers].get(k) : null; }
    getAllResponseHeaders() {
      if (!this[$$headers]) return '';
      let s = '';
      for (const [k, v] of this[$$headers]) s += `${k}: ${v}\r\n`;
      return s;
    }
    get responseText() {
      if (this.responseType !== '' && this.responseType !== 'text') throw new DOMException('The value is only accessible if the object\'s \'responseType\' is \'\' or \'text\'.', 'InvalidStateError');
      return this[$$text];
    }
    get response() {
      if (this.responseType === '' || this.responseType === 'text') return this[$$text];
      if (this.readyState !== 4) return null;
      if (this.responseType === 'json') { try { return JSON.parse(this[$$text]); } catch (e) { return null; } }
      if (this.responseType === 'arraybuffer') return bodyBytes(this[$$text], this[$$raw]).buffer;
      if (this.responseType === 'blob') return new Blob([bodyBytes(this[$$text], this[$$raw])], { type: this[$$headers].get('content-type') || '' });
      return null; // 'document' is not supported yet
    }
    get responseXML() { return null; }
  }
  for (const [k, v] of Object.entries({ UNSENT: 0, OPENED: 1, HEADERS_RECEIVED: 2, LOADING: 3, DONE: 4 })) {
    Object.defineProperty(XMLHttpRequest, k, { value: v, enumerable: true });
    Object.defineProperty(XMLHttpRequest.prototype, k, { value: v, enumerable: true });
  }

  // ---- ranges and selection (DOM §5, Selection API) ---------------------------
  // Boundary points are tracked; there is no layout, so geometry is empty.
  const nodeLength = (n) => (n.nodeType === 3 || n.nodeType === 8 ? n.data.length : n.childNodes.length);
  const indexOf = (n) => Array.prototype.indexOf.call(n.parentNode.childNodes, n);
  const RANGE = {}; // what only the prelude passes to AbstractRange
  const rangeState = (r) => { if (r === null || typeof r !== 'object' || !($$sc in r)) throw new TypeError('Illegal invocation'); return r; };
  const setRange = (r, sc, so, ec, eo) => {
    for (const [k, value] of [[$$sc, sc], [$$so, so], [$$ec, ec], [$$eo, eo]]) Object.defineProperty(r, k, { value, writable: true, configurable: true });
  };
  class AbstractRange {
    constructor(k) { if (k !== RANGE) throw new TypeError("Failed to construct 'AbstractRange': Illegal constructor"); }
    get startOffset() { return rangeState(this)[$$so]; }
    get endOffset() { return rangeState(this)[$$eo]; }
    get collapsed() { return this.startContainer === this.endContainer && this.startOffset === this.endOffset; }
  }
  // A range that does not follow the tree's changes (DOM §5.4).
  class StaticRange extends AbstractRange {
    constructor(init) {
      needArgs('StaticRange', 1, arguments.length);
      super(RANGE);
      init = init || {};
      for (const k of ['endContainer', 'endOffset', 'startContainer', 'startOffset']) {
        if (init[k] === undefined) throw new TypeError(`Failed to construct 'StaticRange': Failed to read the '${k}' property from 'StaticRangeInit': Required member is undefined.`);
        if (k.endsWith('Container') && !isNodeV(init[k])) throw new TypeError(`Failed to construct 'StaticRange': Failed to read the '${k}' property from 'StaticRangeInit': Failed to convert value to 'Node'.`);
      }
      for (const n of [init.startContainer, init.endContainer]) {
        if (nType(n) === 10 || nType(n) === 2) throw domError('InvalidNodeTypeError', "Failed to construct 'StaticRange': Neither startContainer nor endContainer can be a DocumentType or Attribute node.");
      }
      setRange(this, init.startContainer, init.startOffset >>> 0, init.endContainer, init.endOffset >>> 0);
    }
  }
  // Chrome has the containers on each kind of range.
  const rangeContainers = (C) => {
    for (const [k, at] of [['startContainer', $$sc], ['endContainer', $$ec]]) {
      Object.defineProperty(C.prototype, k, { get: { [k]() { return rangeState(this)[at]; } }[k], enumerable: true, configurable: true });
    }
  };
  rangeContainers(StaticRange);
  idl(AbstractRange);
  idl(StaticRange);
  class Range extends AbstractRange {
    constructor() {
      super(RANGE);
      setRange(this, document, 0, document, 0);
    }
    get commonAncestorContainer() {
      const anc = [];
      for (let n = this.startContainer; n; n = n.parentNode) anc.push(n);
      for (let n = this.endContainer; n; n = n.parentNode) if (anc.includes(n)) return n;
      return document;
    }
    setStart(n, o) { this[$$sc] = n; this[$$so] = o; if (!this.endContainer || this.endContainer === document) this.setEnd(n, o); }
    setEnd(n, o) { this[$$ec] = n; this[$$eo] = o; }
    setStartBefore(n) { this.setStart(n.parentNode, indexOf(n)); }
    setStartAfter(n) { this.setStart(n.parentNode, indexOf(n) + 1); }
    setEndBefore(n) { this.setEnd(n.parentNode, indexOf(n)); }
    setEndAfter(n) { this.setEnd(n.parentNode, indexOf(n) + 1); }
    collapse(toStart) {
      if (toStart) this.setEnd(this.startContainer, this.startOffset);
      else { this[$$sc] = this.endContainer; this[$$so] = this.endOffset; }
    }
    selectNode(n) { this.setStartBefore(n); this.setEndAfter(n); }
    selectNodeContents(n) { this[$$sc] = this[$$ec] = n; this[$$so] = 0; this[$$eo] = nodeLength(n); }
    cloneRange() { const r = new Range(); setRange(r, this.startContainer, this.startOffset, this.endContainer, this.endOffset); return r; }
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
    // Layout is not exposed to scripts yet: a zero rectangle.
    getBoundingClientRect() { return new DOMRect(); }
    getClientRects() { return rectListOf(this.startContainer.isConnected ? [new DOMRect()] : []); }
    toString() {
      const c = this.startContainer;
      if (c === this.endContainer && c.nodeType === 3) return c.data.slice(this.startOffset, this.endOffset);
      return '';
    }
    detach() {}
  }
  rangeContainers(Range);
  Range.START_TO_START = 0; Range.START_TO_END = 1; Range.END_TO_END = 2; Range.END_TO_START = 3;
  class Selection {
    constructor() { this[$$ranges] = []; }
    get rangeCount() { return this[$$ranges].length; }
    get anchorNode() { const r = this[$$ranges][0]; return r ? r.startContainer : null; }
    get anchorOffset() { const r = this[$$ranges][0]; return r ? r.startOffset : 0; }
    get focusNode() { const r = this[$$ranges][0]; return r ? r.endContainer : null; }
    get focusOffset() { const r = this[$$ranges][0]; return r ? r.endOffset : 0; }
    get isCollapsed() { const r = this[$$ranges][0]; return !r || r.collapsed; }
    get type() { return !this[$$ranges].length ? 'None' : this.isCollapsed ? 'Caret' : 'Range'; }
    getRangeAt(i) {
      if (!this[$$ranges][i]) throw domError('IndexSizeError', `${i} is not a valid index.`);
      return this[$$ranges][i];
    }
    addRange(r) { this[$$ranges] = [r]; }
    removeRange() { this[$$ranges] = []; }
    removeAllRanges() { this[$$ranges] = []; }
    empty() { this[$$ranges] = []; }
    collapse(n, o) { if (!n) { this[$$ranges] = []; return; } const r = new Range(); r.setStart(n, o || 0); r.setEnd(n, o || 0); this[$$ranges] = [r]; }
    setPosition(n, o) { this.collapse(n, o); }
    collapseToStart() { const r = this[$$ranges][0]; if (r) r.collapse(true); }
    collapseToEnd() { const r = this[$$ranges][0]; if (r) r.collapse(false); }
    selectAllChildren(n) { const r = new Range(); r.selectNodeContents(n); this[$$ranges] = [r]; }
    extend(n, o) { const r = this[$$ranges][0]; if (r) r.setEnd(n, o || 0); }
    setBaseAndExtent(a, ao, f, fo) { const r = new Range(); r.setStart(a, ao); r.setEnd(f, fo); this[$$ranges] = [r]; }
    containsNode() { return false; }
    toString() { return this[$$ranges].map(String).join(''); }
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
  // Navigates to a fragment of this document: a new history entry, the
  // target scrolled into view, then `hashchange` (HTML §7.4.2.3.3).
  function fragmentNavigate(r) {
    const old = href;
    if (r !== old) history.pushState(null, '', r);
    H('scrollToFragment');
    if (r === old) return;
    addTimer(() => {
      const e = new Event('hashchange');
      e.oldURL = old;
      e.newURL = r;
      ET.dispatchEvent.call(g, e);
    }, 0, [], false);
  }
  const part = (k, d) => (url ? url[k] : d);
  // An about:blank frame's origin is its creator's (HTML §7.3.1).
  const inheritedOrigin = H('inheritedOrigin');
  // A sandbox without `allow-same-origin` gives the document an origin of
  // its own, which is no other's (HTML §7.1.5).
  const opaqueOrigin = H('opaqueOrigin') === true;
  // The document's origin, serialized: an about:blank or about:srcdoc
  // frame's is its creator's.
  function docOrigin() {
    if (opaqueOrigin) return 'null';
    if (location.protocol === 'about:' && inheritedOrigin) return inheritedOrigin;
    return location.origin;
  }
  // `document.referrer` (HTML §3.1.2): a frame loaded from its <iframe>'s
  // `src` was requested with its parent's URL as the referrer, cut down
  // by the referrer policy (Referrer Policy §8.3; the default,
  // strict-origin-when-cross-origin, keeps the whole URL for the same
  // origin). A top-level page's comes from its navigation (not kept yet).
  function docReferrer() {
    // A top-level document, or a frame on its own thread (cross-origin):
    // the `Referer` its request was sent with.
    if (!joined) return String(H('docReferrer') || '');
    // An about:srcdoc document was "requested" from its parent's URL too:
    // a URL of another origin, potentially trustworthy (Fetch §4.5,
    // Secure Contexts §3.2).
    const srcdoc = location.href === 'about:srcdoc';
    if (!joined.frameElement) return '';
    // The initial about:blank document's is its creator's URL as it is.
    if (location.protocol === 'about:' && !srcdoc) { try { return String(joined.parent.location.href); } catch (e) { return ''; } }
    let from;
    try { from = new URL(joined.parent.location.href); } catch (e) { return ''; }
    if (!/^https?:$/.test(from.protocol)) return '';
    from.hash = '';
    from.username = '';
    from.password = '';
    const policy = String(joined.frameElement.getAttribute('referrerpolicy') || '').toLowerCase();
    const same = from.origin === location.origin;
    const downgrade = !srcdoc && from.protocol === 'https:' && location.protocol !== 'https:';
    switch (policy) {
      case 'no-referrer': return '';
      case 'origin': return from.origin + '/';
      case 'same-origin': return same ? from.href : '';
      case 'strict-origin': return downgrade ? '' : from.origin + '/';
      case 'origin-when-cross-origin': return same ? from.href : from.origin + '/';
      case 'no-referrer-when-downgrade': return downgrade ? '' : from.href;
      case 'unsafe-url': return from.href;
      default: return same ? from.href : downgrade ? '' : from.origin + '/';
    }
  }
  let ancestorList = null;
  const location = {
    // The origins of the windows above this one, nearest first (HTML
    // §7.10.1): a frame's parent's, then the parent's own.
    get ancestorOrigins() {
      if (!ancestorList) {
        let a = [];
        if (joined) {
          try { a = [joined.parent.location.origin, ...joined.parent.location.ancestorOrigins]; } catch (e) { a = []; }
        } else if (framed) {
          const o = H('parentOrigin');
          if (o) a = [o];
        }
        ancestorList = Object.create(DOMStringList.prototype);
        Object.defineProperty(ancestorList, $$a, { value: a });
        a.forEach((n, i) => Object.defineProperty(ancestorList, i, { value: n, enumerable: true }));
      }
      return ancestorList;
    },
    get href() { return href; },
    set href(v) { navigate(v); },
    // Chrome reports "file://" for file: documents (an opaque origin elsewhere).
    // An about: URL's origin is opaque ("null"), though the document's
    // (`window.origin`, `docOrigin`) is its creator's (HTML §7.3.1).
    get origin() { return this.protocol === 'file:' ? 'file://' : part('origin', 'null'); },
    get protocol() { return part('protocol', 'about:'); },
    set protocol(v) { if (url) { const u = new URL(href); u.protocol = v; navigate(u.href); } },
    get host() { return part('host', ''); },
    set host(v) { if (url) { const u = new URL(href); u.host = v; navigate(u.href); } },
    get hostname() { return part('hostname', ''); },
    set hostname(v) { if (url) { const u = new URL(href); u.hostname = v; navigate(u.href); } },
    get port() { return part('port', ''); },
    set port(v) { if (url) { const u = new URL(href); u.port = v; navigate(u.href); } },
    get pathname() { return part('pathname', 'blank'); },
    set pathname(v) { if (url) { const u = new URL(href); u.pathname = v; navigate(u.href); } },
    get search() { return part('search', ''); },
    set search(v) { if (url) { const u = new URL(href); u.search = v; navigate(u.href); } },
    get hash() { return part('hash', ''); },
    // A fragment change is a navigation within the document (HTML §7.4.2.3.3).
    set hash(v) {
      if (!url) return;
      const u = new URL(href);
      u.hash = v;
      if (u.href === href) return;
      fragmentNavigate(u.href);
    },
    // Members in Chrome's order (its own properties, [LegacyUnforgeable]).
    assign(v) { navigate(v); },
    reload() {
      if (H('fullStacks')) H('log', 'info', `reload ${href} from ${new Error().stack.replace(/\s+/g, ' ')}`);
      H('navigate', href);
    },
    replace(v) { navigate(v); },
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
    if (r === null || !sameOrigin(r)) throw domError('SecurityError', `Failed to execute '${method}' on 'History': A history state object with URL '${r === null ? u : r}' cannot be created in a document with origin '${docOrigin()}' and URL '${href}'.`);
    return r;
  };
  let scrollRestoration = 'auto';
  const historyMembers = {
    // The joint session history (HTML §7.4.1.1): frames' navigations
    // count too.
    get length() { return historyEntries.length + (world ? world.frameNavs || 0 : 0); },
    get state() { return historyEntries[historyIndex].state; },
    get scrollRestoration() { return scrollRestoration; },
    set scrollRestoration(v) { v = String(v); if (v === 'auto' || v === 'manual') scrollRestoration = v; },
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
  // History (HTML §7.4.2): an interface whose members, as Web IDL places
  // them, are enumerable on the prototype (sites instrument
  // `History.prototype.pushState`); `history` has none of its own.
  function History() { throw new TypeError('Illegal constructor'); }
  for (const k of ['length', 'scrollRestoration', 'state', 'back', 'forward', 'go', 'pushState', 'replaceState']) {
    const d = Object.getOwnPropertyDescriptor(historyMembers, k);
    Object.defineProperty(History.prototype, k, { ...d, enumerable: true, configurable: true });
  }
  Object.defineProperty(History.prototype, Symbol.toStringTag, { value: 'History', configurable: true });
  const history = Object.create(History.prototype);
  // A frame's window (ADR-0070) has its box as its viewport, and the
  // top-level window's screen and outer size.
  const [vw, vh] = joined ? [world.top.screen.width, world.top.screen.height] : H('viewport');
  const ua = H('ua');
  // High Resolution Time and Navigation Timing (L1 `timing`/`navigation`
  // and the L2 `navigation` entry). Offsets are a plausible sequence
  // relative to `timeOrigin`: the real network timings are not observed.
  // (The clock already runs when a page in the window gets here.)
  const timeOrigin = Math.round(Date.now() - (joined ? 0 : H('clock') || 0));
  const navOffsets = { fetchStart: 1, domainLookupStart: 1, domainLookupEnd: 1, connectStart: 1, secureConnectionStart: 1, connectEnd: 1,
    requestStart: 2, responseStart: 50, responseEnd: 60, domInteractive: 100, domContentLoadedEventStart: 100,
    domContentLoadedEventEnd: 101, domComplete: 200, loadEventStart: 200, loadEventEnd: 201 };
  const timing = { navigationStart: timeOrigin, unloadEventStart: 0, unloadEventEnd: 0, redirectStart: 0, redirectEnd: 0, domLoading: timeOrigin + 60 };
  for (const [k, v] of Object.entries(navOffsets)) timing[k] = timeOrigin + v;
  timing.toJSON = function () { return Object.assign({}, this); };
  class PerformanceEntry { toJSON() { return Object.assign({}, this); } }
  const navEntry = Object.assign(Object.create(PerformanceEntry.prototype), navOffsets, {
    name: /^(https?|file):/.test(href) ? href : '', entryType: 'navigation', startTime: 0, duration: 201, initiatorType: 'navigation', nextHopProtocol: 'h2',
    workerStart: 0, redirectStart: 0, redirectEnd: 0, redirectCount: 0, unloadEventStart: 0, unloadEventEnd: 0,
    transferSize: 0, encodedBodySize: 0, decodedBodySize: 0, type: 'navigate', serverTiming: [],
  });
  const perfEntries = [];
  // PerformanceObserver (below) hears of each new entry.
  let perfNotify = () => {};
  class Performance extends EventTarget {
    get timeOrigin() { return timeOrigin; }
    get timing() { return timing; }
    get navigation() { return { type: 0, redirectCount: 0, TYPE_NAVIGATE: 0, TYPE_RELOAD: 1, TYPE_BACK_FORWARD: 2 }; }
    get memory() { return { jsHeapSizeLimit: 4294705152, totalJSHeapSize: 10000000, usedJSHeapSize: 8000000 }; }
    now() { const t = seen(tick()); return H('clock') === null ? t : Math.floor(t * 10) / 10; }
    mark(name, opts) {
      const e = Object.assign(Object.create(PerformanceEntry.prototype), { name: String(name), entryType: 'mark', startTime: opts && opts.startTime !== undefined ? opts.startTime : seen(tick()), duration: 0, detail: opts ? opts.detail : null });
      perfEntries.push(e);
      perfNotify(e);
      return e;
    }
    measure(name, start, end) {
      const at = (m, dflt) => { if (typeof m === 'number') return m; const e = perfEntries.filter((x) => x.name === m).pop(); return e ? e.startTime : m in navOffsets ? navOffsets[m] : dflt; };
      const st = typeof start === 'object' && start ? at(start.start, 0) : at(start, 0);
      const en = typeof start === 'object' && start ? at(start.end, seen(tick())) : at(end, seen(tick()));
      const e = Object.assign(Object.create(PerformanceEntry.prototype), { name: String(name), entryType: 'measure', startTime: st, duration: en - st });
      perfEntries.push(e);
      perfNotify(e);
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
  // Resource Timing (§4.3): an entry for each <iframe> navigated to a URL
  // (the frame's load), as `initiatorType` 'iframe'.
  class PerformanceResourceTiming extends PerformanceEntry {}
  Object.defineProperty(PerformanceResourceTiming.prototype, Symbol.toStringTag, { value: 'PerformanceResourceTiming', configurable: true });
  function frameResourceEntry(name) {
    const end = seen(vnow), start = Math.max(end - 1, 0.1);
    const e = Object.assign(Object.create(PerformanceResourceTiming.prototype), {
      name, entryType: 'resource', startTime: start, duration: end - start, initiatorType: 'iframe', nextHopProtocol: 'http/1.1',
      renderBlockingStatus: 'non-blocking', contentType: 'text/html', workerStart: 0, redirectStart: 0, redirectEnd: 0,
      fetchStart: start, domainLookupStart: start, domainLookupEnd: start, connectStart: start, secureConnectionStart: 0, connectEnd: start,
      requestStart: start, responseStart: end, firstInterimResponseStart: 0, finalResponseHeadersStart: end, responseEnd: end,
      transferSize: 300, encodedBodySize: 0, decodedBodySize: 0, responseStatus: 200, serverTiming: [],
    });
    perfEntries.push(e);
    perfNotify(e);
  }

  // Permissions Policy (Chrome's `document.featurePolicy`): the features
  // Chrome 159 knows, each allowed for the document's origin but
  // 'unload', which Chrome denies by default. A cross-origin frame (no
  // `allow`) has no fullscreen.
  const policyFeatures = ['geolocation', 'ch-ua-full-version-list', 'cross-origin-isolated', 'screen-wake-lock', 'on-device-speech-recognition', 'translator',
    'publickey-credentials-get', 'ch-ua-arch', 'bluetooth', 'compute-pressure', 'focus-without-user-activation', 'ch-prefers-reduced-transparency',
    'deferred-fetch', 'web-app-installation', 'usb', 'ch-save-data', 'publickey-credentials-create', 'deferred-fetch-minimal', 'ch-downlink',
    'ch-ua-form-factors', 'otp-credentials', 'payment', 'ch-ua', 'ch-ua-model', 'ch-ect', 'autoplay', 'camera', 'language-detector',
    'private-state-token-issuance', 'digital-credentials-get', 'accelerometer', 'ch-ua-platform-version', 'idle-detection', 'language-model',
    'speaker-selection', 'ch-viewport-height', 'captured-surface-control', 'local-fonts', 'ch-ua-platform', 'midi', 'ch-ua-full-version',
    'xr-spatial-tracking', 'clipboard-read', 'gamepad', 'display-capture', 'keyboard-map', 'aria-notify', 'local-network',
    'ch-ua-high-entropy-values', 'ch-width', 'ch-prefers-reduced-motion', 'encrypted-media', 'local-network-access', 'gyroscope', 'serial', 'ch-rtt',
    'ch-ua-mobile', 'window-management', 'unload', 'ch-dpr', 'ch-prefers-color-scheme', 'ch-ua-wow64', 'fullscreen', 'identity-credentials-get',
    'private-state-token-redemption', 'hid', 'summarizer', 'ch-ua-bitness', 'digital-credentials-create', 'storage-access', 'sync-xhr',
    'ch-device-memory', 'ch-viewport-width', 'picture-in-picture', 'loopback-network', 'magnetometer', 'clipboard-write',
    'media-playback-while-not-visible', 'microphone'];
  const crossOriginFrame = () => !!H('framed') && !joined;
  const policyAllows = (f) => policyFeatures.includes(f) && f !== 'unload' && !(f === 'fullscreen' && crossOriginFrame());
  class PermissionsPolicy {
    constructor() { throw new TypeError('Illegal constructor'); }
    allowsFeature(feature) { return policyAllows(String(feature)); }
    features() { return policyFeatures.slice(); }
    allowedFeatures() { return policyFeatures.filter(policyAllows); }
    getAllowlistForFeature(feature) { return policyAllows(String(feature)) && docOrigin() !== 'null' ? [docOrigin()] : []; }
  }
  Object.defineProperty(PermissionsPolicy.prototype, Symbol.toStringTag, { value: 'PermissionsPolicy', configurable: true });
  const policies = new WeakMap();
  const policyOf = (d) => { let p = policies.get(d); if (!p) { p = Object.create(PermissionsPolicy.prototype); policies.set(d, p); } return p; };

  // Web Animations' document timeline (§4.6): its time is the document's
  // (`performance.now()`), less its origin time.
  class AnimationTimeline {
    constructor() { throw new TypeError('Illegal constructor'); }
    get currentTime() { const t = timelineOrigins.get(this); return t === undefined ? null : seen(vnow) - t; }
    get duration() { return null; }
  }
  Object.defineProperty(AnimationTimeline.prototype, Symbol.toStringTag, { value: 'AnimationTimeline', configurable: true });
  const timelineOrigins = new WeakMap();
  const DocumentTimeline = function DocumentTimeline(options) {
    if (!new.target) throw new TypeError("Failed to construct 'DocumentTimeline': Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
    const self = Object.create(new.target.prototype);
    timelineOrigins.set(self, Number(options && options.originTime) || 0);
    return self;
  };
  DocumentTimeline.prototype = Object.create(AnimationTimeline.prototype, { constructor: { value: DocumentTimeline, writable: true, configurable: true } });
  Object.setPrototypeOf(DocumentTimeline, AnimationTimeline);
  Object.defineProperty(DocumentTimeline.prototype, Symbol.toStringTag, { value: 'DocumentTimeline', configurable: true });
  const timelines = new WeakMap();
  const timelineOf = (d) => { let t = timelines.get(d); if (!t) { t = new DocumentTimeline(); timelines.set(d, t); } return t; };

  // Web Animations (§4.4–4.5, §6): animations and keyframe effects with
  // their timing on the document timeline (the page's clock): playing,
  // pausing, finishing (`finished`, the `finish` event), cancelling,
  // `getAnimations()`. The effects' values are not applied to the
  // rendering: an animated element shows its own style throughout.
  class AnimationPlaybackEvent extends Event {
    constructor(type, init) { super(...arguments); initFields(this, init, { currentTime: null, timelineTime: null }); }
  }
  readonly(AnimationPlaybackEvent, ['currentTime', 'timelineTime']);
  idl(AnimationPlaybackEvent);
  const EFFECT = new WeakMap(); // effect → { target, frames, timing }
  const timingOf = (options) => {
    const o = typeof options === 'number' ? { duration: options } : options && typeof options === 'object' ? options : {};
    const num = (v, d) => (v === undefined ? d : Number(v));
    const t = { delay: num(o.delay, 0), endDelay: num(o.endDelay, 0), fill: o.fill || 'auto', iterationStart: num(o.iterationStart, 0),
      iterations: num(o.iterations, 1), duration: o.duration === undefined ? 'auto' : o.duration, direction: o.direction || 'normal', easing: o.easing || 'linear' };
    if (typeof t.duration === 'string' && t.duration !== 'auto') throw new TypeError(`Failed to read the 'duration' property from 'EffectTiming': The provided value '${t.duration}' is not a valid enum value.`);
    if (typeof t.duration === 'number' && (t.duration < 0 || Number.isNaN(t.duration))) throw new TypeError("Failed to execute 'animate' on 'Element': duration must be non-negative or auto.");
    if (t.iterations < 0 || Number.isNaN(t.iterations)) throw new TypeError("Failed to execute 'animate' on 'Element': iterationCount must be non-negative.");
    return t;
  };
  const framesOf = (keyframes) => {
    if (keyframes === null || keyframes === undefined) return [];
    if (Array.isArray(keyframes)) return keyframes.map((f) => Object.assign({ offset: null, easing: 'linear', composite: 'auto' }, f));
    if (typeof keyframes !== 'object') throw new TypeError("Failed to execute 'animate' on 'Element': parameter 1 is not of type 'object'.");
    // A property-indexed keyframe: one keyframe per value.
    const props = Object.keys(keyframes).filter((k) => !['offset', 'easing', 'composite'].includes(k));
    const n = Math.max(0, ...props.map((k) => (Array.isArray(keyframes[k]) ? keyframes[k].length : 1)));
    const out = [];
    for (let i = 0; i < n; i++) {
      const f = { offset: null, easing: 'linear', composite: 'auto' };
      for (const k of props) { const v = keyframes[k]; const a = Array.isArray(v) ? v : [v]; if (i < a.length) f[k] = String(a[i]); }
      out.push(f);
    }
    return out;
  };
  class AnimationEffect {
    constructor() { throw new TypeError('Illegal constructor'); }
    getTiming() { const t = EFFECT.get(this).timing; return { ...t, duration: t.duration === 'auto' ? 'auto' : t.duration }; }
    getComputedTiming() {
      const t = EFFECT.get(this).timing;
      const duration = t.duration === 'auto' ? 0 : t.duration;
      const active = duration * t.iterations;
      const anim = EFFECT.get(this).animation;
      const local = anim ? anim.currentTime : null;
      const end = Math.max(t.delay + active + t.endDelay, 0);
      let progress = null, iter = null;
      if (local !== null && local >= t.delay && (local < t.delay + active || (t.fill === 'forwards' || t.fill === 'both'))) {
        const into = Math.min(Math.max(local - t.delay, 0), active);
        iter = duration > 0 ? Math.min(Math.floor(into / duration), Math.max(t.iterations - 1, 0)) : 0;
        progress = duration > 0 ? (into - iter * duration) / duration : 1;
        if (into === active && active > 0) progress = 1;
      }
      return { ...t, duration, endTime: end, activeDuration: active, localTime: local, progress, currentIteration: iter };
    }
    updateTiming(options) { const s = EFFECT.get(this); s.timing = timingOf({ ...s.timing, ...(options || {}) }); if (s.animation) animationState.get(s.animation).reschedule(); }
  }
  class KeyframeEffect extends AnimationEffect {
    constructor(target, keyframes, options) {
      if (arguments.length < 2) throw new TypeError(`Failed to construct 'KeyframeEffect': 2 arguments required, but only ${arguments.length} present.`);
      const self = Object.create(new.target.prototype);
      if (target instanceof KeyframeEffect) {
        const src = EFFECT.get(target);
        EFFECT.set(self, { target: src.target, frames: src.frames.map((f) => ({ ...f })), timing: { ...src.timing }, composite: src.composite, pseudo: src.pseudo, animation: null });
        return self;
      }
      const o = typeof options === 'object' && options ? options : {};
      EFFECT.set(self, { target: target || null, frames: framesOf(keyframes), timing: timingOf(options), composite: o.composite || 'replace', pseudo: o.pseudoElement || null, animation: null });
      return self;
    }
    get target() { return EFFECT.get(this).target; }
    set target(v) { EFFECT.get(this).target = v || null; }
    get pseudoElement() { return EFFECT.get(this).pseudo; }
    set pseudoElement(v) { EFFECT.get(this).pseudo = v === null ? null : String(v); }
    get composite() { return EFFECT.get(this).composite; }
    set composite(v) { EFFECT.get(this).composite = String(v); }
    getKeyframes() {
      const fs = EFFECT.get(this).frames;
      return fs.map((f, i) => ({ ...f, computedOffset: f.offset !== null && f.offset !== undefined ? f.offset : fs.length > 1 ? i / (fs.length - 1) : 1 }));
    }
    setKeyframes(k) { EFFECT.get(this).frames = framesOf(k); }
  }
  const animationState = new WeakMap();
  const liveAnimations = new Set();
  let animationIds = 0;
  class Animation extends EventTarget {
    constructor(effect = null, timeline) {
      super();
      const self = this;
      let resolveFinished, rejectFinished, resolveReady;
      const st = {
        effect: null, timeline: timeline === undefined ? timelineOf(document) : timeline, startTime: null, hold: null, rate: 1,
        state: 'idle', pending: false, timer: 0, id: '', seq: ++animationIds,
        finished: null, ready: null, onfinish: null, oncancel: null, onremove: null,
        newFinished() { st.finished = new Promise((res, rej) => { resolveFinished = res; rejectFinished = rej; }); st.finished.catch(() => {}); },
        newReady() { st.ready = new Promise((res) => { resolveReady = res; }); },
        now() { return st.timeline ? st.timeline.currentTime : null; },
        end() {
          const e = st.effect ? EFFECT.get(st.effect).timing : null;
          if (!e) return 0;
          const d = e.duration === 'auto' ? 0 : e.duration;
          return Math.max(e.delay + d * e.iterations + e.endDelay, 0);
        },
        current() {
          if (st.hold !== null) return st.hold;
          if (st.startTime === null || st.now() === null) return null;
          return (st.now() - st.startTime) * st.rate;
        },
        reschedule() {
          if (st.timer) { timers.delete(st.timer); st.timer = 0; }
          if (st.state !== 'running') return;
          const end = st.end();
          if (!Number.isFinite(end)) return;
          const left = st.rate > 0 ? (end - st.current()) / st.rate : st.rate < 0 ? st.current() / -st.rate : Infinity;
          if (!Number.isFinite(left)) return;
          st.timer = addTimer(() => { st.timer = 0; st.finishNow(false); }, Math.max(0, left), [], false);
        },
        finishNow(explicit) {
          if (st.state === 'finished' || st.state === 'idle') return;
          const limit = st.rate >= 0 ? st.end() : 0;
          // Its time holds at the end (Web Animations §4.4.14).
          st.startTime = st.now() === null ? null : st.now() - limit / (st.rate || 1);
          st.hold = limit;
          st.state = 'finished';
          st.pending = false;
          liveAnimations.delete(self);
          // The promise settles now; the event is a task of its own.
          resolveFinished(self);
          const ev = new AnimationPlaybackEvent('finish', { currentTime: self.currentTime, timelineTime: st.now() });
          addTimer(() => self.dispatchEvent(ev), 0, [], false);
          void explicit;
        },
        // `onfinish`/`oncancel`/`onremove` are event handlers: listeners
        // in the order they were first set.
        handler(type, f) {
          const key = 'on' + type;
          st[key] = typeof f === 'function' ? f : null;
          if (st[key] && !st['h' + type]) {
            st['h' + type] = true;
            attrHandled.add(self);
            ET.addEventListener.call(self, type, (e) => { if (typeof st[key] === 'function') return st[key].call(self, e); });
          }
        },
        // A play or pause is pending until the next frame (`ready`).
        settle() {
          st.pending = true;
          st.newReady();
          addTimer(() => { st.pending = false; st.resolveReady(); }, 16, [], false);
        },
      };
      animationState.set(this, st);
      st.newFinished();
      st.newReady();
      st.resolveReady = () => resolveReady(self);
      resolveReady(this);
      st.rejectFinished = (e) => rejectFinished(e);
      this.effect = effect;
    }
    get id() { return animationState.get(this).id; }
    set id(v) { animationState.get(this).id = String(v); }
    get effect() { return animationState.get(this).effect; }
    set effect(e) {
      const st = animationState.get(this);
      if (st.effect && EFFECT.has(st.effect)) EFFECT.get(st.effect).animation = null;
      st.effect = e || null;
      if (st.effect && EFFECT.has(st.effect)) EFFECT.get(st.effect).animation = this;
      st.reschedule();
    }
    get timeline() { return animationState.get(this).timeline; }
    set timeline(t) { animationState.get(this).timeline = t; }
    get startTime() { return animationState.get(this).startTime; }
    set startTime(v) { const st = animationState.get(this); st.startTime = v === null ? null : Number(v); st.hold = null; if (v !== null && st.state !== 'finished') st.state = 'running'; st.reschedule(); }
    get currentTime() { return animationState.get(this).current(); }
    set currentTime(v) {
      const st = animationState.get(this);
      if (v === null) throw new TypeError("Failed to set the 'currentTime' property on 'Animation': currentTime may not be changed from resolved to unresolved");
      if (st.state === 'paused' || st.state === 'idle') st.hold = Number(v);
      else { st.hold = null; st.startTime = st.now() - Number(v) / (st.rate || 1); }
      if (st.state === 'finished' && Number(v) < st.end()) { st.state = 'running'; liveAnimations.add(this); st.newFinished(); }
      st.reschedule();
    }
    get playbackRate() { return animationState.get(this).rate; }
    set playbackRate(v) { const st = animationState.get(this); const c = st.current(); st.rate = Number(v); if (c !== null && st.state === 'running') st.startTime = st.now() - c / (st.rate || 1); st.reschedule(); }
    updatePlaybackRate(v) { this.playbackRate = v; }
    get playState() { return animationState.get(this).state; }
    get replaceState() { return 'active'; }
    get pending() { return animationState.get(this).pending; }
    get ready() { return animationState.get(this).ready; }
    get finished() { return animationState.get(this).finished; }
    get onfinish() { return animationState.get(this).onfinish; }
    set onfinish(f) { animationState.get(this).handler('finish', f); }
    get oncancel() { return animationState.get(this).oncancel; }
    set oncancel(f) { animationState.get(this).handler('cancel', f); }
    get onremove() { return animationState.get(this).onremove; }
    set onremove(f) { animationState.get(this).handler('remove', f); }
    play() {
      const st = animationState.get(this);
      const end = st.end();
      let c = st.current();
      if (st.state === 'finished' || c === null || (st.rate >= 0 && c >= end) || (st.rate < 0 && c <= 0)) {
        c = st.rate >= 0 ? 0 : end;
        if (st.state === 'finished') st.newFinished();
      }
      st.hold = null;
      st.startTime = st.now() === null ? null : st.now() - c / (st.rate || 1);
      st.state = 'running';
      liveAnimations.add(this);
      st.settle();
      st.reschedule();
    }
    pause() {
      const st = animationState.get(this);
      if (st.state === 'paused') return;
      const c = st.current();
      st.hold = c === null ? (st.rate >= 0 ? 0 : st.end()) : c;
      st.startTime = null;
      st.state = 'paused';
      liveAnimations.add(this);
      st.settle();
      st.reschedule();
    }
    finish() {
      const st = animationState.get(this);
      if (st.rate === 0 || (st.rate > 0 && !Number.isFinite(st.end()))) throw domError('InvalidStateError', "Failed to execute 'finish' on 'Animation': Cannot finish Animation with an infinite target effect end.");
      if (st.state === 'idle' || st.state === 'paused') st.state = 'running';
      st.finishNow(true);
    }
    cancel() {
      const st = animationState.get(this);
      if (st.state === 'idle') return;
      if (st.timer) { timers.delete(st.timer); st.timer = 0; }
      st.state = 'idle';
      st.startTime = null;
      st.hold = null;
      liveAnimations.delete(this);
      st.rejectFinished(domError('AbortError', 'The user aborted a request.'));
      st.newFinished();
      const ev = new AnimationPlaybackEvent('cancel', { currentTime: null, timelineTime: st.now() });
      addTimer(() => this.dispatchEvent(ev), 0, [], false);
    }
    reverse() { const st = animationState.get(this); const c = st.current(); st.rate = -st.rate; if (c !== null) st.hold = c; st.startTime = null; st.state = 'paused'; this.play(); }
    persist() {}
    commitStyles() {}
  }
  for (const C of [AnimationEffect, KeyframeEffect, Animation]) idl(C);
  // getAnimations(): the animations playing or paused whose effect's
  // target is in `root` (an element, its subtree, or a document).
  function animationsIn(root, subtree) {
    const out = [];
    for (const a of liveAnimations) {
      const e = a.effect && EFFECT.get(a.effect);
      const t = e && e.target;
      if (!t) continue;
      if (t === root || (subtree && typeof root.contains === 'function' && root.contains(t)) || (isDocumentV(root) && t.isConnected && t.ownerDocument === root)) out.push(a);
    }
    return out.sort((x, y) => animationState.get(x).seq - animationState.get(y).seq);
  }

  // Web Storage (HTML §12.2): in memory per page, like a fresh profile.
  // A Proxy makes `storage.key = v` / `storage.key` / `delete` behave as
  // the named-property setters, getters and deleters do.
  const storageData = new WeakMap();
  // An area's items; a kept one (localStorage of a network origin, in the
  // window) also tells the store each change (FR-JS-24).
  class StorageMap extends Map {
    constructor(origin) {
      super();
      this.origin = origin;
      const saved = origin ? H('storageLoad', origin) : null;
      if (saved === null || saved === undefined) { this.origin = null; return; }
      try { for (const [k, v] of JSON.parse(saved)) super.set(k, v); } catch (e) { /* an unreadable area starts empty */ }
    }
    set(k, v) { super.set(k, v); if (this.origin) H('storageSet', this.origin, k, v); return this; }
    delete(k) { const had = super.delete(k); if (had && this.origin) H('storageRemove', this.origin, k); return had; }
    clear() { super.clear(); if (this.origin) H('storageClear', this.origin); }
  }
  // Which area a storage object is (`local`/`session`), for its events.
  const storageKind = new WeakMap();
  // A change to an area reaches the other windows of the page that share
  // it as a `storage` event, queued as a task in each (HTML §12.2.1
  // "broadcast"): same-origin frames' windows (ADR-0070). The writer's
  // own window gets none.
  const broadcastStorage = (area, key, oldValue, newValue) => {
    if (!world) return;
    const kind = storageKind.get(area);
    const url = location.href;
    for (const r of world.realms.values()) {
      if (r.key === realmKey || r.closed || !r.storageEvent) continue;
      r.storageEvent(kind, storageData.get(area), key, oldValue, newValue, url);
    }
  };
  class Storage {
    get length() { return storageData.get(this).size; }
    key(i) { const k = [...storageData.get(this).keys()][i]; return k === undefined ? null : k; }
    getItem(k) { const v = storageData.get(this).get(String(k)); return v === undefined ? null : v; }
    setItem(k, v) {
      const map = storageData.get(this), key = String(k), value = String(v);
      const old = map.has(key) ? map.get(key) : null;
      map.set(key, value);
      if (old !== value) broadcastStorage(this, key, old, value);
    }
    removeItem(k) {
      const map = storageData.get(this), key = String(k);
      if (!map.has(key)) return;
      const old = map.get(key);
      map.delete(key);
      broadcastStorage(this, key, old, null);
    }
    clear() {
      const map = storageData.get(this);
      if (map.size === 0) return;
      map.clear();
      broadcastStorage(this, null, null, null);
    }
  }
  // The origin a document's storage belongs to: its own, or for a blank
  // frame (about:blank, srcdoc) its creator's (HTML §7.3.1).
  const storageOrigin = () => {
    if (opaqueOrigin) return null;
    if (/^https?:/.test(location.protocol)) return location.origin;
    return inheritedOrigin && /^https?:/.test(inheritedOrigin) ? inheritedOrigin : null;
  };
  // Same-origin windows of a page share an area's items: one map for the
  // origin in the realms' world (ADR-0070), not a copy each.
  const sharedArea = (kind, origin) => {
    if (!world || !origin) return kind === 'local' ? new StorageMap(origin) : new StorageMap();
    const key = kind + ' ' + origin;
    if (!world.areas) world.areas = new Map();
    let map = world.areas.get(key);
    if (!map) {
      map = kind === 'local' ? new StorageMap(origin) : new StorageMap();
      world.areas.set(key, map);
    }
    return map;
  };
  const makeStorage = (kind) => {
    const origin = storageOrigin();
    const target = Object.create(Storage.prototype);
    const map = sharedArea(kind, origin);
    const set = (k, v) => {
      const old = map.has(k) ? map.get(k) : null;
      map.set(k, v);
      if (old !== v) broadcastStorage(proxy, k, old, v);
    };
    const proxy = new Proxy(target, {
      get(t, k, r) {
        if (typeof k === 'symbol' || k in Storage.prototype) return Reflect.get(t, k, proxy);
        return map.has(k) ? map.get(k) : undefined;
      },
      set(t, k, v) { if (typeof k === 'symbol') return Reflect.set(t, k, v); set(k, String(v)); return true; },
      has(t, k) { return typeof k === 'string' ? map.has(k) || k in Storage.prototype : k in t; },
      deleteProperty(t, k) { Storage.prototype.removeItem.call(proxy, k); return true; },
      ownKeys() { return [...map.keys()]; },
      getOwnPropertyDescriptor(t, k) {
        return map.has(k) ? { value: map.get(k), writable: true, enumerable: true, configurable: true } : undefined;
      },
    });
    storageData.set(proxy, map);
    storageData.set(target, map);
    storageKind.set(proxy, kind);
    storageKind.set(target, kind);
    return proxy;
  };
  const localStorage = makeStorage('local');
  const sessionStorage = makeStorage('session');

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
    languages: Object.freeze(['en-US', 'en']),
    cookieEnabled: true,
    onLine: true,
    hardwareConcurrency: 8,
    deviceMemory: 8,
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

  // ---- DevTools agent (ADR-0041) -------------------------------------------
  // The Chrome DevTools Protocol's Runtime domain and the console's half
  // of it, in the page's context as Chrome's injected script once did it:
  // messages arrive through the `__devtools` hook as JSON; replies and
  // events leave through H('devtools', json). The embedder evaluates the
  // console's input itself (`__devtoolsEvaluated` describes the result).
  const devtools = (() => {
    const CTX = 1;
    let enabled = false;
    // The console's messages, replayed to each client at Runtime.enable
    // (Chrome keeps the last 1000).
    const buffer = [];
    const objects = new Map(); // objectId -> value
    const groups = new Map(); // objectGroup -> [objectId]
    let nextObject = 1;
    let lastResult;
    let inspected = []; // $0…$4
    const send = (m) => H('devtools', JSON.stringify(m));
    const reply = (id, result) => send({ id, result: result || {} });
    const fail = (id, message, code = -32000) => send({ id, error: { code, message } });
    const safe = (f, fallback) => { try { return f(); } catch (e) { return fallback; } };
    const isNode = (v) => v instanceof Node;
    function keep(v, group) {
      const id = String(nextObject++);
      objects.set(id, v);
      if (group) (groups.get(group) || groups.set(group, []).get(group)).push(id);
      return id;
    }
    const className = (v) => safe(() => {
      const c = Object.getPrototypeOf(v);
      return (c && c.constructor && c.constructor.name) || 'Object';
    }, 'Object');
    function nodeDescription(n) {
      const t = nType(n);
      if (t === 1) {
        let d = String(n.localName);
        const id = safe(() => aGet(n, 'id'), null);
        if (id) d += '#' + id;
        const cls = safe(() => aGet(n, 'class'), null);
        if (cls) for (const c of String(cls).trim().split(/\s+/)) if (c) d += '.' + c;
        return d;
      }
      if (t === 3) return '#text';
      if (t === 8) return '#comment';
      if (t === 9) return '#document';
      if (t === 10) return '<!DOCTYPE ' + safe(() => n.name, 'html') + '>';
      if (t === 11) return '#document-fragment';
      return String(n.nodeName);
    }
    // Object subtype and description (Runtime.RemoteObject).
    function kind(v) {
      if (Array.isArray(v)) return ['array', `Array(${v.length})`];
      if (isNode(v)) return ['node', nodeDescription(v)];
      if (v instanceof RegExp) return ['regexp', String(v)];
      if (v instanceof Date) return ['date', safe(() => v.toString(), 'Invalid Date')];
      if (v instanceof Map) return ['map', `Map(${v.size})`];
      if (v instanceof Set) return ['set', `Set(${v.size})`];
      if (v instanceof WeakMap) return ['weakmap', 'WeakMap'];
      if (v instanceof WeakSet) return ['weakset', 'WeakSet'];
      if (v instanceof Error) return ['error', safe(() => v.stack, null) || `${v.name}: ${v.message}`];
      if (v instanceof Promise) return ['promise', 'Promise'];
      if (ArrayBuffer.isView(v) && !(v instanceof DataView)) return ['typedarray', `${className(v)}(${v.length})`];
      if (v instanceof ArrayBuffer) return ['arraybuffer', `ArrayBuffer(${v.byteLength})`];
      if (v instanceof DataView) return ['dataview', 'DataView'];
      return [undefined, className(v)];
    }
    function primitive(v) {
      const t = typeof v;
      if (v === undefined) return { type: 'undefined' };
      if (v === null) return { type: 'object', subtype: 'null', value: null };
      if (t === 'number') {
        if (Number.isNaN(v) || !Number.isFinite(v) || Object.is(v, -0)) {
          const u = Object.is(v, -0) ? '-0' : String(v);
          return { type: 'number', unserializableValue: u, description: u };
        }
        return { type: 'number', value: v, description: String(v) };
      }
      if (t === 'bigint') return { type: 'bigint', unserializableValue: `${v}n`, description: `${v}n` };
      if (t === 'string' || t === 'boolean') return { type: t, value: v };
      return null;
    }
    // A PropertyPreview's short value.
    function short(v) {
      const p = primitive(v);
      if (p) return { type: p.type, subtype: p.subtype, value: p.type === 'undefined' ? 'undefined' : p.subtype === 'null' ? 'null' : String(p.description !== undefined ? p.description : v) };
      if (typeof v === 'symbol') return { type: 'symbol', value: String(v) };
      if (typeof v === 'function') return { type: 'function', value: '' };
      const [subtype, description] = kind(v);
      return { type: 'object', subtype, value: description };
    }
    function preview(v, subtype, description) {
      const properties = [];
      let overflow = false;
      const max = Array.isArray(v) || subtype === 'typedarray' ? 100 : 5;
      const keys = safe(() => Reflect.ownKeys(v), []);
      for (const k of keys) {
        if (typeof k === 'symbol') continue;
        if (Array.isArray(v) && k === 'length') continue;
        const d = safe(() => Object.getOwnPropertyDescriptor(v, k), null);
        if (!d || !d.enumerable) continue;
        if (properties.length >= max) { overflow = true; break; }
        if ('value' in d) properties.push({ name: k, ...short(d.value) });
        else properties.push({ name: k, type: 'accessor' });
      }
      const p = { type: typeof v === 'function' ? 'function' : 'object', description, overflow, properties };
      if (subtype) p.subtype = subtype;
      if (subtype === 'map' || subtype === 'set') {
        p.entries = [];
        for (const e of safe(() => [...v.entries()].slice(0, 5), [])) {
          const entry = { value: { type: 'object', description: '', overflow: false, properties: [] } };
          const [k, val] = subtype === 'map' ? e : [undefined, e[0]];
          const pv = (x) => { const s = short(x); return { type: s.type, subtype: s.subtype, description: s.value, overflow: false, properties: [] }; };
          if (subtype === 'map') entry.key = pv(k);
          entry.value = pv(val);
          p.entries.push(entry);
        }
        p.overflow = p.overflow || safe(() => v.size > 5, false);
      }
      return p;
    }
    // Runtime.RemoteObject for `v`.
    function remote(v, group, opts = {}) {
      const p = primitive(v);
      if (p) return p;
      if (opts.returnByValue) {
        const value = safe(() => JSON.parse(JSON.stringify(v)), undefined);
        return { type: typeof v === 'function' ? 'function' : 'object', value: value === undefined ? {} : value };
      }
      if (typeof v === 'symbol') return { type: 'symbol', description: String(v), objectId: keep(v, group) };
      if (typeof v === 'function') {
        return { type: 'function', className: 'Function', description: safe(() => Function.prototype.toString.call(v), 'function'), objectId: keep(v, group) };
      }
      const [subtype, description] = kind(v);
      const o = { type: 'object', className: className(v), description, objectId: keep(v, group) };
      if (subtype) o.subtype = subtype;
      if (opts.generatePreview && subtype !== 'node' && subtype !== 'error') o.preview = preview(v, subtype, description);
      return o;
    }
    // A stack trace from an Error's `stack` (V8's "at f (url:line:col)").
    function stackTrace(stack, skip) {
      const callFrames = [];
      for (const line of String(stack || '').split('\n').slice(1 + (skip || 0))) {
        const m = /^\s*at (?:(.*?) \()?(.*?):(\d+):(\d+)\)?$/.exec(line);
        if (!m || m[2].startsWith('chrominos:')) continue;
        callFrames.push({ functionName: m[1] || '', scriptId: '0', url: m[2], lineNumber: Number(m[3]) - 1, columnNumber: Number(m[4]) - 1 });
      }
      return { callFrames };
    }
    function exceptionDetails(e, text) {
      const d = { exceptionId: nextObject++, text: text || 'Uncaught', lineNumber: 0, columnNumber: 0, executionContextId: CTX };
      d.exception = remote(e, 'console', { generatePreview: true });
      if (e instanceof Error) {
        const t = stackTrace(e.stack);
        if (t.callFrames.length) {
          d.stackTrace = t;
          Object.assign(d, { url: t.callFrames[0].url, lineNumber: t.callFrames[0].lineNumber, columnNumber: t.callFrames[0].columnNumber });
        }
      }
      return d;
    }
    function consoleEvent(type, args, stack) {
      return {
        method: 'Runtime.consoleAPICalled',
        params: { type, args: args.map((a) => remote(a, 'console', { generatePreview: true })), executionContextId: CTX, timestamp: Date.now(), stackTrace: stackTrace(stack, 2) },
      };
    }
    const contextCreated = () => ({
      method: 'Runtime.executionContextCreated',
      params: { context: { id: CTX, origin: safe(() => location.origin, ''), name: '', uniqueId: 'chrominos-1', auxData: { isDefault: true, type: 'default', frameId: 'main' } } },
    });
    // The console's command-line API (`$0`, `$`, `$$`, `keys`…), on the
    // global object only while an expression that asked for it runs.
    let installed = [];
    function commandLine(on) {
      for (const k of installed) delete g[k];
      installed = [];
      if (!on) return;
      const api = {
        $_: lastResult,
        $: (s, root) => (root || document).querySelector(s),
        $$: (s, root) => [...(root || document).querySelectorAll(s)],
        keys: (o) => Object.keys(o),
        values: (o) => Object.values(o),
        dir: (o) => g.console.dir(o),
        clear: () => g.console.clear(),
      };
      for (let i = 0; i < 5; i++) api['$' + i] = inspected[i];
      for (const [k, v] of Object.entries(api)) {
        if (Object.prototype.hasOwnProperty.call(g, k)) continue;
        Object.defineProperty(g, k, { value: v, configurable: true, writable: true });
        installed.push(k);
      }
    }
    // Replies with the RemoteObject for `v`, awaiting it first when asked.
    function answer(id, v, threw, p) {
      const opts = { returnByValue: p.returnByValue, generatePreview: p.generatePreview };
      const group = p.objectGroup;
      if (threw) return reply(id, { result: remote(v, group, opts), exceptionDetails: exceptionDetails(v, 'Uncaught') });
      if (p.awaitPromise && v && typeof v.then === 'function') {
        Promise.resolve(v).then(
          (r) => reply(id, { result: remote(r, group, opts) }),
          (e) => reply(id, { result: remote(e, group, opts), exceptionDetails: exceptionDetails(e, 'Uncaught (in promise)') }),
        );
        return undefined;
      }
      if (group === 'console') lastResult = v;
      return reply(id, { result: remote(v, group, opts) });
    }
    function argument(a) {
      if (!a) return undefined;
      if ('objectId' in a) return objects.get(a.objectId);
      if ('unserializableValue' in a) {
        const u = a.unserializableValue;
        return u.endsWith('n') ? BigInt(u.slice(0, -1)) : u === '-0' ? -0 : Number(u);
      }
      return a.value;
    }
    function properties(p) {
      const v = objects.get(p.objectId);
      if (v === undefined || v === null) return { result: [] };
      const result = [];
      const seen = new Set();
      const opts = { generatePreview: p.generatePreview };
      for (let o = v, own = true; o !== null && o !== undefined; o = safe(() => Object.getPrototypeOf(o), null), own = false) {
        for (const k of safe(() => Reflect.ownKeys(o), [])) {
          if (seen.has(k)) continue;
          const d = safe(() => Object.getOwnPropertyDescriptor(o, k), null);
          if (!d) continue;
          const accessor = !('value' in d);
          if (p.accessorPropertiesOnly && !accessor) continue;
          if (!own && !accessor) continue;
          seen.add(k);
          const r = { name: String(typeof k === 'symbol' ? k.toString() : k), configurable: d.configurable, enumerable: d.enumerable, isOwn: own };
          if (typeof k === 'symbol') r.symbol = remote(k, p.objectGroup);
          if (accessor) {
            if (d.get) r.get = remote(d.get, p.objectGroup);
            if (d.set) r.set = remote(d.set, p.objectGroup);
          } else {
            r.value = remote(d.value, p.objectGroup, opts);
            r.writable = d.writable;
          }
          result.push(r);
        }
        if (p.ownProperties) break;
      }
      const internalProperties = [];
      const proto = safe(() => Object.getPrototypeOf(v), null);
      if (proto !== null && typeof v === 'object') internalProperties.push({ name: '[[Prototype]]', value: remote(proto, p.objectGroup) });
      return { result, internalProperties };
    }
    const handlers = {
      'Runtime.enable'(p, id) {
        enabled = true;
        reply(id);
        send(contextCreated());
        // Every client sees what was logged before it came, as in Chrome.
        for (const m of buffer) send(m);
      },
      'Runtime.disable'(p, id) { enabled = false; reply(id); },
      'Runtime.runIfWaitingForDebugger': (p, id) => reply(id),
      // Eager evaluation while typing: Chrome evaluates only what has no
      // side effects; here nothing is, so it declines as Chrome does for
      // an expression with one.
      'Runtime.evaluate'(p, id) {
        const e = new EvalError('Possible side-effect in debug-evaluate');
        reply(id, { result: remote(e, p.objectGroup), exceptionDetails: exceptionDetails(e, 'Uncaught') });
      },
      'Log.enable'(p, id) { reply(id); H('devtoolsLog', true); },
      'Log.disable'(p, id) { H('devtoolsLog', false); reply(id); },
      'Log.clear'(p, id) { H('devtoolsLog', 'clear'); reply(id); },
      'Runtime.getIsolateId': (p, id) => reply(id, { id: 'chrominos' }),
      'Runtime.getHeapUsage': (p, id) => reply(id, { usedSize: 0, totalSize: 0, embedderHeapUsedSize: 0, backingStorageSize: 0 }),
      'Runtime.globalLexicalScopeNames': (p, id) => reply(id, { names: [] }),
      'Runtime.discardConsoleEntries'(p, id) { buffer.length = 0; reply(id); },
      'Runtime.releaseObject'(p, id) { objects.delete(p.objectId); reply(id); },
      'Runtime.releaseObjectGroup'(p, id) {
        for (const o of groups.get(p.objectGroup) || []) objects.delete(o);
        groups.delete(p.objectGroup);
        reply(id);
      },
      'Runtime.getProperties': (p, id) => reply(id, properties(p)),
      'Runtime.compileScript'(p, id) {
        try { new Function(p.expression); reply(id, {}); } catch (e) {
          try { new Function('return (' + p.expression + '\n)'); reply(id, {}); } catch (e2) { reply(id, { exceptionDetails: exceptionDetails(e, 'Uncaught') }); }
        }
      },
      'Runtime.callFunctionOn'(p, id) {
        const target = p.objectId !== undefined ? objects.get(p.objectId) : g;
        if (p.objectId !== undefined && !objects.has(p.objectId)) return fail(id, 'Could not find object with given id');
        let f;
        try { f = (0, eval)('(' + p.functionDeclaration + ')'); } catch (e) { return reply(id, { result: remote(e, p.objectGroup), exceptionDetails: exceptionDetails(e, 'Uncaught') }); }
        if (typeof f !== 'function') return fail(id, 'Given expression does not evaluate to a function');
        let v;
        try { v = f.apply(target, (p.arguments || []).map(argument)); } catch (e) { return answer(id, e, true, p); }
        return answer(id, v, false, p);
      },
      // DOM ↔ Runtime: node ids are arena indexes + 1.
      'DOM.resolveNode'(p, id) {
        const index = (p.backendNodeId || p.nodeId) - 1;
        const n = safe(() => wrap(index), null);
        if (!n) return fail(id, 'No node with given id found');
        return reply(id, { object: remote(n, p.objectGroup) });
      },
      'DOM.requestNode'(p, id) {
        const n = objects.get(p.objectId);
        if (!isNode(n)) return fail(id, 'Object id doesn\'t reference a Node');
        return reply(id, { nodeId: nid(n) + 1 });
      },
      'DOM.setInspectedNode'(p, id) {
        const n = safe(() => wrap(p.nodeId - 1), null);
        if (n) inspected = [n, ...inspected.filter((x) => x !== n)].slice(0, 5);
        reply(id);
      },
    };
    return {
      enabled: () => enabled,
      // A console call: sent at once, or kept until Runtime.enable.
      console(type, args) {
        const m = consoleEvent(type, args, new Error().stack);
        if (enabled) send(m);
        buffer.push(m);
        if (buffer.length > 1000) buffer.shift();
      },
      exception(e) {
        const m = { method: 'Runtime.exceptionThrown', params: { timestamp: Date.now(), exceptionDetails: exceptionDetails(e, 'Uncaught') } };
        if (enabled) send(m);
        buffer.push(m);
        if (buffer.length > 1000) buffer.shift();
      },
      handle(json) {
        const m = JSON.parse(json);
        const h = handlers[m.method];
        if (!h) return fail(m.id, `'${m.method}' wasn't found`, -32601);
        try { h(m.params || {}, m.id); } catch (e) { fail(m.id, String(e && e.message || e)); }
      },
      // Before and after the embedder evaluates console input.
      before(json) {
        const p = JSON.parse(json);
        commandLine(!!p.includeCommandLineAPI);
      },
      evaluated(json, slot, threw) {
        const m = JSON.parse(json);
        const v = g[slot];
        delete g[slot];
        commandLine(false);
        answer(m.id, v, threw, m.params || {});
      },
    };
  })();
  const console = {};
  // Each call is echoed to the log (CHROMINOS_JS_LOG) and goes to DevTools
  // as Runtime.consoleAPICalled with the values themselves.
  const consoleTypes = { log: 'log', info: 'info', warn: 'warning', error: 'error', debug: 'debug', trace: 'trace', dir: 'dir', dirxml: 'dirxml', table: 'table' };
  for (const [level, type] of Object.entries(consoleTypes)) {
    console[level] = (...args) => {
      H('log', level === 'dir' || level === 'dirxml' || level === 'table' ? 'log' : level, args.map(fmt).join(' '), true);
      devtools.console(type, args);
    };
  }
  console.clear = () => devtools.console('clear', ['console.clear()']);
  console.group = (...args) => devtools.console('startGroup', args.length ? args : ['console.group']);
  console.groupCollapsed = (...args) => devtools.console('startGroupCollapsed', args.length ? args : ['console.groupCollapsed']);
  console.groupEnd = () => devtools.console('endGroup', ['console.groupEnd']);
  console.assert = (ok, ...args) => {
    if (ok) return;
    H('log', 'error', ['Assertion failed:', ...args].map(fmt).join(' '), true);
    devtools.console('assert', args.length && typeof args[0] === 'string' ? ['Assertion failed: ' + args[0], ...args.slice(1)] : ['Assertion failed:', ...args]);
  };
  const consoleCounts = new Map();
  const label = (l) => (l === undefined ? 'default' : String(l));
  console.count = (l) => {
    const k = label(l);
    consoleCounts.set(k, (consoleCounts.get(k) || 0) + 1);
    devtools.console('count', [`${k}: ${consoleCounts.get(k)}`]);
  };
  console.countReset = (l) => { consoleCounts.delete(label(l)); };
  const consoleTimers = new Map();
  console.time = (l) => { consoleTimers.set(label(l), performance.now()); };
  const elapsed = (l, type, rest) => {
    const k = label(l);
    if (!consoleTimers.has(k)) return;
    devtools.console(type, [`${k}: ${performance.now() - consoleTimers.get(k)} ms`, ...rest]);
    if (type === 'timeEnd') consoleTimers.delete(k);
  };
  console.timeLog = (l, ...rest) => elapsed(l, 'log', rest);
  console.timeEnd = (l) => elapsed(l, 'timeEnd', []);
  // Accepted, with nothing to show them in.
  for (const k of ['profile', 'profileEnd', 'timeStamp']) console[k] = () => {};
  // console.createTask (Chrome's async stack tagging): a task runs its callback.
  console.createTask = function createTask(...args) {
    if (!args.length) throw new TypeError("Failed to execute 'createTask' on 'console': 1 argument required, but only 0 present.");
    return { run: (f) => f() };
  };
  // console.context (Chrome): a console of its own.
  console.context = () => Object.assign({}, console);

  // Timers run on virtual time (like Chrome's --virtual-time-budget): the
  // host advances the clock to each due timer in order.
  let vnow = joined ? world.now() : 0;
  // A frame realm keeps the page's clock, but its scripts see the time
  // since their own document began (its `performance.timeOrigin`).
  const clockStart = vnow;
  const seen = (t) => t - clockStart;
  // The page's time now. On the wall clock (in the window) it moves while
  // a script runs, as in Chrome: schedulers (React's) stop after some
  // milliseconds by it, and a loop may wait for it. Virtual time stands
  // still during a task, as under Chrome's virtual time.
  function tick() {
    const t = H('clock');
    if (t !== null && t > vnow) vnow = t;
    return vnow;
  }
  let seq = 0;
  // The order timers were set in, over all the windows of the page: those
  // due at once run in it (HTML §8.7 "run steps after a timeout").
  let ownOrder = 0;
  const timerOrder = () => (world ? (world.order = (world.order || 0) + 1) : ++ownOrder);
  let realmClosed = false; // a frame realm whose frame was removed (ADR-0070)
  let unloadingDoc = false; // its document is being unloaded (see `api.unload`)
  let nesting = 0;
  const timers = new Map();
  // `timer`: a `setTimeout`/`setInterval` timer. Only those are clamped and
  // count nesting (HTML §8.6 step 5): message, posted-task, frame and
  // network tasks queued through here are not, however deep the chain
  // (React goes on in a MessageChannel task every 5 ms).
  function addTimer(fn, delay, args, repeat, timer = false) {
    if (typeof fn !== 'function') { const src = String(fn); fn = () => (0, eval)(src); }
    // A frame realm's clock is the page's (ADR-0070).
    if (joined) { if (realmClosed) return ++seq; vnow = Math.max(vnow, world.now()); }
    tick();
    delay = Math.max(0, Number(delay) || 0);
    if (timer && nesting >= 5 && delay < 4) delay = 4; // HTML timer nesting clamp
    const id = ++seq;
    timers.set(id, { id, fn, args, delay, repeat, due: vnow + delay, order: timerOrder(), nest: timer ? nesting + 1 : 0 });
    return id;
  }
  function runNextTimer(limit) {
    let best = null;
    for (const t of timers.values()) {
      if (!best || t.due < best.due || (t.due === best.due && t.order < best.order)) best = t;
    }
    if (!best || best.due > limit) return false;
    vnow = Math.max(vnow, best.due);
    if (best.repeat) { best.due = vnow + Math.max(best.delay, 1); best.order = timerOrder(); } else timers.delete(best.id);
    nesting = best.nest;
    try { callReporting(best.fn, g, best.args, (e, at) => reportErrorOf(best.fn, e, at)); } finally { nesting = 0; }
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
  // The operation cloning, for the message (`cloneFor`).
  let cloneOp = "'postMessage' on 'Window'";
  const cloneError = (what) => domError('DataCloneError', `Failed to execute ${cloneOp}: ${what} could not be cloned.`);
  function cloneFor(op, f) {
    const was = cloneOp;
    cloneOp = op;
    try { return f(); } finally { cloneOp = was; }
  }
  // A typed array's [[TypedArrayName]] (undefined for a DataView), and
  // a value's class as its realm's built-ins would tell it.
  const typedArrayTag = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), Symbol.toStringTag).get;
  const tagOf = (v) => { try { return ArrayBuffer.isView(v) ? typedArrayTag.call(v) : undefined; } catch (e) { return undefined; } };
  const cloneBrands = {
    Date: (v) => Date.prototype.getTime.call(v),
    RegExp: (v) => Object.getOwnPropertyDescriptor(RegExp.prototype, 'source').get.call(v),
    Map: (v) => Map.prototype.has.call(v),
    Set: (v) => Set.prototype.has.call(v),
    WeakMap: (v) => WeakMap.prototype.has.call(v, {}),
    WeakSet: (v) => WeakSet.prototype.has.call(v, {}),
    ArrayBuffer: (v) => Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'byteLength').get.call(v),
    Promise: (v) => { if (Object.prototype.toString.call(v) !== '[object Promise]') throw new TypeError(); },
    Error: (v) => { if (Object.prototype.toString.call(v) !== '[object Error]') throw new TypeError(); },
    Boolean: (v) => Boolean.prototype.valueOf.call(v),
    Number: (v) => Number.prototype.valueOf.call(v),
    String: (v) => String.prototype.valueOf.call(v),
  };
  const isBuiltin = (v, ...names) => names.some((n) => { try { cloneBrands[n](v); return true; } catch (e) { return false; } });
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
    if (typeof Node !== 'undefined' && (v instanceof Node || isNodeV(v))) throw cloneError(`${Object.prototype.toString.call(v).slice(8, -1)} object`);
    if (v instanceof Promise || v instanceof WeakMap || v instanceof WeakSet || (world && isBuiltin(v, 'Promise', 'WeakMap', 'WeakSet'))) throw cloneError(`#<${Object.prototype.toString.call(v).slice(8, -1)}>`);
    const i = seen.size;
    seen.set(v, i);
    const rec = (x) => ser(x, seen, ports);
    if (Array.isArray(v)) return { $: 'a', i, v: Array.from(v, rec) };
    // Objects of another realm (a same-origin frame's, ADR-0070) by
    // their brand, as `instanceof` sees only this realm's.
    if (v instanceof Date || (world && isBuiltin(v, 'Date'))) return { $: 'd', i, v: Date.prototype.getTime.call(v) };
    if (v instanceof RegExp || (world && isBuiltin(v, 'RegExp'))) return { $: 're', i, s: v.source, f: v.flags };
    if (v instanceof Map || (world && isBuiltin(v, 'Map'))) return { $: 'm', i, v: Array.from(Map.prototype.entries.call(v), ([k, x]) => [rec(k), rec(x)]) };
    if (v instanceof Set || (world && isBuiltin(v, 'Set'))) return { $: 's', i, v: Array.from(Set.prototype.values.call(v), rec) };
    if (v instanceof ArrayBuffer || (world && isBuiltin(v, 'ArrayBuffer'))) return { $: 'ab', i, v: bytesToStr(new Uint8Array(v)) };
    if (ArrayBuffer.isView(v)) {
      const t = VIEWS.find((n) => g[n] && (v instanceof g[n] || tagOf(v) === n)) || (tagOf(v) === undefined ? 'DataView' : 'Uint8Array');
      return { $: 'tv', i, t, b: rec(v.buffer), o: v.byteOffset, l: t === 'DataView' ? v.byteLength : v.length };
    }
    if (v instanceof Blob) return { $: 'bl', i, v: bytesToStr(v[$$bytes]), t: v.type, n: v instanceof File ? v.name : null };
    if (v instanceof Error || (world && isBuiltin(v, 'Error'))) return { $: 'e', i, n: v.name, m: v.message, s: v.stack };
    if (v instanceof Boolean || v instanceof Number || v instanceof String || (world && isBuiltin(v, 'Boolean', 'Number', 'String'))) return { $: 'w', i, v: rec(v.valueOf()) };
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
      super(...arguments);
      const st = initFields(this, init, { data: null, origin: '', lastEventId: '', source: null, ports: [], userActivation: null });
      st.origin = String(st.origin);
      st.lastEventId = String(st.lastEventId);
      st.ports = Object.freeze([...st.ports]);
    }
    initMessageEvent(type, bubbles, cancelable, data, origin, lastEventId, source, ports) {
      const st = evState(this);
      if (st.dispatching) return;
      this.initEvent(type, bubbles, cancelable);
      Object.assign(st, { data: data === undefined ? null : data, origin: origin === undefined ? '' : String(origin),
        lastEventId: lastEventId === undefined ? '' : String(lastEventId), source: source || null, ports: Object.freeze([...(ports || [])]) });
    }
  }
  readonly(MessageEvent, ['data', 'origin', 'lastEventId', 'source', 'ports', 'userActivation']);
  idl(MessageEvent);
  // MessageChannel (HTML §9.5): two entangled ports in this window.
  // BroadcastChannel (HTML §9.5): a message goes to every other channel
  // of the same name whose window has the same origin, among the windows
  // of this runtime (the page and its same-origin frames, ADR-0070), as a
  // task in each.
  const bcShared = world ? (world.bc || (world.bc = new Set())) : new Set();
  class BroadcastChannel extends EventTarget {
    #name;
    #closed = false;
    constructor(name) {
      if (arguments.length < 1) throw new TypeError("Failed to construct 'BroadcastChannel': 1 argument required, but only 0 present.");
      super();
      this.#name = String(name);
      this.onmessage = null;
      this.onmessageerror = null;
      const channel = this;
      bcShared.add({
        channel,
        name: this.#name,
        origin: storageOrigin(),
        open: () => !channel.#closed && !realmClosed,
        deliver: (data, origin) => addTimer(() => {
          if (!channel.#closed) ET.dispatchEvent.call(channel, trustedMessageEvent('message', { data: clone(data), origin }));
        }, 0, [], false),
      });
    }
    get name() { return this.#name; }
    postMessage(data) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'postMessage' on 'BroadcastChannel': 1 argument required, but only 0 present.");
      if (this.#closed) throw domError('InvalidStateError', "Failed to execute 'postMessage' on 'BroadcastChannel': Channel is closed");
      const copy = clone(data);
      const origin = storageOrigin();
      for (const e of [...bcShared]) {
        if (!e.open()) { if (e.channel !== this) bcShared.delete(e); continue; }
        if (e.channel !== this && e.name === this.#name && e.origin === origin) e.deliver(copy, docOrigin());
      }
    }
    close() {
      this.#closed = true;
      for (const e of bcShared) if (e.channel === this) bcShared.delete(e);
    }
  }
  class MessagePort extends EventTarget {
    constructor() {
      super();
      this[$$other] = null;
      this[$$queue] = [];
      this[$$started] = false;
      this[$$closed] = false;
      this[$$onmessage] = null;
    }
    get onmessage() { return this[$$onmessage]; }
    set onmessage(f) { this[$$onmessage] = f; this.start(); } // setting onmessage starts the port
    start() {
      if (this[$$started]) return;
      this[$$started] = true;
      hm(this, $$flush).call(this);
    }
    [$$flush]() {
      if (!this[$$started] || this[$$closed]) return;
      const q = this[$$queue];
      this[$$queue] = [];
      for (const [data, ports] of q) {
        addTimer(() => { if (!this[$$closed]) ET.dispatchEvent.call(this, trustedMessageEvent('message', { data, ports })); }, 0, [], false);
      }
    }
    postMessage(data, transfer) {
      if (this[$$closed]) return;
      if (this[$$remote]) {
        // The other end is in another context (see exportPort).
        H('portPost', this[$$remote][0], this[$$remote][1], encodeMessage(data, transfer));
        return;
      }
      const o = this[$$other];
      if (!o) return;
      o[$$queue].push([clone(data), transferredPorts(transfer)]);
      hm(o, $$flush).call(o);
    }
    close() {
      this[$$closed] = true;
      if (this[$$remote]) {
        H('portClose', this[$$remote][0], this[$$remote][1]);
        remotePorts.delete(this[$$remote].join(':'));
        this[$$remote] = null;
      }
      if (this[$$other]) this[$$other][$$other] = null;
      this[$$other] = null;
    }
  }
  // Ports whose other end is in another context, by "channel:end".
  const remotePorts = new Map();
  // Sends `p` to another context: returns the registry end it travels as.
  // A port entangled with one here becomes end 1 of a new channel, its
  // partner end 0; messages already queued for `p` go along with it.
  function exportPort(p) {
    let end;
    if (p[$$remote]) {
      end = p[$$remote];
      remotePorts.delete(end.join(':'));
      H('portRelease', end[0], end[1]);
    } else {
      const ch = H('portChannel');
      end = [ch, 1];
      const o = p[$$other];
      if (o) {
        o[$$other] = null;
        o[$$remote] = [ch, 0];
        remotePorts.set(ch + ':0', o);
      }
      for (const [data] of p[$$queue]) {
        try { H('portPost', ch, 0, JSON.stringify({ v: ser(data, new Map(), []), p: [] })); } catch (e) { /* held ports: dropped */ }
      }
    }
    p[$$queue] = [];
    p[$$other] = null;
    p[$$remote] = null;
    p[$$closed] = true; // the transferred object is detached here
    return end;
  }
  // Receives a port sent from another context.
  function adoptPort(ch, end) {
    const p = new MessagePort();
    p[$$remote] = [ch, end];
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
    if (new Set(ports).size !== ports.length || ports.some((p) => p[$$closed])) throw cloneError('A MessagePort');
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
      this.port1[$$other] = this.port2;
      this.port2[$$other] = this.port1;
    }
  }
  function transferredPorts(t) {
    const a = Array.isArray(t) ? t : t && typeof t === 'object' && Array.isArray(t.transfer) ? t.transfer : [];
    return a.filter((p) => p instanceof MessagePort);
  }
  const remoteWindows = new Map();
  // CrossOriginProperties (HTML §7.2.1.3.1) of a WindowProxy, with those
  // that have a setter, and of a Location.
  const CROSS_ORIGIN = ['window', 'self', 'location', 'close', 'closed', 'focus', 'blur', 'frames', 'length', 'top', 'opener', 'parent', 'postMessage'];
  const blockedFrame = (what, iface, prep = 'from') => domError('SecurityError', `${what} ${prep} '${iface}': Blocked a frame with origin "${docOrigin()}" from accessing a cross-origin frame.`);
  // CrossOriginPropertyFallback (§7.2.1.3.2): what promise and spread
  // checks probe is undefined, all else throws.
  const crossFallback = (k) => k === 'then' || k === Symbol.toStringTag || k === Symbol.hasInstance || k === Symbol.isConcatSpreadable;
  // Another origin's `location`: `href` can be set and `replace` called,
  // nothing read. (Navigating another window from here is not supported
  // yet, so both are ignored.)
  function crossOriginLocation() {
    const t = { replace() {} };
    return new Proxy(t, {
      get(o, k) {
        if (k === 'replace') return t.replace;
        if (crossFallback(k)) return undefined;
        throw blockedFrame(`Failed to read a named property '${String(k)}'`, 'Location');
      },
      set(o, k) {
        if (k === 'href') return true;
        throw blockedFrame(`Failed to set a named property '${String(k)}'`, 'Location', 'on');
      },
      getPrototypeOf: () => null,
      setPrototypeOf: (o, v) => v === null,
      ownKeys: () => ['replace', 'href', 'then', Symbol.toStringTag, Symbol.hasInstance, Symbol.isConcatSpreadable],
      has(o, k) {
        if (k === 'href' || k === 'replace' || crossFallback(k)) return true;
        throw blockedFrame(`Failed to read a named property '${String(k)}'`, 'Location');
      },
      getOwnPropertyDescriptor(o, k) {
        if (k === 'replace') return { value: t.replace, writable: false, enumerable: false, configurable: true };
        if (k === 'href') return { get: undefined, set() {}, enumerable: false, configurable: true };
        if (crossFallback(k)) return { value: undefined, writable: false, enumerable: false, configurable: true };
        throw blockedFrame(`Failed to read a named property '${String(k)}'`, 'Location');
      },
      defineProperty() { throw blockedFrame('Failed to set a named property', 'Location', 'on'); },
      deleteProperty() { throw blockedFrame('Failed to delete a named property', 'Location'); },
    });
  }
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
      get location() { return crossOriginLocation(); },
      // Setting `location` is allowed across origins; navigating another
      // window from here is not supported yet, so it is ignored.
      set location(v) {
        const u = kind === 'parent' ? H('resolve', String(v)) : null;
        if (u && H('navigationBlocked', null, pageNow() < activeUntil)) throw domError('SecurityError', `Failed to set a named property 'href' on 'Location': The current window does not have permission to navigate the target frame to '${u}'.`);
      },
      get document() { throw blockedFrame("Failed to read a named property 'document'", 'Window'); },
    };
    w.window = w.self = w;
    w.parent = w.top = kind === 'parent' || kind === 'popup' || kind === 'opener' ? w : g.top;
    // A window this one opened (a tab, `kind` popup) or this one's opener:
    // top-level windows of their own, on other threads (popup.rs).
    if (kind === 'popup' || kind === 'opener') {
      let blank = null;
      Object.defineProperties(w, {
        closed: { get: () => H(kind === 'popup' ? 'popupClosed' : 'openerClosed', id), enumerable: true, configurable: true },
        close: { value: () => { if (kind === 'popup') H('popupClose', id); }, writable: true, configurable: true },
        location: {
          configurable: true,
          get() { return crossOriginLocation(); },
          set(v) { const u = H('resolve', String(v)); if (kind === 'popup' && u) H('popupNavigate', id, u); },
        },
        // Until its document arrives, a new window shows its initial
        // about:blank, which is this document's origin (HTML §7.3.1.2).
        document: {
          configurable: true,
          get() {
            if (kind === 'popup' && !H('popupBound', id)) return blank || (blank = document.implementation.createHTMLDocument(''));
            throw blockedFrame("Failed to read a named property 'document'", 'Window');
          },
        },
        opener: { get: () => (kind === 'popup' ? g : null), enumerable: true, configurable: true },
      });
    }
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
        throw blockedFrame(`Failed to read a named property '${k}'`, 'Window');
      },
      set(t, k, v) {
        if (sameOriginWindow(kind, id)) return Reflect.set(t, k, v);
        if (k === 'location') { t.location = v; return true; }
        throw blockedFrame(`Failed to set a named property '${String(k)}'`, 'Window', 'on');
      },
      // WindowProxy's other internal methods across origins (HTML
      // §7.2.3): the allow-list, not enumerable, under no prototype.
      getPrototypeOf: (t) => (sameOriginWindow(kind, id) ? Object.getPrototypeOf(t) : null),
      ownKeys(t) {
        if (sameOriginWindow(kind, id)) return Reflect.ownKeys(t);
        return [...CROSS_ORIGIN, 'then', Symbol.toStringTag, Symbol.hasInstance, Symbol.isConcatSpreadable];
      },
      getOwnPropertyDescriptor(t, k) {
        if (sameOriginWindow(kind, id)) return Reflect.getOwnPropertyDescriptor(t, k);
        if (CROSS_ORIGIN.includes(k)) {
          if (typeof Reflect.getOwnPropertyDescriptor(t, k)?.value === 'function') return { value: t[k], writable: false, enumerable: false, configurable: true };
          const get = Object.getOwnPropertyDescriptor({ get [k]() { return k in t ? t[k] : null; } }, k).get;
          const set = k === 'location' ? Object.getOwnPropertyDescriptor({ set location(v) { t.location = v; } }, k).set : undefined;
          return { get, set, enumerable: false, configurable: true };
        }
        if (crossFallback(k)) return { value: undefined, writable: false, enumerable: false, configurable: true };
        throw blockedFrame(`Failed to read a named property '${String(k)}'`, 'Window');
      },
      defineProperty(t, k, d) {
        if (sameOriginWindow(kind, id)) return Reflect.defineProperty(t, k, d);
        // (A `location = …` through [[Set]] ends here.)
        if (k === 'location' && 'value' in d) { t.location = d.value; return true; }
        throw blockedFrame(`Failed to set a named property '${String(k)}'`, 'Window', 'on');
      },
    });
    // `self`, `window` and (for frames) `frames` are the proxy itself.
    w.window = w.self = proxy;
    if (kind !== 'parent') w.frames = proxy;
    if (kind === 'popup' || kind === 'opener') w.parent = w.top = proxy;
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
  // Whether the frame's sandbox gives its document an origin of its own
  // (no `allow-same-origin`, here or on this document).
  // Blank frames that were sandboxed so when they got their document.
  const sandboxedBlanks = new WeakSet();
  const sandboxedOrigin = (el) => {
    if (opaqueOrigin) return true;
    const s = aGet(el, 'sandbox');
    return s !== null && !/(^|[\t\n\f\r ])allow-same-origin($|[\t\n\f\r ])/i.test(s);
  };
  // Whether the window is same-origin with this document: an <iframe>
  // without a src (or about:blank, srcdoc) inherits our origin.
  function sameOriginWindow(kind, id) {
    if (kind === 'parent') return g.origin !== 'null' && H('parentOrigin') === g.origin;
    if (kind !== 'frame') return false;
    const el = wrap(id);
    if (!el || !el.isConnected || sandboxedOrigin(el)) return false;
    if (aHas(el, 'srcdoc')) return true;
    const src = (aGet(el, 'src') || '').trim();
    if (src === '' || /^about:(blank|srcdoc)$/i.test(src)) return true;
    if (g.origin === 'null') return false;
    try { return new URL(String(H('resolve', src) || src)).origin === g.origin; } catch (e) { return false; }
  }
  const framed = H('framed');
  const parentWindow = joined ? joined.parent : framed ? remoteWindow('parent', 0) : g;
  // postMessage to this window, from this window or another realm's
  // (same-origin frames, ADR-0070): `source` is the caller's window.
  // The caller's window is the one `withIncumbent` found (see the
  // window's `postMessage` where the realms' members are made aware of
  // their receiver), else the realm last entered.
  function postToSelf(data, targetOrigin, transfer) {
    const from = world && world.caller;
    const copy = clone(data);
    const source = from && [...world.realms.values()].some((r) => r.g === from) ? from : incumbent();
    let origin = docOrigin();
    try { origin = source.origin; } catch (e) { /* this window's */ }
    const ports = transferredPorts(transfer !== undefined ? transfer : targetOrigin);
    addTimer(() => ET.dispatchEvent.call(g, trustedMessageEvent('message', { data: copy, origin, source, ports })), 0, [], false);
  }
  // A blank frame (no `src`, or about:blank) is same-origin and its window
  // is reachable at once (HTML §7.3.1). With V8 it is a window of its own
  // (`realmFrameWindow` below, ADR-0070). Under QuickJS (ADR-0022), and
  // with V8 only when the page has made too many realms, it is a stand-in:
  // a realm with its own `Array`, `JSON`, `eval`… (pages take pristine
  // built-ins from one, and compare `frame.Array !== Array`), an empty
  // document and this page's Web APIs as they were before its scripts ran
  // (`platformGlobals`, taken when the prelude ends; the interfaces'
  // prototypes are shared with the page).
  let platformGlobals = [];
  let nativeToString = null; // set when the prelude ends
  const blankWindows = new WeakMap(); // el → its stand-in window
  // Globals that are this window to its attributes and operations:
  // extensions' isolated worlds and stand-in windows.
  const otherWindows = new WeakSet();
  const blankFrame = (el) => !aHas(el, 'srcdoc') && /^(about:blank)?$/i.test((aGet(el, 'src') || '').trim());
  // A same-origin frame whose document the engine has put into this tree
  // (ADR-0070, V8 only): [document id, URL, whether its scripts are this
  // runtime's to run], else null.
  const adoptedFrame = (el) => (frameAccess ? H('frameDoc', nid(el)) : null);
  // The stand-in window of a blank frame (see above).
  function blankWindow(el) {
    const known = blankWindows.get(el);
    if (known) return known;
    // With no realm ready (a script may take only a few at a time), the
    // window is an object with the page's own built-ins.
    const w = (newRealm && newRealm()) || {};
    delete w[Symbol.toStringTag];
    const href = 'about:blank';
    const navigate = (u) => aSet(el, 'src', String(u));
    const doc = document.implementation.createHTMLDocument('');
    for (const t of doc.querySelectorAll('title')) t.remove();
    const loc = {
      protocol: 'about:', host: '', hostname: '', port: '', pathname: 'blank', search: '', hash: '', origin: 'null', ancestorOrigins: [],
      get href() { return 'about:blank'; },
      set href(u) { navigate(u); },
      assign: navigate,
      replace: navigate,
      reload() {},
      toString() { return 'about:blank'; },
    };
    const own = {
      window: w, self: w, frames: w, parent: g, top: g.top, frameElement: el, document: doc, location: loc, length: 0, closed: false, opener: null,
      name: aGet(el, 'name') || '', event: undefined,
      postMessage(data) {
        const copy = clone(data);
        addTimer(() => ET.dispatchEvent.call(w, trustedMessageEvent('message', { data: copy, origin: docOrigin(), source: g })), 0, [], false);
      },
    };
    for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) own[k] = (...a) => ET[k].apply(w, a);
    for (const [k, d] of platformGlobals) {
      if (k in own || Object.prototype.hasOwnProperty.call(w, k)) continue;
      try { Object.defineProperty(w, k, k.startsWith('on') ? { value: null, writable: true, configurable: true, enumerable: true } : d); } catch (e) { /* fixed in the realm */ }
    }
    for (const [k, v] of Object.entries(own)) Object.defineProperty(w, k, { value: v, writable: true, configurable: true, enumerable: true });
    Object.setPrototypeOf(w, g.Window.prototype);
    otherWindows.add(w);
    if (nativeToString && w.Function) w.Function.prototype.toString = nativeToString(w.Function.prototype.toString);
    for (const [k, v] of [['defaultView', w], ['location', loc], ['URL', href], ['documentURI', href], ['readyState', 'complete']]) {
      Object.defineProperty(doc, k, { get: () => v, set(u) { if (k === 'location') loc.href = u; }, configurable: true });
    }
    liveDocuments.add(doc);
    blankWindows.set(el, w);
    return w;
  }
  // The frame's window and document as script reaches them: a blank or
  // adopted same-origin frame's own, else (another origin, or a frame
  // with scripts of its own) the proxy of ADR-0011, with no document.
  function frameWindow(el) {
    if (world) return realmFrameWindow(el);
    if (!el.isConnected) {
      blankWindows.delete(el); // a frame put back in gets a new window
      return null;
    }
    return (blankFrame(el) && blankWindow(el)) || remoteWindow('frame', nid(el));
  }
  // With V8 (ADR-0070), a same-origin frame's window is a realm of this
  // runtime booted with this prelude, so it has its own `document`,
  // `location`, `navigator`, timers and interfaces, as in Chrome: for a
  // blank frame, bound to a new blank document; for a frame whose
  // document the engine put into this tree, to that document.
  const frameRealms = new WeakMap(); // <iframe> → its realm (see `realmApi`)
  function realmFrameWindow(el) {
    const known = frameRealms.get(el);
    if (!el.isConnected || !liveDocument(nRoot(el, true))) {
      if (known) closeRealm(el, known);
      return null;
    }
    const adopted = adoptedFrame(el);
    // A frame loading a document of this origin shows its initial
    // about:blank document until the response arrives (HTML §7.3.1
    // "create a new child navigable"), not another origin's proxy.
    // A `javascript:` URL runs in the window the frame has (its document
    // is replaced only by a string result).
    if (!adopted && known && !known.closed && jsUrl(el)) return known.g;
    // (A sandbox applies to the documents loaded after it is set: a blank
    // document there already keeps its origin.)
    const key = adopted ? adopted[0] : blankFrame(el) ? (sandboxedBlanks.has(el) || (sandboxedOrigin(el) && !(known && known.docKey === 'blank')) ? null : 'blank') : loadingSameOrigin(el) || (jsUrl(el) && !sandboxedOrigin(el)) ? 'initial' : null;
    if (known && !known.closed && known.docKey === key) return known.g;
    if (key === null) {
      if (known) closeRealm(el, known);
      return remoteWindow('frame', nid(el));
    }
    const r = startRealm(el, adopted, false, known && !known.closed ? known : null);
    if (!r) {
      if (known) closeRealm(el, known);
      return key === 'blank' ? blankWindow(el) : remoteWindow('frame', nid(el));
    }
    r.docKey = key;
    return r.g;
  }
  // Frames whose document turned out not to be this runtime's (another
  // origin, or a page on a thread of its own): their window is the proxy.
  const remoteFrames = new WeakSet();
  // Whether `el` is a frame whose `src` (or `srcdoc`) is this origin's,
  // whose document has not arrived yet.
  function loadingSameOrigin(el) {
    if (remoteFrames.has(el) || sandboxedOrigin(el)) return false;
    if (aHas(el, 'srcdoc')) return true;
    const src = (aGet(el, 'src') || '').trim();
    if (!src || g.origin === 'null') return false;
    try { return new URL(String(H('resolve', src) || src)).origin === g.origin; } catch (e) { return false; }
  }
  // Boots a realm for `el`'s window; `adopted` is [document, URL] for a
  // held document, else the realm gets a blank one. With `scripts`, the
  // realm runs the document's scripts and its load (see `__realmLoad`).
  // `replacing`: the realm of the frame's previous document, whose window
  // (the same `WindowProxy`, HTML §7.2.3) the new realm takes over.
  function startRealm(el, adopted, scripts, replacing) {
    // The first document of this origin after the initial about:blank one
    // keeps its Window (HTML §7.4.6 "initialize the document object" step
    // 6.3): what script set on that window is still there.
    const carried = replacing && replacing.docKey === 'initial' && adopted ? replacing.userProps() : null;
    // A frame navigated, after its load, to another URL: a new entry in
    // the joint session history (a reload, or a navigation during the
    // load, replaces the current one; HTML §7.4.2.2 step 12).
    if (replacing && adopted && replacing.docKey !== 'initial' && replacing.docKey !== 'blank' && !replacing.loadPending) {
      let was = null;
      try { was = String(replacing.g.location.href); } catch (e) { /* closed */ }
      if (was !== null && was !== String(adopted[1])) world.frameNavs = (world.frameNavs || 0) + 1;
    }
    // The old document unloads while its window is still its own.
    if (replacing && replacing.docKey !== 'initial' && replacing.docKey !== 'blank') {
      try { replacing.unload(true); } catch (e) { reportError(e); }
    }
    const w = newRealm && newRealm(replacing ? replacing.g : undefined, true);
    if (!w) return null;
    if (replacing) closeRealm(el, replacing, true);
    const made = H('realmNew', nid(el), adopted ? adopted[0] : null, adopted ? adopted[1] : 'about:blank');
    if (!made) return null;
    try {
      bootRealm(w, made[0], { world, key: made[0], parent: g, frameElement: el, scripts, frameLoad: (f) => firePlatformEvent(f, 'load') });
    } catch (e) {
      reportError(e);
      return null;
    }
    const r = world.realms.get(made[0]);
    if (!r) return null;
    if (carried) for (const [k, d] of carried) { try { Object.defineProperty(r.g, k, d); } catch (e) { /* not configurable */ } }
    frameRealms.set(el, r);
    childRealms.add(r);
    liveDocuments.add(r.g.document);
    return r;
  }
  // `reused`: the window lives on with the frame's next document.
  function closeRealm(el, r, reused) {
    frameRealms.delete(el); // a frame put back in gets a new window
    childRealms.delete(r);
    // The initial about:blank document unloads without a word.
    if (r.docKey !== 'initial' && r.docKey !== 'blank') {
      try { r.unload(reused); } catch (e) { reportError(e); }
    }
    r.close(reused);
  }
  // After a change to the tree: the windows of frames no longer in a
  // live document are closed (HTML §7.3.3 "destroy a child navigable").
  function closeRemovedRealms() {
    for (const r of childRealms) {
      const el = r.frameElement;
      if (!el.isConnected || !liveDocument(nRoot(el, true))) closeRealm(el, r);
    }
  }
  // Whether `d` is the document of a live window: this one's, or a frame
  // realm's whose window is open.
  const liveDocument = (d) => d === document || liveDocuments.has(d);
  Object.defineProperty(g.HTMLIFrameElement.prototype, 'contentWindow', { get() { return frameWindow(this); }, configurable: true });
  // `getSVGDocument()` (HTML §4.8.5): the frame's document, if it is XML's.
  Object.defineProperty(g.HTMLIFrameElement.prototype, 'getSVGDocument', {
    value: { getSVGDocument() { const d = this.contentDocument; return d && d.contentType === 'image/svg+xml' ? d : null; } }.getSVGDocument,
    writable: true, enumerable: true, configurable: true,
  });
  Object.defineProperty(g.HTMLIFrameElement.prototype, 'contentDocument', {
    get() {
      if (world) {
        const w = realmFrameWindow(this);
        return w && frameRealms.get(this) ? w.document : null;
      }
      if (!this.isConnected) return null;
      return blankFrame(this) ? (blankWindow(this) || {}).document || null : null;
    },
    configurable: true,
  });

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
        if (part instanceof Blob) chunks.push(part[$$bytes]);
        else if (part instanceof ArrayBuffer) chunks.push(new Uint8Array(part.slice(0)));
        else if (ArrayBuffer.isView(part)) chunks.push(new Uint8Array(part.buffer.slice(part.byteOffset, part.byteOffset + part.byteLength)));
        else chunks.push(utf8(String(part)));
      }
      const bytes = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
      let at = 0;
      for (const c of chunks) { bytes.set(c, at); at += c.length; }
      this[$$bytes] = bytes;
      const type = opts && opts.type !== undefined ? String(opts.type) : '';
      this.type = /^[ -~]*$/.test(type) ? type.toLowerCase() : '';
    }
    get size() { return this[$$bytes].length; }
    slice(start, end, type) {
      const n = this.size;
      const clamp = (x, d) => (x === undefined ? d : x < 0 ? Math.max(n + x, 0) : Math.min(x, n));
      const b = new Blob([], { type: type === undefined ? '' : type });
      b[$$bytes] = this[$$bytes].slice(clamp(start, 0), Math.max(clamp(end, n), clamp(start, 0)));
      return b;
    }
    text() { return Promise.resolve(new TextDecoder().decode(this[$$bytes])); }
    arrayBuffer() { return Promise.resolve(this[$$bytes].slice().buffer); }
    // File API §3.3.4: the bytes as a stream of Uint8Array chunks.
    stream() { const b = this[$$bytes].slice(); return new ReadableStream({ start(c) { if (b.length) c.enqueue(b); c.close(); } }); }
    bytes() { return Promise.resolve(this[$$bytes].slice()); }
  }
  Object.defineProperty(Blob.prototype, Symbol.toStringTag, { value: 'Blob', configurable: true });
  class File extends Blob {
    constructor(parts, name, opts) {
      super(parts, opts);
      this.name = String(name);
      this.lastModified = opts && opts.lastModified !== undefined ? Number(opts.lastModified) : Date.now();
    }
  }
  Object.defineProperty(File.prototype, Symbol.toStringTag, { value: 'File', configurable: true });
  // FormData (XHR §5): name/value entries, a value a string or a File.
  // Built from a <form> with HTML §4.10.21.4 "construct the entry list";
  // sent as multipart/form-data (HTML §4.10.21.8).
  const FD = Symbol('formData');
  const fdState = (t, what) => {
    if (!t || !t[FD]) throw new TypeError(`Failed to execute '${what}' on 'FormData': Illegal invocation`);
    return t[FD];
  };
  // An entry's value: a string, or a File (a Blob becomes a File "blob").
  function fdValue(what, args) {
    const [, value, filename] = args;
    if (args.length < 2) throw new TypeError(`Failed to execute '${what}' on 'FormData': 2 arguments required, but only ${args.length} present.`);
    if (value instanceof Blob) {
      const name = filename !== undefined ? String(filename) : value instanceof File ? value.name : 'blob';
      if (value instanceof File && filename === undefined) return value;
      return new File([value], name, { type: value.type, lastModified: value instanceof File ? value.lastModified : Date.now() });
    }
    if (args.length > 2) throw new TypeError(`Failed to execute '${what}' on 'FormData': parameter 2 is not of type 'Blob'.`);
    return String(value);
  }
  // HTML §4.10.21.4: the submittable controls of `form`, in tree order.
  function formEntries(form, submitter) {
    const out = [];
    const disabled = (el) => aHas(el, 'disabled') || !!(el.parentNode && el.parentNode.closest && el.parentNode.closest('fieldset[disabled]'));
    for (const el of qsa(document, 'button, input, select, textarea')) {
      if (el.form !== form || disabled(el) || el.closest('datalist')) continue;
      const type = el.localName === 'input' ? (aGet(el, 'type') || 'text').toLowerCase() : el.localName === 'button' ? (aGet(el, 'type') || 'submit').toLowerCase() : el.localName;
      const isButton = el.localName === 'button' || ['submit', 'image', 'reset', 'button'].includes(type);
      if (isButton && el !== submitter) continue;
      if ((type === 'checkbox' || type === 'radio') && !aHas(el, 'checked')) continue;
      const name = aGet(el, 'name');
      if (type === 'image') {
        const p = name ? name + '.' : '';
        out.push([p + 'x', '0'], [p + 'y', '0']);
        continue;
      }
      if (!name) continue;
      if (el.localName === 'select') {
        for (const o of selectedIn(el)) if (!aHas(o, 'disabled')) out.push([name, o.value]);
      } else if (type === 'checkbox' || type === 'radio') out.push([name, aGet(el, 'value') ?? 'on']);
      else if (type === 'file') out.push([name, new File([], '', { type: 'application/octet-stream' })]);
      else out.push([name, String(el.value ?? '')]);
    }
    return out;
  }
  class FormData {
    constructor(form, submitter) {
      this[FD] = [];
      if (form === undefined) return;
      if (!isElementV(form) || form.localName !== 'form') throw new TypeError("Failed to construct 'FormData': parameter 1 is not of type 'HTMLFormElement'.");
      if (submitter !== undefined && submitter !== null && submitter.form !== form) throw domError('NotFoundError', "Failed to construct 'FormData': The specified element is not owned by this form element");
      this[FD] = formEntries(form, submitter);
    }
    append(name, value, filename) { fdState(this, 'append').push([String(name), fdValue('append', arguments)]); }
    delete(name) {
      const e = fdState(this, 'delete');
      name = String(name);
      for (let i = e.length - 1; i >= 0; i--) if (e[i][0] === name) e.splice(i, 1);
    }
    get(name) {
      const e = fdState(this, 'get').find(([n]) => n === String(name));
      return e ? e[1] : null;
    }
    getAll(name) { return fdState(this, 'getAll').filter(([n]) => n === String(name)).map(([, v]) => v); }
    has(name) { return fdState(this, 'has').some(([n]) => n === String(name)); }
    set(name, value, filename) {
      const e = fdState(this, 'set');
      const v = fdValue('set', arguments);
      name = String(name);
      const i = e.findIndex(([n]) => n === name);
      if (i < 0) { e.push([name, v]); return; }
      e[i] = [name, v];
      for (let j = e.length - 1; j > i; j--) if (e[j][0] === name) e.splice(j, 1);
    }
    entries() { return fdState(this, 'entries').map(([n, v]) => [n, v])[Symbol.iterator](); }
    forEach(cb, thisArg) { for (const [n, v] of [...fdState(this, 'forEach')]) cb.call(thisArg, v, n, this); }
    keys() { return fdState(this, 'keys').map(([n]) => n)[Symbol.iterator](); }
    values() { return fdState(this, 'values').map(([, v]) => v)[Symbol.iterator](); }
  }
  Object.defineProperty(FormData.prototype, Symbol.iterator, { value: FormData.prototype.entries, writable: true, configurable: true });
  idl(FormData);
  // HTML §4.10.21.8 multipart/form-data: [body bytes, boundary].
  function multipart(fd) {
    const chars = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789';
    let boundary = '----WebKitFormBoundary';
    for (let i = 0; i < 16; i++) boundary += chars[Math.floor(Math.random() * chars.length)];
    const escape = (str) => str.replace(/\n/g, '%0A').replace(/\r/g, '%0D').replace(/"/g, '%22');
    const crlf = (str) => str.replace(/\r\n|\r|\n/g, '\r\n');
    const parts = [];
    for (const [name, value] of fd[FD]) {
      let head = `--${boundary}\r\nContent-Disposition: form-data; name="${escape(crlf(name))}"`;
      if (value instanceof File) {
        head += `; filename="${escape(value.name)}"\r\nContent-Type: ${value.type || 'application/octet-stream'}\r\n\r\n`;
        parts.push(utf8(head), value[$$bytes], utf8('\r\n'));
      } else {
        parts.push(utf8(`${head}\r\n\r\n${crlf(value)}\r\n`));
      }
    }
    parts.push(utf8(`--${boundary}--\r\n`));
    return [new Blob(parts)[$$bytes], boundary];
  }

  class FileReader extends EventTarget {
    constructor() {
      super();
      this.readyState = 0;
      this.result = null;
      this.error = null;
      for (const n of ['loadstart', 'progress', 'load', 'loadend', 'error', 'abort']) this['on' + n] = null;
    }
    [$$read](blob, how) {
      if (!(blob instanceof Blob)) throw new TypeError("Failed to execute 'read' on 'FileReader': parameter 1 is not of type 'Blob'.");
      if (this.readyState === 1) throw domError('InvalidStateError', 'The object is already busy reading Blobs.');
      this.readyState = 1;
      this.result = null;
      addTimer(() => {
        ET.dispatchEvent.call(this, new Event('loadstart'));
        const b = blob[$$bytes];
        this.result = how === 'text' ? new TextDecoder().decode(b)
          : how === 'buffer' ? b.slice().buffer
          : how === 'binary' ? bytesToStr(b)
          : `data:${blob.type || 'application/octet-stream'};base64,${btoa(bytesToStr(b))}`;
        this.readyState = 2;
        ET.dispatchEvent.call(this, new Event('load'));
        ET.dispatchEvent.call(this, new Event('loadend'));
      }, 0, [], false);
    }
    readAsText(b) { hm(this, $$read).call(this, b, 'text'); }
    readAsArrayBuffer(b) { hm(this, $$read).call(this, b, 'buffer'); }
    readAsBinaryString(b) { hm(this, $$read).call(this, b, 'binary'); }
    readAsDataURL(b) { hm(this, $$read).call(this, b, 'url'); }
    abort() { this.readyState = 2; this.result = null; }
  }
  FileReader.EMPTY = 0;
  FileReader.LOADING = 1;
  FileReader.DONE = 2;
  // blob: URLs created in this context (File API §8).
  const blobUrls = new Map();
  URL.createObjectURL = function createObjectURL(blob) {
    if (!(blob instanceof Blob) && !(blob instanceof MediaSource)) throw new TypeError("Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.");
    const u = `blob:${docOrigin()}/${crypto.randomUUID()}`;
    blobUrls.set(u, blob);
    return u;
  };
  URL.revokeObjectURL = function revokeObjectURL(u) { blobUrls.delete(String(u)); };

  // ---- Media Source Extensions (W3C MSE; FR-MEDIA-4) ---------------------------
  // The engine's players take ISO BMFF streams of H.264 (and AV1 where
  // the hardware decodes it, ADR-0039) and AAC-LC (VideoToolbox decodes,
  // layers show the frames, ADR-0034): what `isTypeSupported` says, so a
  // site offers those.
  // What `canPlayType` answers (see there).
  function canPlay(type) {
    if (!H('mediaSupported')) return '';
    const m = /^\s*(video|audio)\/(?:mp4|x-m4a)\s*(?:;\s*codecs\s*=\s*"?([^"]*)"?)?\s*$/i.exec(String(type));
    if (!m) return '';
    if (m[2] === undefined) return 'maybe';
    let answer = 'probably';
    for (const c of m[2].split(',').map((c) => c.trim())) {
      if (/^avc1\.[0-9a-f]{6}$/i.test(c) && m[1].toLowerCase() === 'video') continue;
      if (av1Codec(c) && m[1].toLowerCase() === 'video') continue;
      if (/^mp4a\.(?:40\.0?2|67)$/i.test(c)) continue;
      if (/^mp4a\.40$/i.test(c)) { answer = 'maybe'; continue; }
      return '';
    }
    return answer;
  }
  // An AV1 codec string the hardware decoder plays (AV1 in ISO BMFF
  // §5): Main profile, 8 or 10 bits, with or without the colour fields
  // (Chrome accepts HDR ones too; sites send HDR only to HDR screens).
  function av1Codec(c) {
    return /^av01\.0\.\d{2}[MH]\.(08|10)(?:\.[01]\.[0-3]{3}\.\d{2}\.\d{2}\.\d{2}\.[01])?$/.test(c) && H('av1Supported');
  }
  function sourceType(type) {
    const m = /^\s*(video|audio)\/mp4\s*((?:;[^;]*)*)$/i.exec(String(type));
    if (!m || !H('mediaSupported')) return null;
    const params = {};
    for (const part of m[2].split(';')) {
      const eq = part.indexOf('=');
      if (eq > 0) params[part.slice(0, eq).trim().toLowerCase()] = part.slice(eq + 1).trim().replace(/^"|"$/g, '');
    }
    const video = m[1].toLowerCase() === 'video';
    for (const c of (params.codecs || '').split(',').map((c) => c.trim()).filter(Boolean)) {
      if (/^avc[13]\.[0-9a-f]{6}$/i.test(c) && video) continue;
      if (av1Codec(c) && video) continue;
      if (/^mp4a\.40\.0?2$/i.test(c)) continue;
      return null;
    }
    // Chrome ignores `width`, `height`, `framerate`, `bitrate`, `eotf` and
    // other extra parameters (it answers yes to `height=99999`); only
    // TV browsers check them. YouTube probes for that, and took a browser
    // that checks them for a TV, starting it in H.264 (ADR-0039).
    return { video };
  }
  const queueEvent = (target, type) => addTimer(() => firePlatformEvent(target, type), 0, [], false);
  class SourceBufferList extends EventTarget {
    constructor() { super(); this[$$list] = []; this.onaddsourcebuffer = null; this.onremovesourcebuffer = null; }
    get length() { return this[$$list].length; }
    [Symbol.iterator]() { return this[$$list][Symbol.iterator](); }
  }
  const listed = (list) => new Proxy(list, {
    get(t, k) { return typeof k === 'string' && /^\d+$/.test(k) ? t[$$list][+k] : Reflect.get(t, k, t); },
    has(t, k) { return typeof k === 'string' && /^\d+$/.test(k) ? +k < t[$$list].length : Reflect.has(t, k); },
  });
  class SourceBuffer extends EventTarget {
    constructor(key) {
      if (key !== sourceKey) throw new TypeError('Illegal constructor');
      super();
      for (const n of ['updatestart', 'update', 'updateend', 'error', 'abort']) this['on' + n] = null;
    }
    get updating() { return this[$$updating]; }
    get buffered() {
      if (!this[$$source]) throw domError('InvalidStateError', "Failed to read the 'buffered' property from 'SourceBuffer': This SourceBuffer has been removed from the parent media source.");
      return timeRanges(flatRanges(H('mseRanges', nid(this[$$source][$$el]), this[$$id])));
    }
    get mode() { return this[$$mode]; }
    set mode(v) { if (v === 'segments' || v === 'sequence') { hm(this, $$check).call(this, 'mode'); this[$$mode] = v; } }
    get timestampOffset() { return this[$$offset]; }
    set timestampOffset(v) { v = Number(v); if (!Number.isFinite(v)) throw new TypeError("Failed to set the 'timestampOffset' property on 'SourceBuffer': The provided double value is non-finite."); hm(this, $$check).call(this, 'timestampOffset'); this[$$offset] = v; }
    get appendWindowStart() { return this[$$windowStart]; }
    set appendWindowStart(v) { hm(this, $$check).call(this, 'appendWindowStart'); this[$$windowStart] = Number(v); }
    get appendWindowEnd() { return this[$$windowEnd]; }
    set appendWindowEnd(v) { hm(this, $$check).call(this, 'appendWindowEnd'); this[$$windowEnd] = Number(v); }
    // §3.5: not removed, not updating; an ended source opens again.
    [$$check](what) {
      const ms = this[$$source];
      if (!ms) throw domError('InvalidStateError', `Failed to execute '${what}' on 'SourceBuffer': This SourceBuffer has been removed from the parent media source.`);
      if (this[$$updating]) throw domError('InvalidStateError', `Failed to execute '${what}' on 'SourceBuffer': This SourceBuffer is still processing an 'appendBuffer' or 'remove' operation.`);
      if (ms[$$state] === 'ended') { ms[$$state] = 'open'; queueEvent(ms, 'sourceopen'); }
    }
    [$$run](work) {
      this[$$updating] = true;
      const run = ++this[$$runs];
      queueEvent(this, 'updatestart');
      addTimer(() => {
        if (this[$$runs] !== run || !this[$$source]) return;
        const error = work();
        this[$$updating] = false;
        if (error) {
          // The append error algorithm (§3.5.3).
          console.warn('SourceBuffer: ' + error);
          firePlatformEvent(this, 'error');
          firePlatformEvent(this, 'updateend');
          if (this[$$source]) this[$$source].endOfStream('decode');
          return;
        }
        firePlatformEvent(this, 'update');
        firePlatformEvent(this, 'updateend');
      }, 0, [], false);
    }
    appendBuffer(data) {
      const u8 = data instanceof ArrayBuffer ? new Uint8Array(data) : ArrayBuffer.isView(data) ? new Uint8Array(data.buffer, data.byteOffset, data.byteLength) : null;
      if (!u8) throw new TypeError("Failed to execute 'appendBuffer' on 'SourceBuffer': parameter 1 is not of type 'ArrayBuffer'.");
      hm(this, $$check).call(this, 'appendBuffer');
      const el = this[$$source][$$el];
      // The prepare append algorithm (§3.5.4): coded frame eviction, and
      // QuotaExceededError if the buffer is still full.
      if (H('msePrepare', nid(el), this[$$id], u8.length) === false) throw domError('QuotaExceededError', "Failed to execute 'appendBuffer' on 'SourceBuffer': The SourceBuffer is full, and cannot free space to append additional buffers.");
      const bytes = bytesToStr(u8);
      hm(this, $$run).call(this, () => {
        const e = H('mseAppend', nid(el), this[$$id], bytes, this[$$offset]);
        if (mediaLog) H('log', 'info', `[media] append ${u8.length}B -> ${e || 'ok'} buffered=${JSON.stringify(H('mseRanges', nid(el), this[$$id]))}`);
        if (!e) watchMedia(el);
        return e;
      });
    }
    remove(start, end) {
      start = Number(start); end = Number(end);
      if (!(start >= 0) || !(end > start)) throw new TypeError("Failed to execute 'remove' on 'SourceBuffer': The start or end provided is invalid.");
      hm(this, $$check).call(this, 'remove');
      const el = this[$$source][$$el];
      hm(this, $$run).call(this, () => { H('mseRemove', nid(el), this[$$id], start, end === Infinity ? 1e18 : end); return null; });
    }
    abort() {
      const ms = this[$$source];
      if (!ms || ms[$$state] !== 'open') throw domError('InvalidStateError', "Failed to execute 'abort' on 'SourceBuffer': This SourceBuffer has been removed from the parent media source, or it is not open.");
      if (this[$$updating]) {
        this[$$runs]++;
        this[$$updating] = false;
        queueEvent(this, 'abort');
        queueEvent(this, 'updateend');
      }
      this[$$windowStart] = 0;
      this[$$windowEnd] = Infinity;
    }
    changeType(type) {
      const t = sourceType(type);
      if (!t || t.video !== this[$$video]) throw domError('NotSupportedError', `Failed to execute 'changeType' on 'SourceBuffer': The type provided ('${type}') is not supported.`);
      hm(this, $$check).call(this, 'changeType');
    }
  }
  const sourceKey = {};
  class MediaSource extends EventTarget {
    constructor() {
      super();
      this[$$state] = 'closed';
      this[$$duration] = NaN;
      this[$$el] = null;
      this[$$buffers] = new SourceBufferList();
      this[$$active] = new SourceBufferList();
      for (const n of ['sourceopen', 'sourceended', 'sourceclose']) this['on' + n] = null;
    }
    static isTypeSupported(type) {
      const ok = sourceType(type) !== null;
      if (mediaLog) H('log', 'info', `[media] isTypeSupported(${type}) = ${ok}`);
      return ok;
    }
    static get canConstructInDedicatedWorker() { return false; }
    get readyState() { return this[$$state]; }
    get sourceBuffers() { return listed(this[$$buffers]); }
    get activeSourceBuffers() { return listed(this[$$active]); }
    get duration() { return this[$$state] === 'closed' ? NaN : this[$$duration]; }
    set duration(v) {
      v = Number(v);
      if (v < 0 || Number.isNaN(v)) throw new TypeError("Failed to set the 'duration' property on 'MediaSource': The provided double value is invalid.");
      hm(this, $$open).call(this, 'duration');
      this[$$duration] = v;
      H('mseState', nid(this[$$el]), v === Infinity ? 1e18 : v, false);
    }
    [$$open](what) {
      if (this[$$state] !== 'open') throw domError('InvalidStateError', `Failed to execute '${what}' on 'MediaSource': The MediaSource's readyState is not 'open'.`);
      if (this[$$buffers][$$list].some((b) => b[$$updating])) throw domError('InvalidStateError', `Failed to execute '${what}' on 'MediaSource': The 'updating' attribute is true on one or more of this MediaSource's SourceBuffers.`);
    }
    addSourceBuffer(type) {
      if (type === '') throw new TypeError("Failed to execute 'addSourceBuffer' on 'MediaSource': The type provided is empty.");
      const t = sourceType(type);
      if (!t) throw domError('NotSupportedError', `Failed to execute 'addSourceBuffer' on 'MediaSource': The type provided ('${type}') is unsupported.`);
      if (this[$$state] !== 'open') throw domError('InvalidStateError', "Failed to execute 'addSourceBuffer' on 'MediaSource': The MediaSource's readyState is not 'open'.");
      const id = H('mseAddBuffer', nid(this[$$el]), t.video);
      if (id === null) throw domError('QuotaExceededError', "Failed to execute 'addSourceBuffer' on 'MediaSource': This MediaSource has reached the limit of SourceBuffer objects it can handle.");
      const b = new SourceBuffer(sourceKey);
      Object.assign(b, { [$$source]: this, [$$id]: id, [$$video]: t.video, [$$updating]: false, [$$mode]: 'segments', [$$offset]: 0, [$$windowStart]: 0, [$$windowEnd]: Infinity, [$$runs]: 0 });
      this[$$buffers][$$list].push(b);
      this[$$active][$$list].push(b);
      queueEvent(this[$$buffers], 'addsourcebuffer');
      queueEvent(this[$$active], 'addsourcebuffer');
      return b;
    }
    removeSourceBuffer(b) {
      const i = this[$$buffers][$$list].indexOf(b);
      if (i < 0) throw domError('NotFoundError', "Failed to execute 'removeSourceBuffer' on 'MediaSource': The SourceBuffer provided is not contained in this MediaSource.");
      if (b[$$updating]) b.abort();
      H('mseRemove', nid(this[$$el]), b[$$id], 0, 1e18);
      b[$$source] = null;
      this[$$buffers][$$list].splice(i, 1);
      this[$$active][$$list].splice(this[$$active][$$list].indexOf(b), 1);
      queueEvent(this[$$buffers], 'removesourcebuffer');
    }
    endOfStream(error) {
      hm(this, $$open).call(this, 'endOfStream');
      this[$$state] = 'ended';
      queueEvent(this, 'sourceended');
      const el = this[$$el];
      if (error === 'network' || error === 'decode') {
        const st = mediaState(el);
        const err = Object.create(MediaError.prototype);
        Object.defineProperties(err, { [$$code]: { value: error === 'network' ? 2 : 3 }, [$$msg]: { value: 'MEDIA_ELEMENT_ERROR: ' + error } });
        st.error = err;
        queueEvent(el, 'error');
        return;
      }
      // The duration becomes the end of what is buffered (§3.6.4).
      let end = 0;
      for (const b of this[$$buffers][$$list]) { const r = flatRanges(H('mseRanges', nid(el), b[$$id])); if (r.length) end = Math.max(end, r[r.length - 1][1]); }
      this[$$duration] = end;
      H('mseState', nid(el), end, true);
      watchMedia(el);
    }
    setLiveSeekableRange() {}
    clearLiveSeekableRange() {}
  }
  for (const C of [MediaSource, SourceBuffer, SourceBufferList]) Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
  // Media Capabilities (W3C): what decodes, and smoothly. The players'
  // formats as `isTypeSupported` names them; VideoToolbox decodes them in
  // hardware, so all are smooth and power efficient.
  class MediaCapabilities {
    decodingInfo(config) {
      if (!config || typeof config !== 'object' || !['file', 'media-source', 'webrtc'].includes(config.type) || (!config.video && !config.audio)) {
        return Promise.reject(new TypeError("Failed to execute 'decodingInfo' on 'MediaCapabilities': The provided value is not a valid MediaDecodingConfiguration."));
      }
      const v = config.video, a = config.audio;
      const ok = (!v || sourceType(`${v.contentType}; width=${v.width}; height=${v.height}; framerate=${v.framerate}`) !== null)
        && (!a || sourceType(String(a.contentType)) !== null)
        && config.type !== 'webrtc';
      if (mediaLog) H('log', 'info', `[media] decodingInfo(${JSON.stringify(config)}) = ${ok}`);
      return Promise.resolve({ supported: ok, smooth: ok, powerEfficient: ok, configuration: config });
    }
    encodingInfo() { return Promise.resolve({ supported: false, smooth: false, powerEfficient: false }); }
  }
  Object.defineProperty(MediaCapabilities.prototype, Symbol.toStringTag, { value: 'MediaCapabilities', configurable: true });
  Object.defineProperty(navigator, 'mediaCapabilities', { value: new MediaCapabilities(), configurable: true, enumerable: true });
  // Attaches a MediaSource to a media element (§2.4.1): the element gets
  // a player fed by the source's buffers, and the source opens.
  function attachSource(el, ms, autoplay) {
    const st = mediaState(el);
    if (ms[$$state] !== 'closed') return;
    // play() during the load (YouTube calls it before the source opens)
    // starts the player as soon as it has data.
    if (!H('mseOpen', nid(el), autoplay || !st.paused)) return;
    st.attached = true;
    st.source = ms;
    st.deferred = false;
    ms[$$el] = el;
    ms[$$state] = 'open';
    ms[$$duration] = NaN;
    H('mediaVolume', nid(el), st.volume, st.muted);
    queueEvent(ms, 'sourceopen');
    watchMedia(el);
  }
  // Detaching (§2.4.2): the source closes and loses its buffers.
  function detachSource(el) {
    const st = mediaState(el);
    const ms = st.source;
    st.source = null;
    if (!ms) return;
    ms[$$state] = 'closed';
    ms[$$duration] = NaN;
    for (const b of ms[$$buffers][$$list].splice(0)) { b[$$source] = null; b[$$updating] = false; }
    ms[$$active][$$list].splice(0);
    ms[$$el] = null;
    queueEvent(ms, 'sourceclose');
  }

  class ErrorEvent extends Event {
    constructor(type, init) {
      super(...arguments);
      const st = initFields(this, init, { message: '', filename: '', lineno: 0, colno: 0, error: null });
      st.message = String(st.message);
      st.filename = String(st.filename);
      st.lineno = st.lineno >>> 0;
      st.colno = st.colno >>> 0;
    }
  }
  readonly(ErrorEvent, ['message', 'filename', 'lineno', 'colno', 'error']);
  idl(ErrorEvent);

  // ---- dedicated workers (HTML §10.2) ------------------------------------------
  // Each worker runs in a script context of its own, on its own thread;
  // messages to and from it go through the host's mail registry.
  const workers = new Map(); // context id -> Worker
  function workerMessage(id, json) {
    const w = workers.get(id);
    if (!w || realmClosed) return;
    let m;
    try { m = decodeMessage(json); } catch (e) { return; }
    ET.dispatchEvent.call(w, trustedMessageEvent('message', { data: m.data, ports: m.ports }));
  }
  function workerError(id, msg) {
    const w = workers.get(id);
    if (w && !realmClosed) ET.dispatchEvent.call(w, new ErrorEvent('error', { message: msg, cancelable: true }));
  }
  // The text behind a blob: or data: URL, or null to fetch the URL.
  function scriptText(u) {
    if (u.protocol === 'blob:') {
      const b = blobUrls.get(u.href);
      return b ? new TextDecoder().decode(b[$$bytes]) : '';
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
      if (source === null && u.origin !== docOrigin()) {
        throw domError('SecurityError', `Failed to construct 'Worker': Script at '${u.href}' cannot be accessed from origin '${docOrigin()}'.`);
      }
      this.onmessage = null;
      this.onmessageerror = null;
      this.onerror = null;
      const name = options && typeof options === 'object' && options.name !== undefined ? String(options.name) : '';
      const type = options && typeof options === 'object' && options.type !== undefined ? String(options.type) : 'classic';
      if (type !== 'classic' && type !== 'module') {
        throw new TypeError(`Failed to construct 'Worker': Failed to read the 'type' property from 'WorkerOptions': The provided value '${type}' is not a valid enum value of type WorkerType.`);
      }
      this[$$ctx] = H('workerStart', u.href, source, name, type === 'module');
      if (this[$$ctx] !== null) {
        const id = this[$$ctx];
        workers.set(id, this);
        // The page gets its frames' workers' mail too (ADR-0070): it is
        // for the window that made the worker.
        if (joined) {
          if (!world.frameWorkers) world.frameWorkers = new Map();
          world.frameWorkers.set(id, { message: (json) => workerMessage(id, json), error: (msg) => workerError(id, msg) });
        }
      }
    }
    postMessage(data, transfer) {
      const msg = encodeMessage(data, transfer);
      if (this[$$ctx] !== null) H('workerPost', this[$$ctx], msg);
    }
    terminate() {
      if (this[$$ctx] === null) return;
      H('workerTerminate', this[$$ctx]);
      workers.delete(this[$$ctx]);
      if (world && world.frameWorkers) world.frameWorkers.delete(this[$$ctx]);
      this[$$ctx] = null;
    }
  }
  // ---- WebSocket (WebSockets Standard) and EventSource (HTML §9.2) ------------
  // A socket's connection runs on a host thread (websocket.rs, ADR-0064);
  // its events are collected every NET_POLL_MS, as a streamed fetch body's
  // bytes are. EventSource is a streamed fetch() read as text/event-stream.
  const CloseEvent = simpleEvent('CloseEvent', Event, () => ({ wasClean: false, code: 0, reason: '' }));
  const utf8Length = (str) => new TextEncoder().encode(str).length;
  const wellFormed = (str) => (typeof str.toWellFormed === 'function' ? str.toWellFormed() : str);
  // Hosts a page served over HTTPS may still reach with ws: (Mixed
  // Content §3.3, "potentially trustworthy" URLs).
  const trustworthyHost = (h) => h === 'localhost' || h.endsWith('.localhost') || /^127\.\d+\.\d+\.\d+$/.test(h) || h === '[::1]';
  const isToken = (t) => /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(t);
  const wsStates = new WeakMap();
  function wsState(ws) {
    const st = wsStates.get(ws);
    if (!st) throw new TypeError('Illegal invocation');
    return st;
  }
  // Fires the error (if the connection failed) and close events once.
  function wsClosed(ws, st, code, reason, clean, failed) {
    if (st.readyState === 3) return;
    st.readyState = 3;
    if (failed) firePlatformEvent(ws, 'error');
    ws.dispatchEvent(new CloseEvent('close', { wasClean: clean, code, reason }));
  }
  function wsPoll(ws, st) {
    if (st.readyState === 3) return;
    // close() while connecting fails the connection at once.
    if (st.aborted) { wsClosed(ws, st, 1006, '', false, true); return; }
    const events = st.id === null ? [['close', 1006, '', false, true]] : H('wsPoll', st.id) || [['close', 1006, '', false, true]];
    for (const ev of events) {
      if (st.readyState === 3) break;
      switch (ev[0]) {
        case 'open':
          if (st.aborted) break;
          st.readyState = 1;
          st.protocol = ev[1];
          st.extensions = ev[2];
          firePlatformEvent(ws, 'open');
          break;
        case 'text':
        case 'binary': {
          if (st.readyState !== 1) break;
          let data = ev[1];
          if (ev[0] === 'binary') {
            const bytes = bytesOfBin(ev[1]);
            data = st.binaryType === 'arraybuffer' ? bytes.buffer : new Blob([bytes]);
          }
          ws.dispatchEvent(trustedMessageEvent('message', { data, origin: st.origin }));
          break;
        }
        case 'sent':
          st.buffered = Math.max(0, st.buffered - ev[1]);
          break;
        case 'close':
          if (st.aborted) wsClosed(ws, st, 1006, '', false, true);
          else wsClosed(ws, st, ev[1], ev[2], ev[3], ev[4]);
          break;
        default:
      }
    }
    if (st.readyState !== 3) addTimer(() => wsPoll(ws, st), NET_POLL_MS, [], false);
  }
  class WebSocket extends EventTarget {
    constructor(url, protocols = undefined) {
      super();
      const what = "Failed to construct 'WebSocket': ";
      if (arguments.length < 1) throw new TypeError(what + '1 argument required, but only 0 present.');
      let u;
      try { u = new URL(String(url), location.href); } catch (e) {
        throw domError('SyntaxError', `${what}The URL '${url}' is invalid.`);
      }
      if (u.protocol === 'http:') u.protocol = 'ws:';
      else if (u.protocol === 'https:') u.protocol = 'wss:';
      if (u.protocol !== 'ws:' && u.protocol !== 'wss:') {
        throw domError('SyntaxError', `${what}The URL's scheme must be either 'http', 'https', 'ws', or 'wss'. '${u.protocol.slice(0, -1)}' is not allowed.`);
      }
      if (u.hash || u.href.endsWith('#')) {
        throw domError('SyntaxError', `${what}The URL contains a fragment identifier ('${u.hash.slice(1)}'). Fragment identifiers are not allowed in WebSocket URLs.`);
      }
      let list = [];
      if (protocols !== undefined) {
        if (typeof protocols === 'object' && protocols !== null && typeof protocols[Symbol.iterator] === 'function') list = [...protocols].map(String);
        else list = [String(protocols)];
      }
      for (let i = 0; i < list.length; i++) {
        if (!isToken(list[i])) throw domError('SyntaxError', `${what}The subprotocol '${list[i]}' is invalid.`);
        if (list.indexOf(list[i]) !== i) throw domError('SyntaxError', `${what}The subprotocol '${list[i]}' is duplicated.`);
      }
      if (location.protocol === 'https:' && u.protocol === 'ws:' && !trustworthyHost(u.hostname)) {
        throw domError('SecurityError', `${what}An insecure WebSocket connection may not be initiated from a page loaded over HTTPS.`);
      }
      const st = { url: u.href, origin: u.origin, readyState: 0, protocol: '', extensions: '', binaryType: 'blob', buffered: 0, aborted: false, id: null, handlers: {} };
      wsStates.set(this, st);
      st.id = H('wsOpen', u.href, list);
      addTimer(() => wsPoll(this, st), 0, [], false);
    }
    get url() { return wsState(this).url; }
    get readyState() { return wsState(this).readyState; }
    get bufferedAmount() { return wsState(this).buffered; }
    get extensions() { return wsState(this).extensions; }
    get protocol() { return wsState(this).protocol; }
    get binaryType() { return wsState(this).binaryType; }
    set binaryType(v) {
      const st = wsState(this);
      v = String(v);
      if (v === 'blob' || v === 'arraybuffer') st.binaryType = v;
    }
    send(data) {
      const st = wsState(this);
      if (arguments.length < 1) throw new TypeError("Failed to execute 'send' on 'WebSocket': 1 argument required, but only 0 present.");
      if (st.readyState === 0) throw domError('InvalidStateError', "Failed to execute 'send' on 'WebSocket': Still in CONNECTING state.");
      let payload, binary = true, n;
      if (data instanceof ArrayBuffer) payload = binOf(new Uint8Array(data)).str;
      else if (ArrayBuffer.isView(data)) payload = binOf(new Uint8Array(data.buffer, data.byteOffset, data.byteLength)).str;
      else if (data instanceof Blob) payload = binOf(data[$$bytes]).str;
      else { payload = wellFormed(String(data)); binary = false; }
      n = binary ? payload.length : utf8Length(payload);
      st.buffered += n;
      if (st.readyState !== 1) return;
      H('wsSend', st.id, payload, binary);
    }
    close(code, reason) {
      const st = wsState(this);
      const what = "Failed to execute 'close' on 'WebSocket': ";
      if (code !== undefined) {
        code = Number(code);
        code = Number.isNaN(code) ? 0 : Math.min(65535, Math.max(0, Math.round(code)));
        if (code !== 1000 && (code < 3000 || code > 4999)) {
          throw domError('InvalidAccessError', `${what}The close code must be either 1000, or between 3000 and 4999. ${code} is neither.`);
        }
      }
      if (reason !== undefined) {
        reason = wellFormed(String(reason));
        if (utf8Length(reason) > 123) throw domError('SyntaxError', `${what}The close reason must not be greater than 123 UTF-8 bytes.`);
      }
      if (st.readyState >= 2) return;
      if (st.readyState === 0) st.aborted = true;
      st.readyState = 2;
      if (st.id !== null) H('wsClose', st.id, code === undefined ? null : code, code === undefined ? '' : reason || '');
    }
  }
  for (const [k, v] of Object.entries({ CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 })) {
    for (const o of [WebSocket, WebSocket.prototype]) Object.defineProperty(o, k, { value: v, enumerable: true });
  }
  // Event handler IDL attributes, on the prototype as Chrome has them.
  function handlerAttributes(C, names, stateOf) {
    for (const n of names) {
      Object.defineProperty(C.prototype, 'on' + n, {
        get() { return stateOf(this).handlers[n] || null; },
        // HTML §8.1.8.1: a handler takes its place among the listeners
        // when it is set, and leaves it when cleared.
        set(f) {
          const h = typeof f === 'function' || (typeof f === 'object' && f !== null) ? f : null;
          stateOf(this).handlers[n] = h;
          if (h) registerHandler(this, n, false);
          else if (listenersOf(this) && listenersOf(this)[n]) listenersOf(this)[n] = listenersOf(this)[n].filter((x) => !x.handler);
        },
        enumerable: true, configurable: true,
      });
    }
  }
  handlerAttributes(WebSocket, ['open', 'error', 'close', 'message'], wsState);
  {
    const fontSetHandlers = new WeakMap();
    handlerAttributes(FontFaceSet, ['loading', 'loadingdone', 'loadingerror'], (o) => fontSetHandlers.get(o) || (fontSetHandlers.set(o, { handlers: {} }), fontSetHandlers.get(o)));
  }
  idl(WebSocket);

  const esStates = new WeakMap();
  function esState(es) {
    const st = esStates.get(es);
    if (!st) throw new TypeError('Illegal invocation');
    return st;
  }
  // HTML §9.2.3 "reestablish the connection".
  function esReconnect(es, st) {
    if (st.readyState === 2) return;
    st.readyState = 0;
    firePlatformEvent(es, 'error');
    addTimer(() => { if (st.readyState === 0) esConnect(es, st); }, st.retry, [], false);
  }
  // HTML §9.2.3 "fail the connection".
  function esFail(es, st) {
    if (st.readyState === 2) return;
    st.readyState = 2;
    firePlatformEvent(es, 'error');
  }
  function esConnect(es, st) {
    const ctrl = new AbortController();
    st.ctrl = ctrl;
    const headers = { Accept: 'text/event-stream', 'Cache-Control': 'no-cache' };
    if (st.lastEventId) headers['Last-Event-ID'] = st.lastEventId;
    fetch(st.url, { headers, credentials: st.withCredentials ? 'include' : 'same-origin', cache: 'no-store', signal: ctrl.signal }).then((resp) => {
      if (st.readyState === 2) return;
      const type = (resp.headers.get('content-type') || '').split(';')[0].trim().toLowerCase();
      if (resp.status !== 200 || type !== 'text/event-stream') { esFail(es, st); return; }
      st.readyState = 1;
      firePlatformEvent(es, 'open');
      const reader = resp.body.getReader();
      const decoder = new TextDecoder();
      let buf = '', first = true, data = '', type_ = '', idBuf = st.lastEventId;
      const line = (l) => {
        if (l === '') {
          st.lastEventId = idBuf;
          if (data === '') { type_ = ''; return; }
          if (data.endsWith('\n')) data = data.slice(0, -1);
          const e = trustedMessageEvent(type_ || 'message', { data, origin: st.origin, lastEventId: st.lastEventId });
          data = '';
          type_ = '';
          if (st.readyState !== 2) es.dispatchEvent(e);
          return;
        }
        if (l[0] === ':') return;
        const c = l.indexOf(':');
        const field = c < 0 ? l : l.slice(0, c);
        let value = c < 0 ? '' : l.slice(c + 1);
        if (value[0] === ' ') value = value.slice(1);
        if (field === 'event') type_ = value;
        else if (field === 'data') data += value + '\n';
        else if (field === 'id') { if (!value.includes('\0')) idBuf = value; }
        else if (field === 'retry') { if (/^\d+$/.test(value)) st.retry = parseInt(value, 10); }
      };
      const pump = () => reader.read().then(({ value, done }) => {
        if (st.readyState === 2) return;
        if (done) { esReconnect(es, st); return; }
        let text = decoder.decode(value, { stream: true });
        if (first && text) { if (text[0] === '﻿') text = text.slice(1); first = false; }
        buf += text;
        for (;;) {
          const m = /\r\n|\r|\n/.exec(buf);
          // A trailing CR may begin a CRLF still to come.
          if (!m || (m[0] === '\r' && m.index === buf.length - 1)) break;
          line(buf.slice(0, m.index));
          buf = buf.slice(m.index + m[0].length);
          if (st.readyState === 2) return;
        }
        return pump();
      }, () => { if (st.readyState !== 2) esReconnect(es, st); });
      return pump();
    }, () => { if (st.readyState !== 2) esReconnect(es, st); });
  }
  class EventSource extends EventTarget {
    constructor(url, init = undefined) {
      super();
      if (arguments.length < 1) throw new TypeError("Failed to construct 'EventSource': 1 argument required, but only 0 present.");
      let u;
      try { u = new URL(String(url), location.href); } catch (e) {
        throw domError('SyntaxError', `Failed to construct 'EventSource': Cannot open an EventSource to '${url}'. The URL is invalid.`);
      }
      const st = { url: u.href, origin: u.origin, readyState: 0, withCredentials: !!(init && init.withCredentials), lastEventId: '', retry: 3000, ctrl: null, handlers: {} };
      esStates.set(this, st);
      esConnect(this, st);
    }
    get url() { return esState(this).url; }
    get withCredentials() { return esState(this).withCredentials; }
    get readyState() { return esState(this).readyState; }
    close() {
      const st = esState(this);
      st.readyState = 2;
      if (st.ctrl) st.ctrl.abort();
    }
  }
  for (const [k, v] of Object.entries({ CONNECTING: 0, OPEN: 1, CLOSED: 2 })) {
    for (const o of [EventSource, EventSource.prototype]) Object.defineProperty(o, k, { value: v, enumerable: true });
  }
  handlerAttributes(EventSource, ['open', 'message', 'error'], esState);
  idl(EventSource);

  const isWorker = H('isWorker');
  let workerClosed = false;

  // ---- Web Crypto (WebCrypto §10, §14) -----------------------------------------
  // Crypto and SubtleCrypto as interfaces; digests, HMAC and AES-GCM run in
  // the host (crypto.rs). Key material stays in a WeakMap, out of reach.
  const NEW_CRYPTO = Symbol('crypto');
  const illegalCtor = () => new TypeError('Illegal constructor');
  // A BufferSource's bytes as a binary string; TypeError otherwise.
  function bufferBytes(b, what) {
    let v;
    if (b instanceof ArrayBuffer) v = new Uint8Array(b);
    else if (ArrayBuffer.isView(b)) v = new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
    else throw new TypeError(`Failed to execute '${what}' on 'SubtleCrypto': The provided value is not of type '(ArrayBuffer or ArrayBufferView)'.`);
    let out = '';
    for (let i = 0; i < v.length; i += 8192) out += String.fromCharCode.apply(null, v.subarray(i, i + 8192));
    return out;
  }
  const toBuffer = (str) => {
    const b = new Uint8Array(str.length);
    for (let i = 0; i < str.length; i++) b[i] = str.charCodeAt(i);
    return b.buffer;
  };
  const b64url = (str) => btoa(str).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  const unb64url = (t) => atob(String(t).replace(/-/g, '+').replace(/_/g, '/'));
  const HASHES = ['SHA-1', 'SHA-256', 'SHA-384', 'SHA-512'];
  const AES = ['AES-GCM', 'AES-CBC', 'AES-CTR'];
  // Algorithms Chrome knows; those not implemented here reject with NotSupportedError.
  const KNOWN = ['RSASSA-PKCS1-v1_5', 'RSA-PSS', 'RSA-OAEP', 'ECDSA', 'ECDH', 'Ed25519', 'X25519', 'AES-CTR', 'AES-CBC', 'AES-GCM', 'AES-KW',
    'HMAC', 'SHA-1', 'SHA-256', 'SHA-384', 'SHA-512', 'HKDF', 'PBKDF2'];
  const USAGES = ['encrypt', 'decrypt', 'sign', 'verify', 'deriveKey', 'deriveBits', 'wrapKey', 'unwrapKey'];
  // WebCrypto §18.4 "normalize an algorithm": a name (string or {name}),
  // matched case-insensitively.
  function algorithm(a, what) {
    const o = typeof a === 'string' ? { name: a } : a;
    if (o === null || typeof o !== 'object' || o.name === undefined) {
      throw new TypeError(`Failed to execute '${what}' on 'SubtleCrypto': Algorithm: name: Missing or not a string`);
    }
    const name = KNOWN.find((k) => k.toLowerCase() === String(o.name).toLowerCase());
    if (!name) throw domError('NotSupportedError', `Failed to execute '${what}' on 'SubtleCrypto': Algorithm: Unrecognized name`);
    return Object.assign({}, o, { name });
  }
  function hashOf(h, what) {
    if (h === undefined) throw new TypeError(`Failed to execute '${what}' on 'SubtleCrypto': HmacImportParams: hash: Missing or not an AlgorithmIdentifier`);
    const n = algorithm(h, what).name;
    if (!HASHES.includes(n)) throw domError('NotSupportedError', `Failed to execute '${what}' on 'SubtleCrypto': HmacImportParams: hash: Must be a SHA algorithm`);
    return n;
  }
  const notSupported = (what) => domError('NotSupportedError', `Failed to execute '${what}' on 'SubtleCrypto': Unsupported operation`);
  const keys = new WeakMap(); // CryptoKey -> {raw, type, extractable, algorithm, usages}
  class CryptoKey {
    constructor(t, k) {
      if (t !== NEW_CRYPTO) throw illegalCtor();
      keys.set(this, k);
    }
    get type() { return keyOf(this).type; }
    get extractable() { return keyOf(this).extractable; }
    get algorithm() { return keyOf(this).algorithm; }
    get usages() { return keyOf(this).usages; }
  }
  function keyOf(k) {
    const v = keys.get(k);
    if (!v) throw new TypeError('Illegal invocation');
    return v;
  }
  function checkUsages(usages, allowed, what) {
    const u = [...usages].map(String);
    for (const x of u) {
      if (!allowed.includes(x)) throw domError('SyntaxError', `Failed to execute '${what}' on 'SubtleCrypto': Cannot create a key using the specified key usages.`);
    }
    if (!u.length) throw domError('SyntaxError', `Failed to execute '${what}' on 'SubtleCrypto': Usages cannot be empty when creating a key.`);
    return Object.freeze ? USAGES.filter((x) => u.includes(x)) : u;
  }
  const KDF = ['PBKDF2', 'HKDF'];
  function makeKey(raw, alg, extractable, usages) {
    if (KDF.includes(alg.name)) return new CryptoKey(NEW_CRYPTO, { raw, type: 'secret', extractable: false, algorithm: { name: alg.name }, usages });
    const algo = alg.name === 'HMAC' ? { name: 'HMAC', hash: { name: alg.hash }, length: raw.length * 8 } : { name: alg.name, length: raw.length * 8 };
    if (alg.name === 'HMAC' && alg.length !== undefined) algo.length = alg.length;
    return new CryptoKey(NEW_CRYPTO, { raw, type: 'secret', extractable: !!extractable, algorithm: algo, usages });
  }
  // A key used for `op` (sign, encrypt, …) with algorithm `name`.
  function useKey(key, name, op, what) {
    const k = keys.get(key);
    if (!k) throw new TypeError(`Failed to execute '${what}' on 'SubtleCrypto': parameter 2 is not of type 'CryptoKey'.`);
    if (k.algorithm.name !== name) throw domError('InvalidAccessError', `Failed to execute '${what}' on 'SubtleCrypto': key.algorithm does not match that of operation`);
    if (!k.usages.includes(op)) throw domError('InvalidAccessError', `Failed to execute '${what}' on 'SubtleCrypto': key.usages does not permit this operation`);
    return k;
  }
  const hostResult = (r, what) => {
    if (r === null) throw domError('OperationError', `Failed to execute '${what}' on 'SubtleCrypto'.`);
    return r;
  };
  // AES-GCM parameters: a 96-bit IV and 128-bit tags only (ring's limits).
  function gcmParams(alg, what) {
    if (alg.iv === undefined) throw new TypeError(`Failed to execute '${what}' on 'SubtleCrypto': AesGcmParams: iv: Missing required property`);
    const iv = bufferBytes(alg.iv, what);
    const tag = alg.tagLength === undefined ? 128 : Number(alg.tagLength);
    if (iv.length !== 12 || tag !== 128) throw notSupported(what);
    return { iv, aad: alg.additionalData === undefined ? '' : bufferBytes(alg.additionalData, what) };
  }
  const job = (f) => new Promise((resolve) => resolve(f()));
  // The bytes PBKDF2 or HKDF derives from `key` (a binary string), for
  // deriveBits and deriveKey: `length` in bits, a multiple of 8.
  function derive(a, key, length, op, what) {
    if (!KDF.includes(a.name)) {
      if (KNOWN.includes(a.name) && !['ECDH', 'X25519'].includes(a.name)) throw domError('NotSupportedError', `Failed to execute '${what}' on 'SubtleCrypto': Algorithm: Unrecognized name`);
      throw notSupported(what);
    }
    const dict = a.name === 'PBKDF2' ? 'Pbkdf2Params' : 'HkdfParams';
    const need = a.name === 'PBKDF2' ? ['hash', 'iterations', 'salt'] : ['hash', 'info', 'salt'];
    for (const m of need) {
      if (a[m] === undefined) throw new TypeError(`Failed to execute '${what}' on 'SubtleCrypto': ${dict}: ${m}: Missing required property`);
    }
    const hash = algorithm(a.hash, what).name;
    if (!HASHES.includes(hash)) throw domError('NotSupportedError', `Failed to execute '${what}' on 'SubtleCrypto': ${dict}: hash: Must be a SHA algorithm`);
    const salt = bufferBytes(a.salt, what);
    const k = useKey(key, a.name, op, what);
    if (length === null) throw domError('OperationError', `Failed to execute '${what}' on 'SubtleCrypto': Length not specified`);
    const bits = Number(length) >>> 0;
    if (bits % 8) throw domError('OperationError', `Failed to execute '${what}' on 'SubtleCrypto': Length must be a multiple of 8 bits`);
    if (a.name === 'PBKDF2') {
      const iterations = Number(a.iterations) >>> 0;
      if (!iterations) throw domError('OperationError', `Failed to execute '${what}' on 'SubtleCrypto': PBKDF2 requires iterations > 0`);
      if (!bits) throw domError('OperationError', `Failed to execute '${what}' on 'SubtleCrypto': Length must not be zero`);
      return hostResult(H('cryptoPbkdf2', hash, k.raw, salt, iterations, bits / 8), what);
    }
    return hostResult(H('cryptoHkdf', hash, k.raw, salt, bufferBytes(a.info, what), bits / 8), what);
  }
  class SubtleCrypto {
    constructor(t) { if (t !== NEW_CRYPTO) throw illegalCtor(); }
    digest(alg, data) {
      return job(() => {
        if (arguments.length < 2) throw new TypeError(`Failed to execute 'digest' on 'SubtleCrypto': 2 arguments required, but only ${arguments.length} present.`);
        const a = algorithm(alg, 'digest');
        const bytes = bufferBytes(data, 'digest');
        if (!HASHES.includes(a.name)) throw notSupported('digest');
        return toBuffer(hostResult(H('cryptoDigest', a.name, bytes), 'digest'));
      });
    }
    importKey(format, keyData, alg, extractable, usages) {
      return job(() => {
        const a = algorithm(alg, 'importKey');
        format = String(format);
        // PBKDF2 and HKDF (WebCrypto §29.4, §30.4): raw secrets that only
        // derive, never extractable.
        if (KDF.includes(a.name)) {
          if (format !== 'raw') throw notSupported('importKey');
          const raw = bufferBytes(keyData, 'importKey');
          const u = checkUsages(usages, ['deriveKey', 'deriveBits'], 'importKey');
          if (extractable) throw domError('SyntaxError', `Failed to execute 'importKey' on 'SubtleCrypto': Import of ${a.name} keys must not be extractable.`);
          return makeKey(raw, a, false, u);
        }
        if (a.name === 'HMAC' || AES.includes(a.name)) {
          if (a.name === 'HMAC') a.hash = hashOf(a.hash, 'importKey');
          let raw;
          if (format === 'raw') raw = bufferBytes(keyData, 'importKey');
          else if (format === 'jwk') {
            if (!keyData || keyData.kty !== 'oct' || typeof keyData.k !== 'string') throw domError('DataError', "Failed to execute 'importKey' on 'SubtleCrypto': The JWK \"kty\" member was not \"oct\"");
            raw = unb64url(keyData.k);
          } else throw notSupported('importKey');
          const u = checkUsages(usages, a.name === 'HMAC' ? ['sign', 'verify'] : ['encrypt', 'decrypt', 'wrapKey', 'unwrapKey'], 'importKey');
          if (a.name === 'HMAC') {
            if (!raw.length) throw domError('DataError', "Failed to execute 'importKey' on 'SubtleCrypto': HMAC key data must not be empty");
            if (a.length !== undefined && (a.length > raw.length * 8 || a.length <= (raw.length - 1) * 8)) {
              throw domError('DataError', "Failed to execute 'importKey' on 'SubtleCrypto': The optional HMAC key length must be shorter than the key data, and by less than 8 bits.");
            }
          } else if (raw.length === 24) {
            throw domError('OperationError', "Failed to execute 'importKey' on 'SubtleCrypto': 192-bit AES keys are not supported");
          } else if (raw.length !== 16 && raw.length !== 32) {
            throw domError('DataError', "Failed to execute 'importKey' on 'SubtleCrypto': AES key data must be 128 or 256 bits");
          }
          return makeKey(raw, a, extractable, u);
        }
        // Asymmetric algorithms: their required members are checked as
        // Chrome does, then they are not supported here.
        if (/^RSA/.test(a.name) && a.hash === undefined) throw new TypeError("Failed to execute 'importKey' on 'SubtleCrypto': RsaHashedImportParams: hash: Missing or not an AlgorithmIdentifier");
        if (/^EC/.test(a.name) && a.namedCurve === undefined) throw new TypeError("Failed to execute 'importKey' on 'SubtleCrypto': EcKeyImportParams: namedCurve: Missing or not a string");
        throw domError('NotSupportedError', `Failed to execute 'importKey' on 'SubtleCrypto': ${a.name} keys (format ${format}${a.namedCurve ? ', curve ' + a.namedCurve : ''}${a.hash ? ', hash ' + (a.hash.name || a.hash) : ''}) are not supported by Chrominos yet`);
      });
    }
    exportKey(format, key) {
      return job(() => {
        const k = keys.get(key);
        if (!k) throw new TypeError("Failed to execute 'exportKey' on 'SubtleCrypto': parameter 2 is not of type 'CryptoKey'.");
        // PBKDF2 and HKDF keys have no export format (Chrome checks before extractability).
        if (KDF.includes(k.algorithm.name)) throw notSupported('exportKey');
        if (!k.extractable) throw domError('InvalidAccessError', "Failed to execute 'exportKey' on 'SubtleCrypto': key is not extractable");
        if (format === 'raw') return toBuffer(k.raw);
        if (format === 'jwk') {
          const alg = k.algorithm.name === 'HMAC' ? 'HS' + k.algorithm.hash.name.slice(4) : `A${k.raw.length * 8}${k.algorithm.name.slice(4)}`;
          return { alg, ext: k.extractable, k: b64url(k.raw), key_ops: k.usages.slice(), kty: 'oct' };
        }
        throw notSupported('exportKey');
      });
    }
    generateKey(alg, extractable, usages) {
      return job(() => {
        const a = algorithm(alg, 'generateKey');
        if (a.name === 'HMAC') {
          a.hash = hashOf(a.hash, 'generateKey');
          const bits = a.length !== undefined ? Number(a.length) : (a.hash === 'SHA-384' || a.hash === 'SHA-512' ? 1024 : 512);
          if (!bits) throw domError('OperationError', "Failed to execute 'generateKey' on 'SubtleCrypto': HMAC key length must not be zero");
          const u = checkUsages(usages, ['sign', 'verify'], 'generateKey');
          return makeKey(randomString(Math.ceil(bits / 8)), Object.assign(a, { length: bits }), extractable, u);
        }
        if (AES.includes(a.name)) {
          const bits = Number(a.length);
          if (bits !== 128 && bits !== 256) throw domError('OperationError', "Failed to execute 'generateKey' on 'SubtleCrypto': AES key length must be 128 or 256 bits");
          const u = checkUsages(usages, ['encrypt', 'decrypt', 'wrapKey', 'unwrapKey'], 'generateKey');
          return makeKey(randomString(bits / 8), a, extractable, u);
        }
        throw notSupported('generateKey');
      });
    }
    sign(alg, key, data) {
      return job(() => {
        const a = algorithm(alg, 'sign');
        const bytes = bufferBytes(data, 'sign');
        const k = useKey(key, a.name, 'sign', 'sign');
        if (a.name !== 'HMAC') throw notSupported('sign');
        return toBuffer(hostResult(H('cryptoHmac', k.algorithm.hash.name, k.raw, bytes), 'sign'));
      });
    }
    verify(alg, key, signature, data) {
      return job(() => {
        const a = algorithm(alg, 'verify');
        const sig = bufferBytes(signature, 'verify');
        const bytes = bufferBytes(data, 'verify');
        const k = useKey(key, a.name, 'verify', 'verify');
        if (a.name !== 'HMAC') throw notSupported('verify');
        const mac = hostResult(H('cryptoHmac', k.algorithm.hash.name, k.raw, bytes), 'verify');
        // Constant time in the length of the MAC.
        let diff = mac.length ^ sig.length;
        for (let i = 0; i < mac.length; i++) diff |= mac.charCodeAt(i) ^ (sig.charCodeAt(i) || 0);
        return diff === 0;
      });
    }
    encrypt(alg, key, data) { return cipher(true, 'encrypt', alg, key, data); }
    decrypt(alg, key, data) { return cipher(false, 'decrypt', alg, key, data); }
    deriveBits(alg, key, length) {
      return job(() => {
        if (arguments.length < 2) throw new TypeError(`Failed to execute 'deriveBits' on 'SubtleCrypto': 2 arguments required, but only ${arguments.length} present.`);
        return toBuffer(derive(algorithm(alg, 'deriveBits'), key, length === undefined ? null : length, 'deriveBits', 'deriveBits'));
      });
    }
    // deriveKey (WebCrypto §14.3.7): as many bits as the derived key's
    // algorithm needs, imported as that key.
    deriveKey(alg, key, derivedType, extractable, usages) {
      return job(() => {
        if (arguments.length < 5) throw new TypeError(`Failed to execute 'deriveKey' on 'SubtleCrypto': 5 arguments required, but only ${arguments.length} present.`);
        const a = algorithm(alg, 'deriveKey');
        const d = algorithm(derivedType, 'deriveKey');
        let bits;
        if (AES.includes(d.name)) {
          bits = Number(d.length);
          if (bits !== 128 && bits !== 192 && bits !== 256) throw domError('OperationError', "Failed to execute 'deriveKey' on 'SubtleCrypto': AES key length must be 128 or 256 bits");
        } else if (d.name === 'HMAC') {
          const h = hashOf(d.hash, 'deriveKey');
          bits = d.length !== undefined ? Number(d.length) : (h === 'SHA-384' || h === 'SHA-512' ? 1024 : 512);
          if (!bits) throw domError('OperationError', "Failed to execute 'deriveKey' on 'SubtleCrypto': HMAC key length must not be zero");
        } else if (KDF.includes(d.name)) {
          throw domError('OperationError', "Failed to execute 'deriveKey' on 'SubtleCrypto': Cannot derive a key of this type");
        } else throw notSupported('deriveKey');
        const raw = derive(a, key, Math.ceil(bits / 8) * 8, 'deriveKey', 'deriveKey');
        return this.importKey('raw', toBuffer(raw), derivedType, extractable, usages);
      });
    }
    wrapKey() { return job(() => { throw notSupported('wrapKey'); }); }
    unwrapKey() { return job(() => { throw notSupported('unwrapKey'); }); }
    encapsulateKey() { return job(() => { throw notSupported('encapsulateKey'); }); }
    encapsulateBits() { return job(() => { throw notSupported('encapsulateBits'); }); }
    decapsulateKey() { return job(() => { throw notSupported('decapsulateKey'); }); }
    decapsulateBits() { return job(() => { throw notSupported('decapsulateBits'); }); }
    getPublicKey() { return job(() => { throw notSupported('getPublicKey'); }); }
  }
  // A BufferSource member `name` of `a` that must be `size` bytes.
  function sizedParam(a, name, size, dict, what) {
    if (a[name] === undefined) throw new TypeError(`Failed to execute '${what}' on 'SubtleCrypto': ${dict}: ${name}: Missing required property`);
    const v = bufferBytes(a[name], what);
    if (v.length !== size) throw domError('OperationError', `Failed to execute '${what}' on 'SubtleCrypto': The ${name} must be ${size} bytes`);
    return v;
  }
  // encrypt/decrypt: AES-GCM, AES-CBC and AES-CTR.
  function cipher(encrypt, what, alg, key, data) {
    return job(() => {
      const a = algorithm(alg, what);
      const bytes = bufferBytes(data, what);
      if (!AES.includes(a.name)) {
        useKey(key, a.name, what, what);
        throw notSupported(what);
      }
      let op;
      if (a.name === 'AES-GCM') {
        const p = gcmParams(a, what);
        op = (k) => H('cryptoAesGcm', encrypt, k.raw, p.iv, bytes, p.aad);
      } else if (a.name === 'AES-CBC') {
        const iv = sizedParam(a, 'iv', 16, 'AesCbcParams', what);
        op = (k) => H('cryptoAesCbc', encrypt, k.raw, iv, bytes);
      } else {
        const counter = sizedParam(a, 'counter', 16, 'AesCtrParams', what);
        if (a.length === undefined) throw new TypeError(`Failed to execute '${what}' on 'SubtleCrypto': AesCtrParams: length: Missing required property`);
        const bits = Number(a.length);
        if (!(bits >= 1 && bits <= 128)) throw domError('OperationError', `Failed to execute '${what}' on 'SubtleCrypto': AesCtrParams: length: Must be between 1 and 128`);
        op = (k) => H('cryptoAesCtr', k.raw, counter, bits, bytes);
      }
      const k = useKey(key, a.name, what, what);
      return toBuffer(hostResult(op(k), what));
    });
  }
  const subtle = new SubtleCrypto(NEW_CRYPTO);
  class Crypto {
    constructor(t) { if (t !== NEW_CRYPTO) throw illegalCtor(); }
    get subtle() { return subtle; }
    getRandomValues(a) {
      const ok = a instanceof Int8Array || a instanceof Uint8Array || a instanceof Uint8ClampedArray || a instanceof Int16Array
        || a instanceof Uint16Array || a instanceof Int32Array || a instanceof Uint32Array
        || (typeof BigInt64Array !== 'undefined' && (a instanceof BigInt64Array || a instanceof BigUint64Array));
      if (!ok) throw domError('TypeMismatchError', "Failed to execute 'getRandomValues' on 'Crypto': The provided ArrayBufferView is of type '" + (a && a.constructor ? a.constructor.name : typeof a) + "', which is not an integer array type.");
      if (a.byteLength > 65536) throw domError('QuotaExceededError', `Failed to execute 'getRandomValues' on 'Crypto': The ArrayBufferView's byte length (${a.byteLength}) exceeds the number of bytes of entropy available via this API (65536).`);
      const s = randomString(a.byteLength);
      const bytes = new Uint8Array(a.buffer, a.byteOffset, a.byteLength);
      for (let i = 0; i < bytes.length; i++) bytes[i] = s.charCodeAt(i);
      return a;
    }
    randomUUID() {
      const b = crypto.getRandomValues(new Uint8Array(16));
      b[6] = (b[6] & 0x0f) | 0x40; // version 4
      b[8] = (b[8] & 0x3f) | 0x80; // variant 10
      const h = [...b].map((x) => x.toString(16).padStart(2, '0')).join('');
      return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
    }
  }
  function randomString(n) {
    const s = H('randomBytes', n);
    if (s === null) throw domError('OperationError', 'No secure random source.');
    return s;
  }
  for (const C of [Crypto, SubtleCrypto, CryptoKey]) idl(C);
  const crypto = new Crypto(NEW_CRYPTO);

  // ---- custom elements (HTML §4.13) ------------------------------------------
  // Definitions by name and by constructor. An element's state lives under
  // `CE` on its wrapper: `custom`, `failed` (its upgrade threw) or absent
  // (undefined/uncustomized). Reactions run when the DOM operation that
  // caused them returns (the reaction stack, collapsed).
  const VALID_CE_NAME = /^[a-z](?:[-.0-9_a-z·À-ÖØ-öø-ͽͿ-῿‌‍‿⁀⁰-↏Ⰰ-⿯、-퟿豈-﷏ﷰ-�]|[\uD800-\uDBFF][\uDC00-\uDFFF])*-(?:[-.0-9_a-z·À-ÖØ-öø-ͽͿ-῿‌‍‿⁀⁰-↏Ⰰ-⿯、-퟿豈-﷏ﷰ-�]|[\uD800-\uDBFF][\uDC00-\uDFFF])*$/;
  const RESERVED_CE_NAMES = new Set(['annotation-xml', 'color-profile', 'font-face', 'font-face-src', 'font-face-uri', 'font-face-format', 'font-face-name', 'missing-glyph']);
  const isValidCEName = (n) => VALID_CE_NAME.test(n) && !RESERVED_CE_NAMES.has(n);
  const ceWaiters = new Map(); // name -> { promise, resolve }
  let ceDefining = false;
  // The definition for an element: by local name, or by `is` for a
  // customized built-in.
  function ceDefFor(el) {
    const ln = el.localName;
    const d = ceDefs.get(ln);
    if (d && d.localName === ln) return d;
    const is = el[$$is] || aGet(el, 'is');
    const c = is && ceDefs.get(is);
    return c && c.localName === ln ? c : null;
  }
  function ceCallback(el, name, args) {
    const st = el[CE];
    if (!st || st.state !== 'custom') return;
    const f = st.def.callbacks[name];
    if (typeof f !== 'function') return;
    try { f.apply(el, args); } catch (e) { reportError(e); }
  }
  const ceObserves = (el, n) => {
    const st = el[CE];
    return !!(st && st.state === 'custom' && st.def.observed.has(String(n).toLowerCase()));
  };
  // HTML §4.13.5 "upgrade an element".
  function ceUpgrade(el, def) {
    if (el[CE]) return;
    el[CE] = { state: 'precustom', def };
    def.construction.push(el);
    let ok = false;
    try {
      const r = new def.ctor();
      if (r !== el) throw domError('InvalidStateError', "Failed to upgrade the element: the constructor did not return the element being upgraded.");
      ok = true;
    } catch (e) {
      el[CE] = { state: 'failed', def };
      Object.setPrototypeOf(el, HTMLElement.prototype);
      reportError(e);
    } finally {
      def.construction.pop();
    }
    if (!ok) return;
    el[CE] = { state: 'custom', def };
    for (const a of el.attributes) if (def.observed.has(a.name)) ceCallback(el, 'attributeChangedCallback', [a.name, null, a.value, null]);
    if (el.isConnected) ceCallback(el, 'connectedCallback', []);
  }
  function ceTryUpgrade(el) {
    if (el[CE]) return;
    const def = ceDefFor(el);
    if (def) ceUpgrade(el, def);
  }
  // The defined-name elements in `n`'s shadow-including inclusive subtree.
  const ceWalk = (n) => (ceDefs.size ? list(H('ceWalk', nid(n))) : []);
  function ceConnected(n) {
    for (const el of ceWalk(n)) {
      if (el[CE] && el[CE].state === 'custom') ceCallback(el, 'connectedCallback', []);
      else ceTryUpgrade(el);
    }
  }
  function ceDisconnected(els) {
    if (els) for (const el of els) if (!el.isConnected) ceCallback(el, 'disconnectedCallback', []);
  }
  // The connected custom elements under `node`'s children, before they
  // are replaced.
  function ceRemovalSet(node) {
    if (!ceDefs.size || !node.isConnected) return null;
    const out = [];
    for (const c of node.childNodes) out.push(...ceWalk(c));
    return out;
  }
  // After markup became children of `root` (innerHTML): upgrade elements
  // with definitions; connected ones also get connectedCallback.
  function ceAfterParse(root) {
    if (!ceDefs.size) return;
    const connected = root.isConnected;
    for (const c of root.childNodes) {
      for (const el of ceWalk(c)) {
        if (!el[CE]) ceTryUpgrade(el);
        else if (connected && el[CE].state === 'custom') ceCallback(el, 'connectedCallback', []);
      }
    }
  }
  function ceUpgradeTree(root) { for (const el of ceWalk(root)) ceTryUpgrade(el); }
  class CustomElementRegistry {
    define(name, ctor, options = {}) {
      name = String(name);
      if (typeof ctor !== 'function' || !ctor.prototype) throw new TypeError("Failed to execute 'define' on 'CustomElementRegistry': The provided callback is not a function.");
      if (!isValidCEName(name)) throw domError('SyntaxError', `Failed to execute 'define' on 'CustomElementRegistry': "${name}" is not a valid custom element name`);
      if (ceDefs.has(name)) throw domError('NotSupportedError', `Failed to execute 'define' on 'CustomElementRegistry': the name "${name}" has already been used with this registry`);
      if (ceByCtor.has(ctor)) throw domError('NotSupportedError', "Failed to execute 'define' on 'CustomElementRegistry': this constructor has already been used with this registry");
      let localName = name;
      const ext = options && options.extends !== undefined && options.extends !== null ? String(options.extends) : null;
      if (ext !== null) {
        if (isValidCEName(ext)) throw domError('NotSupportedError', `Failed to execute 'define' on 'CustomElementRegistry': "${ext}" is a valid custom element name`);
        localName = ext;
      }
      if (ceDefining) throw domError('NotSupportedError', "Failed to execute 'define' on 'CustomElementRegistry': this registry is already defining an element");
      ceDefining = true;
      const callbacks = {};
      let observed = [];
      let formAssociated = false;
      try {
        const proto = ctor.prototype;
        if (proto === null || (typeof proto !== 'object' && typeof proto !== 'function')) throw new TypeError("Failed to execute 'define' on 'CustomElementRegistry': The 'prototype' property of the constructor is not an object.");
        for (const cb of ['connectedCallback', 'disconnectedCallback', 'adoptedCallback', 'attributeChangedCallback']) {
          const f = proto[cb];
          if (f !== undefined && typeof f !== 'function') throw new TypeError(`Failed to execute 'define' on 'CustomElementRegistry': The '${cb}' property on the prototype is not a function.`);
          if (f !== undefined) callbacks[cb] = f;
        }
        if (callbacks.attributeChangedCallback) {
          const oa = ctor.observedAttributes;
          if (oa !== undefined) observed = [...oa].map(String);
        }
        formAssociated = !!ctor.formAssociated;
      } finally {
        ceDefining = false;
      }
      const def = { name, localName, isName: ext !== null ? name : null, ctor, callbacks, observed: new Set(observed.map((a) => a.toLowerCase())), construction: [], formAssociated };
      ceDefs.set(name, def);
      ceByCtor.set(ctor, def);
      H('ceDefined', name);
      for (const el of list(H('ceCandidates', localName, def.isName))) ceTryUpgrade(el);
      const w = ceWaiters.get(name);
      if (w) { w.resolve(ctor); ceWaiters.delete(name); }
    }
    get(name) { const d = ceDefs.get(String(name)); return d ? d.ctor : undefined; }
    getName(ctor) { const d = ceByCtor.get(ctor); return d ? d.name : null; }
    whenDefined(name) {
      name = String(name);
      if (!isValidCEName(name)) return Promise.reject(domError('SyntaxError', `Failed to execute 'whenDefined' on 'CustomElementRegistry': "${name}" is not a valid custom element name`));
      const d = ceDefs.get(name);
      if (d) return Promise.resolve(d.ctor);
      let w = ceWaiters.get(name);
      if (!w) {
        let resolve;
        const promise = new Promise((r) => { resolve = r; });
        w = { promise, resolve };
        ceWaiters.set(name, w);
      }
      return w.promise;
    }
    upgrade(root) {
      if (!isNodeV(root)) throw new TypeError("Failed to execute 'upgrade' on 'CustomElementRegistry': parameter 1 is not of type 'Node'.");
      ceUpgradeTree(root);
    }
  }
  const customElements = Object.create(CustomElementRegistry.prototype);
  // Failed custom elements (and unknown names) report HTMLUnknownElement.
  class HTMLUnknownElement extends HTMLElement {}
  // document.createElement for custom element names (HTML §4.13.3
  // "create an element", synchronous custom elements flag set).
  const createElementBase = Document.prototype.createElement;
  Document.prototype.createElement = function createElement(tag) {
    const opts = arguments[1]; // optional: `createElement.length` is 1
    const name = String(tag).toLowerCase();
    const isName = opts && typeof opts === 'object' && opts.is !== undefined ? String(opts.is) : null;
    const def = ceDefs.get(isName !== null ? isName : name);
    if (def && def.localName === name) {
      if (def.isName) {
        const el = createElementBase.call(this, name);
        el[$$is] = def.isName; // Chrome keeps `is` out of the attributes
        ceUpgrade(el, def);
        return el;
      }
      try {
        const el = new def.ctor();
        if (!(el instanceof HTMLElement) || el.localName !== name || el.parentNode || el.hasChildNodes() || el.attributes.length) {
          throw domError('NotSupportedError', "Failed to execute 'createElement' on 'Document': The result must not have attributes or children.");
        }
        return el;
      } catch (e) {
        reportError(e);
        const el = createElementBase.call(this, name);
        el[CE] = { state: 'failed', def };
        Object.setPrototypeOf(el, HTMLUnknownElement.prototype);
        return el;
      }
    }
    const el = createElementBase.call(this, tag);
    if (isName !== null) el[$$is] = isName;
    return el;
  };
  // Form-associated custom elements' internals, enough for libraries to
  // feature-detect and set state (HTML §4.13.7).
  class CustomStateSet {
    constructor() { this[$$s] = new Set(); }
    add(v) { this[$$s].add(String(v)); return this; }
    delete(v) { return this[$$s].delete(String(v)); }
    has(v) { return this[$$s].has(String(v)); }
    clear() { this[$$s].clear(); }
    get size() { return this[$$s].size; }
    forEach(f, t) { this[$$s].forEach((v) => f.call(t, v, v, this)); }
    values() { return this[$$s].values(); }
    keys() { return this[$$s].values(); }
    entries() { return this[$$s].entries(); }
    [Symbol.iterator]() { return this[$$s].values(); }
  }
  class ElementInternals {
    get shadowRoot() { return shadowRootOf(this[$$el]); }
    get states() { return this[$$states] || (this[$$states] = new CustomStateSet()); }
    get form() { return this[$$el].closest('form'); }
    get labels() { return nodeList([]); }
    get willValidate() { return true; }
    get validity() { return { valid: true, valueMissing: false, typeMismatch: false, patternMismatch: false, tooLong: false, tooShort: false, rangeUnderflow: false, rangeOverflow: false, stepMismatch: false, badInput: false, customError: false }; }
    get validationMessage() { return ''; }
    setFormValue() {}
    setValidity() {}
    checkValidity() { return true; }
    reportValidity() { return true; }
  }
  Element.prototype.attachInternals = function attachInternals() {
    const st = this[CE];
    if (aGet(this, 'is') !== null) throw domError('NotSupportedError', "Failed to execute 'attachInternals' on 'HTMLElement': Unable to attach ElementInternals to a customized built-in element.");
    if (!st || (st.state !== 'custom' && st.state !== 'precustom')) throw domError('NotSupportedError', "Failed to execute 'attachInternals' on 'HTMLElement': Unable to attach ElementInternals to non-custom elements.");
    if (st.internals) throw domError('NotSupportedError', "Failed to execute 'attachInternals' on 'HTMLElement': ElementInternals for the specified element was already attached.");
    const i = Object.create(ElementInternals.prototype);
    Object.defineProperty(i, $$el, { value: this });
    st.internals = i;
    return i;
  };

  // ---- shadow DOM (DOM §4.2.2, §4.8) -----------------------------------------
  const shadowOf = new WeakMap(); // host -> its shadow root, open or closed
  // A host's shadow root, including ones the parser attached
  // (declarative shadow DOM).
  function shadowRootOf(el) {
    let r = shadowOf.get(el);
    if (r === undefined) {
      r = wrap(H('shadowRoot', nid(el)));
      if (r) { shadowOf.set(el, r); shadowSlots = true; }
    }
    return r || null;
  }
  const SHADOW_HOSTS = new Set(['article', 'aside', 'blockquote', 'body', 'div', 'footer', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'header', 'main', 'nav', 'p', 'section', 'span']);
  class ShadowRoot extends DocumentFragment {
    get host() { return wrap(H('shadowHost', me(this))); }
    get mode() { return H('getAttr', me(this), 'mode'); }
    get delegatesFocus() { return !!this[$$delegatesFocus]; }
    get slotAssignment() { return this[$$slotAssignment] || 'named'; }
    get clonable() { return false; }
    get serializable() { return false; }
    get innerHTML() { return H('innerHTML', me(this)); }
    set innerHTML(v) {
      const gone = ceRemovalSet(this);
      moReplaceChildren(this, () => H('setInnerHTML', me(this), v === null ? '' : String(v)));
      ceDisconnected(gone);
      ceAfterParse(this);
      startLinkLoads(this);
      startImageLoads([this]);
    }
    setHTMLUnsafe(v) { this.innerHTML = v; }
    getHTML() { return this.innerHTML; }
    get activeElement() {
      const a = document.activeElement;
      for (let n = a; n; n = n.getRootNode() instanceof ShadowRoot ? n.getRootNode().host : null) {
        if (n.getRootNode() === this) return n;
      }
      return null;
    }
    get styleSheets() {
      const out = [];
      for (const el of this.querySelectorAll('style, link')) { const sh = sheetFor(el); if (sh) out.push(sh); }
      return out;
    }
    get adoptedStyleSheets() { return adoptedOf(this); }
    set adoptedStyleSheets(v) { setAdopted(this, v); }
    get fullscreenElement() { return null; }
    set fullscreenElement(v) {} // [LegacyLenientSetter]
    get pointerLockElement() { return null; }
    get pictureInPictureElement() { return null; }
    elementFromPoint(x, y) { return document.elementFromPoint(x, y); }
    elementsFromPoint(x, y) { return document.elementsFromPoint(x, y); }
  }
  Element.prototype.attachShadow = function attachShadow(init) {
    if (!init || typeof init !== 'object' || (init.mode !== 'open' && init.mode !== 'closed')) {
      throw new TypeError("Failed to execute 'attachShadow' on 'Element': Failed to read the 'mode' property from 'ShadowRootInit': The provided value '" + (init && init.mode) + "' is not a valid enum value of type ShadowRootMode.");
    }
    const ln = this.localName;
    if (!SHADOW_HOSTS.has(ln) && !isValidCEName(ln)) throw domError('NotSupportedError', "Failed to execute 'attachShadow' on 'Element': This element does not support attachShadow");
    if (shadowRootOf(this)) throw domError('NotSupportedError', "Failed to execute 'attachShadow' on 'Element': Shadow root cannot be created on a host which already hosts a shadow tree.");
    const root = wrap(H('attachShadow', me(this), init.mode));
    root[$$delegatesFocus] = !!init.delegatesFocus;
    root[$$slotAssignment] = init.slotAssignment === 'manual' ? 'manual' : 'named';
    shadowOf.set(this, root);
    shadowSlots = true;
    return root;
  };
  Object.defineProperty(Element.prototype, 'shadowRoot', {
    get() { const r = shadowRootOf(this); return r && r.mode === 'open' ? r : null; },
    configurable: true, enumerable: true,
  });
  Object.defineProperty(Element.prototype, 'slot', {
    get() { return aGet(this, 'slot') || ''; },
    set(v) { aSet(this, 'slot', String(v)); },
    configurable: true, enumerable: true,
  });
  // Slottable.assignedSlot: only slots in open shadow trees.
  const assignedSlotDesc = {
    get() {
      const s = wrap(H('assignedSlot', me(this)));
      return s && s.getRootNode().mode === 'open' ? s : null;
    },
    configurable: true, enumerable: true,
  };
  Object.defineProperty(Element.prototype, 'assignedSlot', assignedSlotDesc);
  Object.defineProperty(Text.prototype, 'assignedSlot', assignedSlotDesc);
  class HTMLSlotElement extends HTMLElement {
    get name() { return aGet(this, 'name') || ''; }
    set name(v) { aSet(this, 'name', String(v)); }
    assignedNodes(opts) {
      const flat = !!(opts && opts.flatten);
      const own = list(H('assignedNodes', me(this)));
      if (!flat) return own;
      const out = [];
      const expand = (nodes) => {
        for (const n of nodes) {
          if (n instanceof HTMLSlotElement && n.getRootNode() instanceof ShadowRoot) {
            const a = n.assignedNodes();
            expand(a.length ? a : n.childNodes);
          } else out.push(n);
        }
      };
      expand(own.length ? own : (this.getRootNode() instanceof ShadowRoot ? this.childNodes : []));
      return out;
    }
    assignedElements(opts) { return this.assignedNodes(opts).filter((n) => n.nodeType === 1); }
    assign() {}
  }
  elementClasses.slot = HTMLSlotElement;
  // `slotchange` (DOM §4.2.2.5), simplified: after children of a shadow
  // host change, each slot whose assigned nodes changed gets one, in a
  // microtask.
  function slotChangeBefore(parent, removed) {
    if (!(parent instanceof Element) || !shadowSlots) return null;
    const root = shadowRootOf(parent);
    if (!root) return null;
    const slots = [...root.querySelectorAll('slot')];
    return { slots, before: slots.map((s) => H('assignedNodes', nid(s)).join()), removed };
  }
  function slotChangeAfter(rec) {
    if (!rec) return;
    const changed = rec.slots.filter((s, i) => H('assignedNodes', nid(s)).join() !== rec.before[i]);
    if (changed.length) queueMicrotask(() => { for (const s of changed) firePlatformEvent(s, 'slotchange', { bubbles: true }); });
  }
  // Templates: `content` is the template's own fragment (HTML §4.12.3).
  const templateContents = new WeakSet();
  let templateDocument = null;
  Object.defineProperty(g.HTMLTemplateElement.prototype, 'content', {
    get() { const f = wrap(H('templateContent', me(this))); templateContents.add(f); return f; },
    configurable: true, enumerable: true,
  });
  Object.defineProperty(g.HTMLTemplateElement.prototype, 'shadowRootMode', {
    get() { const m = aGet(this, 'shadowrootmode'); return m === 'open' || m === 'closed' ? m : ''; },
    set(v) { aSet(this, 'shadowrootmode', String(v)); },
    configurable: true, enumerable: true,
  });
  // Adopted constructed stylesheets (CSSOM §6.1.2), for the document and
  // shadow roots: their text goes to the style engine.
  const adoptedLists = new WeakMap();
  function adoptedOf(scope) {
    let a = adoptedLists.get(scope);
    if (!a) { a = []; adoptedLists.set(scope, a); }
    return a;
  }
  const sheetText = (sh) => {
    const st = sheetState.get(sh);
    if (st.disabled) return '';
    const text = st.rules ? st.rules.map(ruleText).join('\n') : String(st.source);
    return st.media ? `@media ${st.media} {\n${text}\n}` : text;
  };
  function pushAdopted(scope) {
    H('adoptSheets', scope === document ? null : nid(scope), adoptedOf(scope).map(sheetText));
  }
  function setAdopted(scope, v) {
    const arr = [...v];
    for (const sh of arr) {
      if (!(sh instanceof CSSStyleSheet)) throw new TypeError("Failed to set the 'adoptedStyleSheets' property: Failed to convert value to 'CSSStyleSheet'.");
      const st = sheetState.get(sh);
      if (!st || !st.constructed) throw domError('NotAllowedError', "Failed to set the 'adoptedStyleSheets' property on 'ShadowRoot': Sharing constructed stylesheets in multiple documents is not allowed");
    }
    for (const sh of adoptedOf(scope)) sheetState.get(sh).adopters.delete(scope);
    for (const sh of arr) sheetState.get(sh).adopters.add(scope);
    adoptedLists.set(scope, arr);
    pushAdopted(scope);
  }
  // A sheet whose rules script changed restyles what uses it: the
  // documents and shadow roots that adopted it, or its <style> element
  // (a <link>'s sheet keeps its text: its URLs are relative to it).
  function resyncAdopters(sh) {
    const st = sheetState.get(sh);
    if (st.adopters) for (const scope of st.adopters) pushAdopted(scope);
    else if (st.owner && typeof st.source === 'string' && nid(st.owner) !== undefined) H('sheetOverride', nid(st.owner), sheetText(sh));
  }
  Object.defineProperty(Document.prototype, 'adoptedStyleSheets', {
    get() { return adoptedOf(this); },
    set(v) { setAdopted(this, v); },
    configurable: true, enumerable: true,
  });
  // Documents scripts create: their own tree, without scripting or
  // custom element upgrades (DOM §4.5.1 DOMImplementation).
  for (const [k, get] of [
    ['documentElement', (d) => [...d.children].find((c) => c.localName === 'html') || d.firstElementChild],
    ['head', (d) => { const h = d.documentElement; return h ? [...h.children].find((c) => c.localName === 'head') || null : null; }],
    ['body', (d) => { const h = d.documentElement; return h ? [...h.children].find((c) => c.localName === 'body') || null : null; }],
  ]) {
    const base = Object.getOwnPropertyDescriptor(Document.prototype, k).get;
    Object.defineProperty(Document.prototype, k, { get() { return this === document ? base.call(this) : get(this); }, configurable: true, enumerable: true });
  }
  const getByIdBase = Document.prototype.getElementById;
  Document.prototype.getElementById = function getElementById(id) {
    return this === document ? getByIdBase.call(this, id) : this.querySelector('#' + CSS.escape(String(id)));
  };
  class DOMImplementation {
    createHTMLDocument(title) { return wrap(H('createDocument', title === undefined ? null : String(title))); }
    createDocument() { return wrap(H('createDocument', null)); }
    createDocumentType(name, publicId, systemId) {
      needArgsOf('createDocumentType', 'DOMImplementation', 3, arguments.length);
      return wrap(H('createDoctype', String(name), String(publicId), String(systemId)));
    }
    hasFeature() { return true; }
  }
  const implementation = Object.create(DOMImplementation.prototype);
  // DOMParser (HTML §8.5.1): HTML strings become separate documents
  // (scripting disabled, scripts never run). XML types are parsed as HTML.
  const DOM_PARSER_TYPES = ['text/html', 'text/xml', 'application/xml', 'application/xhtml+xml', 'image/svg+xml'];
  class DOMParser {
    parseFromString(string, type) {
      if (arguments.length < 2) throw new TypeError(`Failed to execute 'parseFromString' on 'DOMParser': 2 arguments required, but only ${arguments.length} present.`);
      if (!DOM_PARSER_TYPES.includes(String(type))) throw new TypeError(`Failed to execute 'parseFromString' on 'DOMParser': The provided value '${String(type)}' is not a valid enum value of type SupportedType.`);
      const d = wrap(H('parseDocument', String(string)));
      parsedTypes.set(d, String(type));
      return d;
    }
  }
  Object.defineProperty(DOMParser.prototype, Symbol.toStringTag, { value: 'DOMParser', configurable: true });
  Object.defineProperty(g, 'DOMParser', { value: DOMParser, writable: true, configurable: true, enumerable: false });
  Object.defineProperty(Document.prototype, 'implementation', { get() { return implementation; }, configurable: true, enumerable: true });

  // Interfaces that construct plainly and those pages test for.
  for (const C of [AbstractRange, StaticRange, DOMRectList, DOMQuad]) Object.defineProperty(g, C.name, { value: C, writable: true, configurable: true });

  // ---- XPath (DOM §8) and XMLSerializer: xpath.js, loaded on first use ----
  {
    let api = null;
    const xpath = () => api || (api = (0, eval)(H('xpathSource'))({
      nid, kids: nKids, type: (n) => (nid(n) === undefined ? 2 : nType(n)), parent: nParent, H, domError,
      root: (n) => nRoot(n, false),
      elementById: (n, id) => {
        const r = nRoot(nid(n) === undefined ? n.ownerElement || document : n, false);
        return nType(r) === 9 ? r.getElementById(id) : qsa(r, '#' + CSS.escape(id))[0] || null;
      },
      templateContent: (t) => wrap(H('templateContent', nid(t))),
    }));
    // The message names the operation the page called.
    const failing = (op, iface, f) => {
      try { return f(); } catch (e) {
        if (e instanceof DOMException) throw domError(e.name, `Failed to execute '${op}' on '${iface}': ${e.message}`);
        throw e;
      }
    };
    const results = new WeakMap();
    const stateOf = (r) => { const s = results.get(r); if (!s) throw new TypeError('Illegal invocation'); return s; };
    const KEY = {};
    const TYPES = ['ANY_TYPE', 'NUMBER_TYPE', 'STRING_TYPE', 'BOOLEAN_TYPE', 'UNORDERED_NODE_ITERATOR_TYPE', 'ORDERED_NODE_ITERATOR_TYPE',
      'UNORDERED_NODE_SNAPSHOT_TYPE', 'ORDERED_NODE_SNAPSHOT_TYPE', 'ANY_UNORDERED_NODE_TYPE', 'FIRST_ORDERED_NODE_TYPE'];
    const reading = (r, prop, types, what) => {
      const s = stateOf(r);
      if (!types.includes(s.type)) throw new TypeError(`Failed to read the '${prop}' property from 'XPathResult': The result type is not a ${what}.`);
      return s;
    };
    const iterating = (s) => s.type === 4 || s.type === 5;
    class XPathResult {
      constructor(k) { if (k !== KEY) throw new TypeError("Failed to construct 'XPathResult': Illegal constructor"); }
      get resultType() { return stateOf(this).type; }
      get numberValue() { return reading(this, 'numberValue', [1], 'number').value; }
      get stringValue() { return reading(this, 'stringValue', [2], 'string').value; }
      get booleanValue() { return reading(this, 'booleanValue', [3], 'boolean').value; }
      get singleNodeValue() { return reading(this, 'singleNodeValue', [8, 9], 'single node').nodes[0] || null; }
      get invalidIteratorState() { const s = stateOf(this); return iterating(s) && s.version !== H('domVersion'); }
      get snapshotLength() { return reading(this, 'snapshotLength', [6, 7], 'snapshot').nodes.length; }
      iterateNext() {
        const s = stateOf(this);
        if (!iterating(s)) throw new TypeError("Failed to execute 'iterateNext' on 'XPathResult': The result type is not an iterator.");
        if (this.invalidIteratorState) throw domError('InvalidStateError', "Failed to execute 'iterateNext' on 'XPathResult': The document has mutated since the result was returned.");
        return s.nodes[s.at++] || null;
      }
      snapshotItem(i) {
        needArgsOf('snapshotItem', 'XPathResult', 1, arguments.length);
        const s = stateOf(this);
        if (s.type !== 6 && s.type !== 7) throw new TypeError("Failed to execute 'snapshotItem' on 'XPathResult': The result type is not a snapshot.");
        return s.nodes[i >>> 0] || null;
      }
    }
    TYPES.forEach((k, value) => { for (const o of [XPathResult, XPathResult.prototype]) Object.defineProperty(o, k, { value, enumerable: true }); });
    const run = (op, iface, parsed, node, type) => failing(op, iface, () => {
      const [kind, v, ordered] = xpath().evaluate(parsed, node);
      type = type === undefined ? 0 : type & 0xffff;
      const s = { type: { number: 1, string: 2, boolean: 3, nodes: 4 }[kind], value: v, nodes: [], at: 0, version: H('domVersion') };
      const a = xpath();
      const raw = kind === 'nodes' ? (ordered()[0] === undefined ? '' : a.evaluate({ t: 'call', name: 'string', args: [parsed] }, node)[1]) : v;
      if (type === 1) s.value = kind === 'nodes' ? a.toNum(raw) : a.toNum(v);
      else if (type === 2) s.value = kind === 'nodes' ? raw : a.toStr(v);
      else if (type === 3) s.value = kind === 'nodes' ? v.length > 0 : a.toBool(v);
      else if (kind !== 'nodes' && type >= 4 && type <= 9) throw new TypeError(`Failed to execute '${op}' on '${iface}': The result is not a node set, and therefore cannot be converted to the desired type.`);
      if (type >= 1 && type <= 9) s.type = type;
      if (kind === 'nodes') s.nodes = [5, 7, 9].includes(s.type) ? ordered() : v;
      const r = new XPathResult(KEY);
      results.set(r, s);
      return r;
    });
    const resolverOf = (r, op, iface, n) => {
      if (r === null || r === undefined) return null;
      if (typeof r === 'function') return (p) => r(p);
      if (typeof r !== 'object') throw new TypeError(`Failed to execute '${op}' on '${iface}': parameter ${n} is not of type 'Object'.`);
      if (isNodeV(r)) return () => null; // prefixes are not declared in an HTML document
      return (p) => r.lookupNamespaceURI(p);
    };
    const contextNode = (n, op, iface, at) => { if (!isNodeV(n) && !(n instanceof Attr)) throw new TypeError(`Failed to execute '${op}' on '${iface}': parameter ${at} is not of type 'Node'.`); return n; };
    const parsing = (op, iface, text, resolver) => failing(op, iface, () => xpath().parse(String(text), resolver));
    const expressions = new WeakMap();
    class XPathExpression {
      constructor(k, parsed) { if (k !== KEY) throw new TypeError("Failed to construct 'XPathExpression': Illegal constructor"); expressions.set(this, parsed); }
      evaluate(contextNode_, type = 0, result = null) {
        if (!expressions.has(this)) throw new TypeError('Illegal invocation');
        needArgsOf('evaluate', 'XPathExpression', 1, arguments.length);
        return run('evaluate', 'XPathExpression', expressions.get(this), contextNode(contextNode_, 'evaluate', 'XPathExpression', 1), type);
      }
    }
    class XPathEvaluator {}
    class XMLSerializer {
      serializeToString(root) {
        needArgsOf('serializeToString', 'XMLSerializer', 1, arguments.length);
        return xpath().serialize(contextNode(root, 'serializeToString', 'XMLSerializer', 1));
      }
    }
    for (const C of [Document, XPathEvaluator]) {
      const iface = C.name;
      Object.assign(C.prototype, {
        createExpression(expression, resolver = null) {
          needArgsOf('createExpression', iface, 1, arguments.length);
          return new XPathExpression(KEY, parsing('createExpression', iface, expression, resolverOf(resolver, 'createExpression', iface, 2)));
        },
        createNSResolver(nodeResolver) {
          needArgsOf('createNSResolver', iface, 1, arguments.length);
          return contextNode(nodeResolver, 'createNSResolver', iface, 1);
        },
        evaluate(expression, contextNode_, resolver = null, type = 0, result = null) {
          needArgsOf('evaluate', iface, 2, arguments.length);
          contextNode(contextNode_, 'evaluate', iface, 2);
          return run('evaluate', iface, parsing('evaluate', iface, expression, resolverOf(resolver, 'evaluate', iface, 3)), contextNode_, type);
        },
      });
    }
    for (const C of [XPathResult, XPathExpression, XPathEvaluator, XMLSerializer]) {
      idl(C);
      Object.defineProperty(g, C.name, { value: C, writable: true, configurable: true });
    }
  }

  // ---- an input's value as a number or a date (HTML §4.10.5.4) ------------
  {
    const DAY = 86400000, EPOCH_WEEK = -259200000; // the Monday of 1970-W01
    const utc = (y, m, d, ...t) => { const x = new Date(0); x.setUTCFullYear(y, m, d); if (t.length) x.setUTCHours(...t); return x.getTime(); };
    const date = (s) => {
      const m = /^(\d{4,6})-(\d\d)-(\d\d)$/.exec(s);
      if (!m || +m[1] < 1) return NaN;
      const v = utc(+m[1], m[2] - 1, +m[3]);
      return new Date(v).getUTCMonth() === m[2] - 1 && +m[3] > 0 ? v : NaN;
    };
    const time = (s) => {
      const m = /^([01]\d|2[0-3]):([0-5]\d)(?::([0-5]\d)(?:\.(\d{1,3}))?)?$/.exec(s);
      return m ? ((+m[1] * 60 + +m[2]) * 60 + +(m[3] || 0)) * 1000 + +(m[4] || '0').padEnd(3, '0') : NaN;
    };
    const two = (n, w = 2) => String(n).padStart(w, '0');
    const dateText = (v) => { const d = new Date(v); return `${two(d.getUTCFullYear(), 4)}-${two(d.getUTCMonth() + 1)}-${two(d.getUTCDate())}`; };
    const timeText = (v) => {
      const d = new Date(v), s = d.getUTCSeconds(), ms = d.getUTCMilliseconds();
      return `${two(d.getUTCHours())}:${two(d.getUTCMinutes())}` + (s || ms ? ':' + two(s) : '') + (ms ? '.' + two(ms, 3) : '');
    };
    // The week holding `v`: its year is its Thursday's.
    const weekText = (v) => {
      const thursday = Math.floor((v - EPOCH_WEEK) / (7 * DAY)) * 7 * DAY + EPOCH_WEEK + 3 * DAY;
      const y = new Date(thursday).getUTCFullYear();
      return `${two(y, 4)}-W${two(Math.floor((thursday - utc(y, 0, 1)) / (7 * DAY)) + 1)}`;
    };
    const weekValue = (s) => {
      const m = /^(\d{4,6})-W(\d\d)$/.exec(s);
      if (!m) return NaN;
      const jan4 = utc(+m[1], 0, 4);
      const v = jan4 - ((new Date(jan4).getUTCDay() + 6) % 7) * DAY + (m[2] - 1) * 7 * DAY;
      return weekText(v) === s ? v : NaN;
    };
    const number = (s) => (/^-?(?:\d+(?:\.\d+)?|\.\d+)(?:[eE][-+]?\d+)?$/.test(s) ? Number(s) : NaN);
    const monthOf = (s) => { const m = /^(\d{4,6})-(0[1-9]|1[0-2])$/.exec(s); return m ? (m[1] - 1970) * 12 + +m[2] - 1 : NaN; };
    // By type: string → number, back, the default step, what a step of 1
    // counts in, the step base when nothing sets it, and number → Date.
    const KINDS = {
      number: { read: number, write: String, step: 1, scale: 1, base: 0 },
      range: { read: number, write: String, step: 1, scale: 1, base: 0 },
      date: { read: date, write: dateText, step: 1, scale: DAY, base: 0, date: (v) => v, undate: (v) => v },
      month: { read: monthOf, write: (v) => `${two(1970 + Math.floor(v / 12), 4)}-${two(((v % 12) + 12) % 12 + 1)}`, step: 1, scale: 1, base: 0,
        date: (v) => utc(1970 + Math.floor(v / 12), ((v % 12) + 12) % 12, 1), undate: (v) => { const d = new Date(v); return (d.getUTCFullYear() - 1970) * 12 + d.getUTCMonth(); } },
      week: { read: weekValue, write: weekText, step: 1, scale: 7 * DAY, base: EPOCH_WEEK, date: (v) => v, undate: (v) => v },
      time: { read: time, write: timeText, step: 60, scale: 1000, base: 0, date: (v) => v, undate: (v) => ((v % DAY) + DAY) % DAY },
      'datetime-local': {
        read: (s) => { const m = /^(.+)[T ](.+)$/.exec(s); return m ? date(m[1]) + time(m[2]) : NaN; },
        write: (v) => `${dateText(v)}T${timeText(v)}`, step: 60, scale: 1000, base: 0,
      },
    };
    const kind = (el) => { const t = (aGet(el, 'type') || '').toLowerCase(); return Object.hasOwn(KINDS, t) ? KINDS[t] : null; };
    const bound = (el, k, attr) => { const v = aGet(el, attr); return v === null ? NaN : k.read(v); };
    const isRange = (k) => k === KINDS.range;
    const limits = (el, k) => {
      const lo = bound(el, k, 'min'), hi = bound(el, k, 'max');
      return isRange(k) ? [Number.isNaN(lo) ? 0 : lo, Number.isNaN(hi) ? 100 : hi] : [lo, hi];
    };
    // A range always has a value, within its limits.
    const current = (el, k) => {
      const v = k.read(el.value);
      if (!isRange(k)) return v;
      const [lo, hi] = limits(el, k);
      return Number.isNaN(v) ? (hi < lo ? lo : lo + (hi - lo) / 2) : Math.max(lo, Math.min(hi, v));
    };
    const clean = (v) => Number(v.toPrecision(15)); // 0.1 steps stay decimal
    const stepBy = (el, op, count) => {
      const k = kind(el);
      if (!k) throw domError('InvalidStateError', `Failed to execute '${op}' on 'HTMLInputElement': This form element is not steppable.`);
      const attr = aGet(el, 'step');
      if (attr !== null && attr.toLowerCase() === 'any') throw domError('InvalidStateError', `Failed to execute '${op}' on 'HTMLInputElement': This form element does not have an allowed value step.`);
      const given = attr === null ? NaN : number(attr);
      const step = (given > 0 ? given : k.step) * k.scale;
      const [min, max] = limits(el, k);
      if (min > max) return;
      const initial = bound(el, k, 'value');
      const base = !Number.isNaN(bound(el, k, 'min')) ? min : kindBase(el, k, initial);
      const alignUp = (v) => base + Math.ceil(clean((v - base) / step)) * step;
      const alignDown = (v) => base + Math.floor(clean((v - base) / step)) * step;
      if (!Number.isNaN(min) && !Number.isNaN(max) && alignUp(min) > max) return;
      const was = current(el, k);
      let v = Number.isNaN(was) ? 0 : was;
      const before = v;
      if (clean((v - base) / step) % 1 !== 0) {
        v = count > 0 ? alignUp(v) + (count - 1) * step : count < 0 ? alignDown(v) + (count + 1) * step : v;
      } else v += count * step;
      v = clean(v);
      if (!Number.isNaN(min) && v < min) v = clean(alignUp(min));
      if (!Number.isNaN(max) && v > max) v = clean(alignDown(max));
      if (!Number.isNaN(was) && ((count > 0 && v < before) || (count < 0 && v > before))) return;
      el.value = k.write(v);
    };
    // The value attribute is the current value here, so it is no base of
    // its own once scripts set the value: the type's base stands.
    const kindBase = (el, k) => k.base;
    Object.defineProperties(g.HTMLInputElement.prototype, {
      valueAsNumber: {
        get() { const k = kind(this); return k ? current(this, k) : NaN; },
        set(v) {
          v = Number(v);
          const k = kind(this);
          if (v === Infinity || v === -Infinity) throw new TypeError("Failed to set the 'valueAsNumber' property on 'HTMLInputElement': The value provided is infinite.");
          if (!k) throw domError('InvalidStateError', "Failed to set the 'valueAsNumber' property on 'HTMLInputElement': This input element does not support Number values.");
          this.value = Number.isNaN(v) ? '' : k.write(v);
        },
        configurable: true, enumerable: true,
      },
      valueAsDate: {
        get() { const k = kind(this); if (!k || !k.date) return null; const v = k.read(this.value); return Number.isNaN(v) ? null : new Date(k.date(v)); },
        set(v) {
          const k = kind(this);
          if (!k || !k.date) throw domError('InvalidStateError', "Failed to set the 'valueAsDate' property on 'HTMLInputElement': This input element does not support Date values.");
          if (v !== null && v !== undefined && Object.prototype.toString.call(v) !== '[object Date]') throw new TypeError("Failed to set the 'valueAsDate' property on 'HTMLInputElement': The provided value is not a Date.");
          this.value = v === null || v === undefined || Number.isNaN(v.getTime()) ? '' : k.write(k.undate(v.getTime()));
        },
        configurable: true, enumerable: true,
      },
      stepUp: { value: function stepUp(n = 1) { stepBy(this, 'stepUp', n | 0); }, writable: true, configurable: true, enumerable: true },
      stepDown: { value: function stepDown(n = 1) { stepBy(this, 'stepDown', -(n | 0)); }, writable: true, configurable: true, enumerable: true },
    });
  }

  // ---- DOM traversal (DOM §6) and node constants -------------------------
  const NODE_TYPES = {
    ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4, ENTITY_REFERENCE_NODE: 5, ENTITY_NODE: 6,
    PROCESSING_INSTRUCTION_NODE: 7, COMMENT_NODE: 8, DOCUMENT_NODE: 9, DOCUMENT_TYPE_NODE: 10, DOCUMENT_FRAGMENT_NODE: 11, NOTATION_NODE: 12,
    DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2, DOCUMENT_POSITION_FOLLOWING: 4,
    DOCUMENT_POSITION_CONTAINS: 8, DOCUMENT_POSITION_CONTAINED_BY: 16, DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32,
  };
  for (const [k, v] of Object.entries(NODE_TYPES)) {
    Object.defineProperty(Node, k, { value: v, enumerable: true });
    Object.defineProperty(Node.prototype, k, { value: v, enumerable: true });
  }
  // DOM §4.4 compareDocumentPosition, for nodes (attributes are not nodes here).
  Node.prototype.compareDocumentPosition = function (other) {
    if (other === this) return 0;
    const chain = (n) => { const a = []; for (; n; n = n.parentNode) a.unshift(n); return a; };
    const a = chain(this), b = chain(other);
    if (a[0] !== b[0]) return 1 | 32 | (me(this) < nid(other) ? 4 : 2);
    let i = 0;
    while (i < a.length && i < b.length && a[i] === b[i]) i++;
    if (i === a.length) return 16 | 4; // other is a descendant: contained by, following
    if (i === b.length) return 8 | 2; // other is an ancestor: contains, preceding
    const kids = list(H('children', nid(a[i - 1])));
    return kids.indexOf(b[i]) < kids.indexOf(a[i]) ? 2 : 4;
  };
  Node.prototype.isEqualNode = function (o) {
    if (!o || o.nodeType !== this.nodeType || o.nodeName !== this.nodeName) return false;
    if (this.nodeType === 3 || this.nodeType === 8) return this.nodeValue === o.nodeValue;
    if (this.nodeType === 1) {
      const x = this.attributes, y = o.attributes;
      if (x.length !== y.length) return false;
      for (let i = 0; i < x.length; i++) if (aGet(o, x[i].name) !== x[i].value) return false;
    }
    const c = this.childNodes, d = o.childNodes;
    if (c.length !== d.length) return false;
    for (let i = 0; i < c.length; i++) if (!c[i].isEqualNode(d[i])) return false;
    return true;
  };
  const NodeFilter = {
    FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3,
    SHOW_ALL: 0xFFFFFFFF, SHOW_ELEMENT: 0x1, SHOW_ATTRIBUTE: 0x2, SHOW_TEXT: 0x4, SHOW_CDATA_SECTION: 0x8,
    SHOW_ENTITY_REFERENCE: 0x10, SHOW_ENTITY: 0x20, SHOW_PROCESSING_INSTRUCTION: 0x40, SHOW_COMMENT: 0x80,
    SHOW_DOCUMENT: 0x100, SHOW_DOCUMENT_TYPE: 0x200, SHOW_DOCUMENT_FRAGMENT: 0x400, SHOW_NOTATION: 0x800,
  };
  // DOM §6.1 "filter": whatToShow, then the callback or its acceptNode.
  function traversalFilter(t, node) {
    if (!(t.whatToShow & (1 << (node.nodeType - 1)))) return 3;
    const f = t.filter;
    if (f === null || f === undefined) return 1;
    if (t[$$active]) throw domError('InvalidStateError', 'Recursive filter call.');
    t[$$active] = true;
    try { return +(typeof f === 'function' ? f.call(undefined, node) : f.acceptNode(node)); } finally { t[$$active] = false; }
  }
  class TreeWalker {
    constructor(root, whatToShow, filter) {
      Object.defineProperty(this, 'root', { value: root, enumerable: true });
      Object.defineProperty(this, 'whatToShow', { value: whatToShow >>> 0, enumerable: true });
      Object.defineProperty(this, 'filter', { value: filter === undefined ? null : filter, enumerable: true });
      this.currentNode = root;
    }
    parentNode() {
      for (let n = this.currentNode; n && n !== this.root;) {
        n = n.parentNode;
        if (n && traversalFilter(this, n) === 1) return (this.currentNode = n);
      }
      return null;
    }
    [$$children](first) {
      let n = first ? this.currentNode.firstChild : this.currentNode.lastChild;
      while (n) {
        const r = traversalFilter(this, n);
        if (r === 1) return (this.currentNode = n);
        if (r === 3) { const c = first ? n.firstChild : n.lastChild; if (c) { n = c; continue; } }
        while (n) {
          const s = first ? n.nextSibling : n.previousSibling;
          if (s) { n = s; break; }
          const p = n.parentNode;
          if (!p || p === this.root || p === this.currentNode) return null;
          n = p;
        }
      }
      return null;
    }
    firstChild() { return hm(this, $$children).call(this, true); }
    lastChild() { return hm(this, $$children).call(this, false); }
    [$$siblings](next) {
      let n = this.currentNode;
      if (n === this.root) return null;
      for (;;) {
        let s = next ? n.nextSibling : n.previousSibling;
        while (s) {
          n = s;
          const r = traversalFilter(this, n);
          if (r === 1) return (this.currentNode = n);
          s = next ? n.firstChild : n.lastChild;
          if (r === 2 || !s) s = next ? n.nextSibling : n.previousSibling;
        }
        n = n.parentNode;
        if (!n || n === this.root) return null;
        if (traversalFilter(this, n) === 1) return null;
      }
    }
    nextSibling() { return hm(this, $$siblings).call(this, true); }
    previousSibling() { return hm(this, $$siblings).call(this, false); }
    previousNode() {
      let n = this.currentNode;
      while (n !== this.root) {
        let s = n.previousSibling;
        while (s) {
          n = s;
          let r = traversalFilter(this, n);
          while (r !== 2 && n.lastChild) { n = n.lastChild; r = traversalFilter(this, n); }
          if (r === 1) return (this.currentNode = n);
          s = n.previousSibling;
        }
        if (n === this.root || !n.parentNode) return null;
        n = n.parentNode;
        if (traversalFilter(this, n) === 1) return (this.currentNode = n);
      }
      return null;
    }
    nextNode() {
      let n = this.currentNode, r = 1;
      for (;;) {
        while (r !== 2 && n.firstChild) {
          n = n.firstChild;
          r = traversalFilter(this, n);
          if (r === 1) return (this.currentNode = n);
        }
        let s = null;
        for (let t = n; t; t = t.parentNode) {
          if (t === this.root) return null;
          s = t.nextSibling;
          if (s) break;
        }
        if (!s) return null;
        n = s;
        r = traversalFilter(this, n);
        if (r === 1) return (this.currentNode = n);
      }
    }
  }
  class NodeIterator {
    constructor(root, whatToShow, filter) {
      Object.defineProperty(this, 'root', { value: root, enumerable: true });
      Object.defineProperty(this, 'whatToShow', { value: whatToShow >>> 0, enumerable: true });
      Object.defineProperty(this, 'filter', { value: filter === undefined ? null : filter, enumerable: true });
      this.referenceNode = root;
      this.pointerBeforeReferenceNode = true;
    }
    [$$order]() {
      const out = [];
      const walk = (n) => { out.push(n); for (const c of n.childNodes) walk(c); };
      walk(this.root);
      return out;
    }
    [$$step](forward) {
      const all = hm(this, $$order).call(this);
      let i = all.indexOf(this.referenceNode);
      if (i < 0) i = 0;
      let before = this.pointerBeforeReferenceNode;
      for (;;) {
        if (forward) { if (!before) { i++; if (i >= all.length) return null; } before = false; }
        else { if (before) { i--; if (i < 0) return null; } before = true; }
        const n = all[i];
        this.referenceNode = n;
        this.pointerBeforeReferenceNode = before;
        if (traversalFilter(this, n) === 1) return n;
      }
    }
    nextNode() { return hm(this, $$step).call(this, true); }
    previousNode() { return hm(this, $$step).call(this, false); }
    detach() {}
  }
  Object.assign(Document.prototype, {
    createTreeWalker(root, whatToShow = 0xFFFFFFFF, filter = null) {
      if (!isNodeV(root)) throw new TypeError("Failed to execute 'createTreeWalker' on 'Document': parameter 1 is not of type 'Node'.");
      return new TreeWalker(root, whatToShow, filter);
    },
    createNodeIterator(root, whatToShow = 0xFFFFFFFF, filter = null) {
      if (!isNodeV(root)) throw new TypeError("Failed to execute 'createNodeIterator' on 'Document': parameter 1 is not of type 'Node'.");
      return new NodeIterator(root, whatToShow, filter);
    },
    // One document per window: importing is cloning; adopting detaches.
    importNode(node, deep = false) {
      if (node && node.nodeType === 9) throw domError('NotSupportedError', 'The node provided is a document, which may not be imported.');
      const c = node.cloneNode(!!deep);
      if (ceDefs.size) ceUpgradeTree(c);
      return c;
    },
    adoptNode(node) {
      if (node && node.nodeType === 9) throw domError('NotSupportedError', 'The node provided is a document, which may not be adopted.');
      const p = node.parentNode;
      if (p) p.removeChild(node);
      return node;
    },
  });

  // ---- ResizeObserver / IntersectionObserver ------------------------------
  // Observations are taken from layout when observing starts and then on
  // each animation frame, delivering entries whose sizes (or intersection)
  // changed (Resize Observer §3, Intersection Observer §3.2).
  // Each frame checks them only if the document changed since the last
  // check, or every 250 ms for changes made outside script (a window
  // resize, typing): each check is a layout, and checking every frame kept
  // a forced layout running 60 times a second for as long as anything was
  // observed (Google's sign-in). The frame timer is the prelude's own, not
  // the page's (wrapped) `requestAnimationFrame`.
  const sizeObservers = new Set();
  let observerFramePending = false;
  let observedGeneration = -1;
  let observedAt = -Infinity;
  function scheduleObservers(changed) {
    if (changed) observedGeneration = -1;
    if (observerFramePending || !sizeObservers.size) return;
    observerFramePending = true;
    addTimer(() => {
      observerFramePending = false;
      if (layoutGeneration !== observedGeneration || vnow - observedAt >= 250) {
        observedGeneration = layoutGeneration;
        observedAt = vnow;
        for (const w of [...sizeObservers]) {
          const o = w.deref();
          if (o) hm(o, $$check).call(o); else sizeObservers.delete(w);
        }
      }
      scheduleObservers();
    }, 16, [], false);
  }
  class ResizeObserverSize {
    constructor(inline, block) { this.inlineSize = inline; this.blockSize = block; Object.freeze(this); }
  }
  class ResizeObserverEntry {
    constructor(target) {
      const r = target.getBoundingClientRect();
      const cs = g.getComputedStyle(target);
      const px = (k) => parseFloat(cs.getPropertyValue(k)) || 0;
      const w = Math.max(0, r.width - px('padding-left') - px('padding-right') - px('border-left-width') - px('border-right-width'));
      const h = Math.max(0, r.height - px('padding-top') - px('padding-bottom') - px('border-top-width') - px('border-bottom-width'));
      this.target = target;
      this.contentRect = new DOMRectReadOnly(px('padding-left'), px('padding-top'), w, h);
      this.contentBoxSize = Object.freeze([new ResizeObserverSize(w, h)]);
      this.borderBoxSize = Object.freeze([new ResizeObserverSize(r.width, r.height)]);
      this.devicePixelContentBoxSize = Object.freeze([new ResizeObserverSize(w * g.devicePixelRatio, h * g.devicePixelRatio)]);
    }
  }
  // Size and intersection observers' targets, held weakly (see
  // `holdObserver`): `liveTargets` yields [target, record] and drops the
  // targets that are gone.
  function observeTarget(ob, target) {
    const id = nid(target);
    if (!ob[$$targets].has(id)) {
      ob[$$targets].set(id, { ref: mkWeak(target), last: null });
      holdObserver(target, ob);
    }
    sizeObservers.add(ob[$$weak]);
    scheduleObservers(true);
  }
  function unobserveTarget(ob, target) {
    if (ob[$$targets].delete(nid(target))) releaseObserver(target, ob);
    if (!ob[$$targets].size) sizeObservers.delete(ob[$$weak]);
  }
  function disconnectTargets(ob) {
    for (const rec of ob[$$targets].values()) releaseObserver(rec.ref.deref(), ob);
    ob[$$targets].clear();
    sizeObservers.delete(ob[$$weak]);
  }
  function liveTargets(ob) {
    const out = [];
    for (const [id, rec] of ob[$$targets]) {
      const t = rec.ref.deref();
      if (t) out.push([t, rec]); else ob[$$targets].delete(id);
    }
    if (!ob[$$targets].size) sizeObservers.delete(ob[$$weak]);
    return out;
  }
  class ResizeObserver {
    constructor(callback) {
      if (typeof callback !== 'function') throw new TypeError("Failed to construct 'ResizeObserver': parameter 1 is not of type 'ResizeObserverCallback'.");
      this[$$cb] = callback;
      this[$$targets] = new Map(); // target id -> { ref: WeakRef, last }
      this[$$weak] = mkWeak(this);
    }
    observe(target) {
      if (!isElementV(target)) throw new TypeError("Failed to execute 'observe' on 'ResizeObserver': parameter 1 is not of type 'Element'.");
      observeTarget(this, target);
    }
    unobserve(target) { unobserveTarget(this, target); }
    disconnect() { disconnectTargets(this); }
    [$$check]() {
      const entries = [];
      for (const [t, rec] of liveTargets(this)) {
        const e = new ResizeObserverEntry(t);
        const key = e.contentRect.width + 'x' + e.contentRect.height;
        if (key !== rec.last) { rec.last = key; entries.push(e); }
      }
      if (entries.length) this[$$cb].call(this, entries, this);
    }
  }
  class IntersectionObserverEntry {
    constructor(init) { Object.assign(this, init); }
  }
  // IntersectionObserver §2.2 "parse a root margin": one to four lengths
  // in px or %, expanded as CSS `margin` is (top, right, bottom, left).
  function parseRootMargin(text, what) {
    const parts = String(text).trim().split(/\s+/).filter(Boolean);
    if (!parts.length) parts.push('0px');
    const vals = parts.length <= 4 ? parts.map((p) => /^(-?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)(px|%)$/i.exec(p)) : [null];
    if (vals.some((v) => !v)) throw domError('SyntaxError', `Failed to construct 'IntersectionObserver': ${what} must be specified in pixels or percent.`);
    const m = vals.map((v) => ({ n: Number(v[1]), pct: v[2] === '%' }));
    const [t, r = t, b = t, l = r] = m;
    return [t, r, b, l];
  }
  const marginText = (m) => m.map((v) => v.n + (v.pct ? '%' : 'px')).join(' ');
  // `box`, in this frame's viewport coordinates, cut down to what the
  // viewports of the windows above show of it.
  function clipByAncestors(box) {
    let x0 = box.left, y0 = box.top, x1 = box.right, y1 = box.bottom;
    let ox = 0, oy = 0; // this viewport's origin in the window above's
    for (let w = g, j = joined; j && j.frameElement; w = j.parent, j = joinedOf(w)) {
      let r, pw, ph;
      try {
        const fe = j.frameElement;
        r = fe.getBoundingClientRect();
        ox += r.left + fe.clientLeft;
        oy += r.top + fe.clientTop;
        pw = j.parent.innerWidth;
        ph = j.parent.innerHeight;
      } catch (e) { break; }
      x0 = Math.max(x0, -ox); y0 = Math.max(y0, -oy);
      x1 = Math.min(x1, pw - ox); y1 = Math.min(y1, ph - oy);
      if (!world || !world.focus) break;
    }
    if (x1 < x0 || y1 < y0) return new DOMRectReadOnly(x0, y0, -1, -1);
    return new DOMRectReadOnly(x0, y0, x1 - x0, y1 - y0);
  }
  class IntersectionObserver {
    constructor(callback, options = {}) {
      if (typeof callback !== 'function') throw new TypeError("Failed to construct 'IntersectionObserver': parameter 1 is not of type 'IntersectionObserverCallback'.");
      this[$$cb] = callback;
      this[$$targets] = new Map(); // target id -> { ref: WeakRef, last }
      this[$$weak] = mkWeak(this);
      this.root = options.root || null;
      this[$$margin] = parseRootMargin(options.rootMargin === undefined ? '0px' : options.rootMargin, 'rootMargin');
      this.rootMargin = marginText(this[$$margin]);
      const t = options.threshold === undefined ? [0] : [].concat(options.threshold);
      this.thresholds = Object.freeze(t.map(Number).sort((a, b) => a - b));
    }
    observe(target) {
      if (!isElementV(target)) throw new TypeError("Failed to execute 'observe' on 'IntersectionObserver': parameter 1 is not of type 'Element'.");
      observeTarget(this, target);
    }
    unobserve(target) { unobserveTarget(this, target); }
    disconnect() { disconnectTargets(this); }
    takeRecords() { return []; }
    [$$check]() {
      // A Document root (or none) means that document's viewport (IntersectionObserver §2.2).
      let box = this.root && this.root.nodeType === 1 ? this.root.getBoundingClientRect() : new DOMRectReadOnly(0, 0, g.innerWidth, g.innerHeight);
      // The implicit root is the top-level viewport (§2.2): a frame's
      // viewport is clipped by those of the windows it is in.
      if (!this.root && joined) box = clipByAncestors(box);
      const hidden = box.width < 0;
      // The root intersection rectangle grows (or shrinks) by the margin;
      // percentages are of the root's width (left, right) or height.
      const [mt, mr, mb, ml] = this[$$margin].map((v, i) => (v.pct ? (v.n / 100) * (i % 2 ? box.width : box.height) : v.n));
      const root = new DOMRectReadOnly(box.left - ml, box.top - mt, Math.max(0, box.width + ml + mr), Math.max(0, box.height + mt + mb));
      const entries = [];
      for (const [t, rec] of liveTargets(this)) {
        const last = rec.last;
        const b = t.getBoundingClientRect();
        const x0 = Math.max(b.left, root.left), y0 = Math.max(b.top, root.top);
        const x1 = Math.min(b.right, root.right), y1 = Math.min(b.bottom, root.bottom);
        // A target not being rendered (no box) does not intersect (§3.2.8).
        const isIntersecting = t.isConnected && !hidden && x1 >= x0 && y1 >= y0 && t.getClientRects().length > 0;
        const area = b.width * b.height;
        const inter = isIntersecting ? (x1 - x0) * (y1 - y0) : 0;
        const ratio = area > 0 ? inter / area : isIntersecting ? 1 : 0;
        // The index of the highest threshold crossed, as the spec tracks it.
        let idx = isIntersecting ? this.thresholds.filter((th) => ratio >= th).length : -1;
        if (idx === last) continue;
        rec.last = idx;
        entries.push(new IntersectionObserverEntry({
          time: g.performance.now(), target: t, rootBounds: root, boundingClientRect: b,
          intersectionRect: isIntersecting ? new DOMRectReadOnly(x0, y0, x1 - x0, y1 - y0) : new DOMRectReadOnly(0, 0, 0, 0),
          isIntersecting, intersectionRatio: ratio,
        }));
      }
      if (entries.length) {
        H('msgTrace', `io ${this.rootMargin} → ${entries.map((e) => (e.isIntersecting ? 'in' : 'out') + '@' + Math.round(e.boundingClientRect.top)).join(' ')}`);
        this[$$cb].call(this, entries, this);
      }
    }
  }

  // CSSOM View §4.2: a query evaluated against the viewport when read.
  const mediaQueries = new WeakMap();
  class MediaQueryList extends EventTarget {
    constructor() { throw new TypeError('Illegal constructor'); }
    get media() { return mediaQueries.get(this); }
    get matches() { return !!H('mediaMatches', mediaQueries.get(this)); }
    addListener(fn) { if (fn) this.addEventListener('change', fn); }
    removeListener(fn) { if (fn) this.removeEventListener('change', fn); }
  }
  class MediaQueryListEvent extends Event {
    constructor(type, init) {
      super(type, init);
      Object.defineProperties(this, { media: { value: String((init && init.media) || ''), enumerable: true }, matches: { value: !!(init && init.matches), enumerable: true } });
    }
  }
  // ---- IndexedDB (IndexedDB 3; ADR-0071, FR-JS-30) -------------------------
  // The records live in the host's store (crate::idb), per origin, shared
  // by the origin's pages and workers. Keys are encoded so that the order
  // of the encoded strings is IndexedDB's key order (§2.3 "compare two
  // keys"): a type tag ('1' number < '2' date < '3' string < '4' binary <
  // '5' array), then the payload: a number as the 16 hex digits of its
  // order-preserving IEEE bits, a string's UTF-16 code units and a binary's
  // bytes in hex, an array's encoded members, the last three closed by '!'
  // (below every tag and digit, so a prefix sorts first). Encodings are
  // prefix-free, so an index entry is the index key's encoding followed by
  // the primary key's. Values are structured-serialized (HTML §2.7).
  // Transactions run here: requests execute in order, one per task, with
  // the transaction active while their events are dispatched and until the
  // next task; writes keep an undo log for abort.
  const idbOrigin = () => { try { return String(docOrigin()); } catch (e) { return 'null'; } };
  const IDBH = (op, db, ...a) => H(op, idbOrigin(), db, ...a);
  const idbF64 = new DataView(new ArrayBuffer(8));
  const idbHex8 = (n) => (n >>> 0).toString(16).padStart(8, '0');
  function idbEncNum(x) {
    idbF64.setFloat64(0, x === 0 ? 0 : x);
    let hi = idbF64.getUint32(0), lo = idbF64.getUint32(4);
    if (hi & 0x80000000) { hi = ~hi >>> 0; lo = ~lo >>> 0; } else hi = (hi | 0x80000000) >>> 0;
    return idbHex8(hi) + idbHex8(lo);
  }
  function idbDecNum(s) {
    let hi = parseInt(s.slice(0, 8), 16), lo = parseInt(s.slice(8, 16), 16);
    if (hi & 0x80000000) hi = (hi & 0x7fffffff) >>> 0; else { hi = ~hi >>> 0; lo = ~lo >>> 0; }
    idbF64.setUint32(0, hi);
    idbF64.setUint32(4, lo);
    return idbF64.getFloat64(0);
  }
  // §7.1 "convert a value to a key": the encoding, or null when invalid.
  function idbEnc(v, seen) {
    if (typeof v === 'number') return Number.isNaN(v) ? null : '1' + idbEncNum(v);
    if (typeof v === 'string') {
      let s = '3';
      for (let i = 0; i < v.length; i++) s += v.charCodeAt(i).toString(16).padStart(4, '0');
      return s + '!';
    }
    if (v instanceof Date) {
      const t = v.getTime();
      return Number.isNaN(t) ? null : '2' + idbEncNum(t);
    }
    if (v instanceof ArrayBuffer || ArrayBuffer.isView(v)) {
      const b = v instanceof ArrayBuffer ? new Uint8Array(v) : new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
      let s = '4';
      for (let i = 0; i < b.length; i++) s += b[i].toString(16).padStart(2, '0');
      return s + '!';
    }
    if (Array.isArray(v)) {
      seen = seen || new Set();
      if (seen.has(v)) return null;
      seen.add(v);
      let s = '5';
      const n = v.length;
      for (let i = 0; i < n; i++) {
        if (!Object.prototype.hasOwnProperty.call(v, i)) return null;
        const e = idbEnc(v[i], seen);
        if (e === null) return null;
        s += e;
      }
      seen.delete(v);
      return s + '!';
    }
    return null;
  }
  // The key encoded at `i` of `s`, and where it ends.
  function idbDec(s, i = 0) {
    const t = s[i++];
    if (t === '1' || t === '2') { const n = idbDecNum(s.slice(i, i + 16)); return [t === '1' ? n : new Date(n), i + 16]; }
    if (t === '3') {
      const units = [];
      while (s[i] !== '!') { units.push(parseInt(s.slice(i, i + 4), 16)); i += 4; }
      let out = '';
      for (let k = 0; k < units.length; k += 4096) out += String.fromCharCode.apply(null, units.slice(k, k + 4096));
      return [out, i + 1];
    }
    if (t === '4') {
      const bytes = [];
      while (s[i] !== '!') { bytes.push(parseInt(s.slice(i, i + 2), 16)); i += 2; }
      return [new Uint8Array(bytes).buffer, i + 1];
    }
    const a = [];
    while (s[i] !== '!') { const [v, n] = idbDec(s, i); a.push(v); i = n; }
    return [a, i + 1];
  }
  const idbKey = (s) => idbDec(s)[0];
  // An index entry's index key and primary key encodings.
  const idbSplit = (s) => { const n = idbDec(s)[1]; return [s.slice(0, n), s.slice(n)]; };
  const idbVal = (v) => JSON.stringify(ser(v, new Map(), []));
  const idbUnval = (s) => deser(JSON.parse(s), []);
  // Web IDL: a call missing required arguments throws TypeError.
  function idbArgc(n, need, what, iface) {
    if (n < need) throw new TypeError(`Failed to execute '${what}' on '${iface}': ${need} argument${need > 1 ? 's' : ''} required, but only ${n} present.`);
  }
  const idbErr = (name, what, iface, msg) => new DOMException(`Failed to execute '${what}' on '${iface}': ${msg}`, name);
  function idbKeyOrThrow(v, what, iface) {
    const e = idbEnc(v);
    if (e === null) throw idbErr('DataError', what, iface, 'The parameter is not a valid key.');
    return e;
  }

  // §3.3 key paths.
  const idbIdent = /^[$A-Z_a-zª-￿][$\wª-￿]*$/;
  const idbValidPath = (p) => (typeof p === 'string' ? p === '' || p.split('.').every((id) => idbIdent.test(id))
    : Array.isArray(p) && p.length > 0 && p.every((x) => typeof x === 'string' && idbValidPath(x)));
  const idbPathOf = (p) => (Array.isArray(p) ? p.map(String) : p === null || p === undefined ? p : String(p));
  const IDB_FAIL = Symbol('fail');
  // §3.3.4 "evaluate a key path on a value".
  function idbEval(v, path) {
    if (Array.isArray(path)) {
      const out = [];
      for (const p of path) { const k = idbEval(v, p); if (k === IDB_FAIL) return IDB_FAIL; out.push(k); }
      return out;
    }
    if (path === '') return v;
    for (const id of path.split('.')) {
      if (typeof v === 'string' && id === 'length') v = v.length;
      else if (Array.isArray(v) && id === 'length') v = v.length;
      else if (typeof Blob !== 'undefined' && v instanceof Blob && (id === 'size' || id === 'type')) v = v[id];
      else if (typeof File !== 'undefined' && v instanceof File && (id === 'name' || id === 'lastModified')) v = v[id];
      else if (v !== null && typeof v === 'object' && Object.prototype.hasOwnProperty.call(v, id)) v = v[id];
      else return IDB_FAIL;
      if (v === undefined) return IDB_FAIL;
    }
    return v;
  }
  function idbCanInject(v, path) {
    const ids = path.split('.');
    ids.pop();
    for (const id of ids) {
      if (v === null || typeof v !== 'object') return false;
      if (!Object.prototype.hasOwnProperty.call(v, id)) return true;
      v = v[id];
    }
    return v !== null && typeof v === 'object';
  }
  function idbInject(v, path, key) {
    const ids = path.split('.');
    const last = ids.pop();
    for (const id of ids) {
      if (!Object.prototype.hasOwnProperty.call(v, id)) v[id] = {};
      v = v[id];
    }
    v[last] = key;
  }
  // An index's keys for a record value (§2.8): the encodings, deduplicated.
  function idbIndexKeys(idx, value) {
    const k = idbEval(value, idx.keyPath);
    if (k === IDB_FAIL) return [];
    if (idx.multiEntry && Array.isArray(k)) {
      const out = new Set();
      for (const x of k) { const e = idbEnc(x); if (e !== null) out.add(e); }
      return [...out];
    }
    const e = idbEnc(k);
    return e === null ? [] : [e];
  }

  // DOMStringList (HTML §2.6.4): sorted names, array-like and iterable.
  class DOMStringList {
    constructor() { throw new TypeError('Illegal constructor'); }
    get length() { return this[$$a].length; }
    item(i) { i >>>= 0; return i < this[$$a].length ? this[$$a][i] : null; }
    contains(s) { return this[$$a].includes(String(s)); }
  }
  Object.defineProperty(DOMStringList.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });
  idl(DOMStringList);
  function idbNames(names) {
    const l = Object.create(DOMStringList.prototype);
    const a = [...names].sort();
    Object.defineProperty(l, $$a, { value: a });
    a.forEach((n, i) => Object.defineProperty(l, i, { value: n, enumerable: true }));
    return l;
  }

  // IDBKeyRange (§4.7): encoded bounds kept beside the keys.
  class IDBKeyRange {
    constructor() { throw new TypeError('Illegal constructor'); }
    get lower() { return this[$$lo] === null ? undefined : idbKey(this[$$lo]); }
    get upper() { return this[$$hi] === null ? undefined : idbKey(this[$$hi]); }
    get lowerOpen() { return this[$$loOpen]; }
    get upperOpen() { return this[$$hiOpen]; }
    includes(key) {
      idbArgc(arguments.length, 1, 'includes', 'IDBKeyRange');
      const k = idbKeyOrThrow(key, 'includes', 'IDBKeyRange');
      return idbInRange(this, k);
    }
    static only(v) { idbArgc(arguments.length, 1, 'only', 'IDBKeyRange'); const k = idbKeyOrThrow(v, 'only', 'IDBKeyRange'); return idbRange(k, k, false, false); }
    static lowerBound(v, open = false) { idbArgc(arguments.length, 1, 'lowerBound', 'IDBKeyRange'); return idbRange(idbKeyOrThrow(v, 'lowerBound', 'IDBKeyRange'), null, !!open, true); }
    static upperBound(v, open = false) { idbArgc(arguments.length, 1, 'upperBound', 'IDBKeyRange'); return idbRange(null, idbKeyOrThrow(v, 'upperBound', 'IDBKeyRange'), true, !!open); }
    static bound(lo, hi, loOpen = false, hiOpen = false) {
      idbArgc(arguments.length, 2, 'bound', 'IDBKeyRange');
      const a = idbKeyOrThrow(lo, 'bound', 'IDBKeyRange'), b = idbKeyOrThrow(hi, 'bound', 'IDBKeyRange');
      if (a > b || (a === b && (loOpen || hiOpen))) throw idbErr('DataError', 'bound', 'IDBKeyRange', 'The lower key is greater than the upper key.');
      return idbRange(a, b, !!loOpen, !!hiOpen);
    }
  }
  function idbRange(lo, hi, loOpen, hiOpen) {
    const r = Object.create(IDBKeyRange.prototype);
    Object.defineProperties(r, { [$$lo]: { value: lo }, [$$hi]: { value: hi }, [$$loOpen]: { value: lo === null ? true : loOpen }, [$$hiOpen]: { value: hi === null ? true : hiOpen } });
    return r;
  }
  const IDB_ALL = idbRange(null, null, true, true);
  function idbInRange(r, k) {
    if (r[$$lo] !== null && (k < r[$$lo] || (r[$$loOpen] && k === r[$$lo]))) return false;
    if (r[$$hi] !== null && (k > r[$$hi] || (r[$$hiOpen] && k === r[$$hi]))) return false;
    return true;
  }
  // §4.7 "convert a value to a key range"; `null` allowed when `nullOk`.
  function idbQuery(q, what, iface, nullOk = true) {
    if (q instanceof IDBKeyRange) return q;
    if ((q === undefined || q === null) && nullOk) return IDB_ALL;
    const k = idbEnc(q);
    if (k === null) throw idbErr('DataError', what, iface, 'The parameter is not a valid key.');
    return idbRange(k, k, false, false);
  }
  // The host's range arguments for a record range, or for an index's
  // entries whose index key is in `r`.
  const idbArgs = (r) => [r[$$lo], r[$$hi], r[$$lo] !== null && r[$$loOpen], r[$$hi] !== null && r[$$hiOpen]];
  function idbIndexArgs(r) {
    const lo = r[$$lo] === null ? null : r[$$loOpen] ? r[$$lo] + '~' : r[$$lo];
    const hi = r[$$hi] === null ? null : r[$$hiOpen] ? r[$$hi] : r[$$hi] + '~';
    return [lo, hi, false, r[$$hi] !== null];
  }
  const idbPairs = (flat) => { const out = []; for (let i = 0; i + 1 < flat.length; i += 2) out.push([flat[i], flat[i + 1]]); return out; };

  // Event plumbing: request → transaction → connection (§5.6 "get the
  // parent"), `on…` attributes kept per object.
  const idbHandlerState = new WeakMap();
  const idbHandlers = (o) => { let s = idbHandlerState.get(o); if (!s) idbHandlerState.set(o, (s = { handlers: {} })); return s; };
  class IDBVersionChangeEvent extends Event {
    constructor(type, init = {}) {
      super(type, init);
      Object.defineProperties(this, { [$$old]: { value: Number(init.oldVersion) || 0 }, [$$new]: { value: init.newVersion === undefined || init.newVersion === null ? null : Number(init.newVersion) } });
    }
    get oldVersion() { return this[$$old]; }
    get newVersion() { return this[$$new]; }
  }
  idl(IDBVersionChangeEvent);
  // Dispatches; whether a listener threw (§5.7: that aborts the
  // transaction).
  function idbFire(target, ev) {
    const before = dispatchThrew;
    dispatchThrew = false;
    target.dispatchEvent(ev);
    const threw = dispatchThrew;
    dispatchThrew = before || threw;
    return threw;
  }
  // A task for the transaction machinery, unclamped by timer nesting.
  function idbTask(fn) {
    addTimer(fn, 0, [], false);
  }

  // Each database's metadata, as this context last read or wrote it.
  const idbMetas = new Map();
  function idbMeta(name, fresh) {
    if (!fresh && idbMetas.has(name)) return idbMetas.get(name);
    const raw = IDBH('idbMeta', name);
    const m = raw === null || raw === undefined ? null : JSON.parse(raw);
    idbMetas.set(name, m);
    return m;
  }
  function idbSaveMeta(name, m) {
    idbMetas.set(name, m);
    IDBH('idbSetMeta', name, JSON.stringify(m));
  }
  const idbStoreTable = (s) => 's\u0001' + s;
  const idbIndexTable = (s, i) => 'i\u0001' + s + '\u0001' + i;
  const idbConnections = new Map(); // database name -> Set of open IDBDatabase
  const idbState = new WeakMap();
  const idbS = (o) => { const s = idbState.get(o); if (!s) throw new TypeError('Illegal invocation'); return s; };
  const idbMake = (C, st) => { const o = Object.create(C.prototype); idbState.set(o, st); return o; };

  class IDBRequest extends EventTarget {
    constructor() { throw new TypeError('Illegal constructor'); }
    get result() {
      const s = idbS(this);
      if (!s.done) throw new DOMException("Failed to read the 'result' property from 'IDBRequest': The request has not finished.", 'InvalidStateError');
      return s.result;
    }
    get error() {
      const s = idbS(this);
      if (!s.done) throw new DOMException("Failed to read the 'error' property from 'IDBRequest': The request has not finished.", 'InvalidStateError');
      return s.error;
    }
    get source() { return idbS(this).source; }
    get transaction() { return idbS(this).transaction; }
    get readyState() { return idbS(this).done ? 'done' : 'pending'; }
    [$$eventParent]() { return idbS(this).transaction; }
  }
  class IDBOpenDBRequest extends IDBRequest {}
  handlerAttributes(IDBRequest, ['success', 'error'], idbHandlers);
  handlerAttributes(IDBOpenDBRequest, ['blocked', 'upgradeneeded'], idbHandlers);
  const idbRequest = (source, tx, C = IDBRequest) => idbMake(C, { source, transaction: tx, done: false, result: undefined, error: null });

  // ---- transactions ----
  const idbTxQueue = []; // this context's transactions, oldest first
  const idbOverlaps = (a, b) => a.scope.some((n) => b.scope.includes(n));
  function idbCanStart(t) {
    for (const o of idbTxQueue) {
      if (o === t) return true;
      if (o.finished) continue;
      if (o.mode === 'versionchange' || t.mode === 'versionchange') { if (o.db === t.db || o.dbName === t.dbName) return false; continue; }
      if ((o.mode !== 'readonly' || t.mode !== 'readonly') && o.dbName === t.dbName && idbOverlaps(o, t)) return false;
    }
    return true;
  }
  function idbPump() {
    for (const t of idbTxQueue) {
      if (!t.started && !t.finished && idbCanStart(t)) {
        t.started = true;
        idbTask(() => idbStep(t));
      }
    }
  }
  // One step of a transaction, in its own task: the previous callbacks'
  // activity ends; the next request executes and its event is fired, or
  // with none left the transaction commits.
  function idbStep(t) {
    if (t.finished) return;
    t.active = false;
    if (t.aborting) return;
    const next = t.requests.shift();
    if (!next) {
      if (t.pendingSteps) return;
      idbCommit(t);
      return;
    }
    const [req, run] = next;
    const rs = idbS(req);
    let ok = true, result, error = null;
    try { result = run(); } catch (e) { ok = false; error = e; }
    rs.done = true;
    if (ok) { rs.result = result; rs.error = null; } else { rs.result = undefined; rs.error = error; }
    // The next step is queued before the event, so tasks its listeners
    // queue run after it (and see the transaction inactive).
    t.pendingSteps++;
    idbTask(() => { t.pendingSteps--; idbStep(t); });
    t.active = true;
    if (ok) {
      const threw = idbFire(req, new Event('success'));
      if (threw && !t.finished) idbAbort(t, new DOMException('Uncaught exception in event handler.', 'AbortError'));
    } else {
      const ev = new Event('error', { bubbles: true, cancelable: true });
      const threw = idbFire(req, ev);
      if (!t.finished && (threw || !ev.defaultPrevented)) idbAbort(t, threw ? new DOMException('Uncaught exception in event handler.', 'AbortError') : error);
    }
  }
  function idbFinish(t) {
    t.finished = true;
    t.active = false;
    const i = idbTxQueue.indexOf(t);
    if (i >= 0) idbTxQueue.splice(i, 1);
    const c = idbS(t.db);
    c.transactions.delete(t.tx);
    idbMaybeClose(t.db);
    idbPump();
  }
  function idbCommit(t) {
    idbFinish(t);
    idbFire(t.tx, new Event('complete'));
    if (t.onDone) t.onDone(true);
  }
  // §5.8 "abort a transaction".
  function idbAbort(t, error) {
    if (t.finished) return;
    for (let i = t.undo.length - 1; i >= 0; i--) t.undo[i]();
    t.undo = [];
    if (t.metaBefore !== undefined) {
      if (t.metaBefore === null) { IDBH('idbDeleteDatabase', t.dbName); idbMetas.set(t.dbName, null); } else idbSaveMeta(t.dbName, JSON.parse(t.metaBefore));
    }
    t.error = error || null;
    t.aborting = true;
    const pending = t.requests.splice(0);
    idbFinish(t);
    for (const [req] of pending) {
      idbTask(() => {
        const rs = idbS(req);
        rs.done = true;
        rs.result = undefined;
        rs.error = new DOMException('The transaction was aborted, so the request cannot be fulfilled.', 'AbortError');
        idbFire(req, new Event('error', { bubbles: true, cancelable: true }));
      });
    }
    idbTask(() => {
      idbFire(t.tx, new Event('abort', { bubbles: true }));
      if (t.onDone) t.onDone(false);
    });
  }
  // Queues a request on the transaction (§5.6 "asynchronously execute a
  // request"); `run` performs it when its turn comes.
  function idbQueue(t, req, run) {
    t.requests.push([req, run]);
    if (t.started && !t.pendingSteps && t.requests.length === 1 && !t.finished) {
      t.pendingSteps++;
      idbTask(() => { t.pendingSteps--; idbStep(t); });
    }
    return req;
  }
  // Store writes through the undo log.
  function idbPut(t, table, k, v) {
    const before = IDBH('idbGet', t.dbName, table, k);
    t.undo.push(() => (before === null || before === undefined ? IDBH('idbDelete', t.dbName, table, k, k, false, false) : IDBH('idbPut', t.dbName, table, k, before)));
    IDBH('idbPut', t.dbName, table, k, v);
  }
  function idbDel(t, table, lo, hi, loOpen, hiOpen) {
    const gone = idbPairs(IDBH('idbDelete', t.dbName, table, lo, hi, loOpen, hiOpen));
    if (gone.length) t.undo.push(() => { for (const [k, v] of gone) IDBH('idbPut', t.dbName, table, k, v); });
    return gone;
  }

  class IDBTransaction extends EventTarget {
    constructor() { throw new TypeError('Illegal constructor'); }
    get objectStoreNames() { const t = idbS(this); return idbNames(t.mode === 'versionchange' ? Object.keys(idbMeta(t.dbName).stores) : t.scope); }
    get mode() { return idbS(this).mode; }
    get durability() { return idbS(this).durability; }
    get db() { return idbS(this).db; }
    get error() { return idbS(this).error; }
    objectStore(name) {
      idbArgc(arguments.length, 1, 'objectStore', 'IDBTransaction');
      const t = idbS(this);
      if (t.finished) throw idbErr('InvalidStateError', 'objectStore', 'IDBTransaction', 'The transaction has finished.');
      name = String(name);
      const m = idbMeta(t.dbName);
      if (!t.scope.includes(name) && t.mode !== 'versionchange') throw idbErr('NotFoundError', 'objectStore', 'IDBTransaction', 'The specified object store was not found.');
      if (!m || !m.stores[name]) throw idbErr('NotFoundError', 'objectStore', 'IDBTransaction', 'The specified object store was not found.');
      let s = t.stores.get(name);
      if (!s) t.stores.set(name, (s = idbMake(IDBObjectStore, { t, name, indexes: new Map(), deleted: false })));
      return s;
    }
    commit() {
      const t = idbS(this);
      if (t.finished) throw idbErr('InvalidStateError', 'commit', 'IDBTransaction', 'The transaction has finished.');
      if (!t.active) throw idbErr('InvalidStateError', 'commit', 'IDBTransaction', 'The transaction is not active.');
      t.commitRequested = true;
    }
    abort() {
      const t = idbS(this);
      if (t.finished) throw idbErr('InvalidStateError', 'abort', 'IDBTransaction', 'The transaction has finished.');
      idbAbort(t, null);
    }
    [$$eventParent]() { return idbS(this).db; }
  }
  handlerAttributes(IDBTransaction, ['abort', 'complete', 'error'], idbHandlers);
  function idbNewTx(db, scope, mode, durability) {
    const c = idbS(db);
    const t = { db, dbName: c.name, scope, mode, durability, requests: [], active: true, started: false, finished: false, aborting: false,
      pendingSteps: 0, undo: [], stores: new Map(), error: null, metaBefore: undefined, onDone: null };
    if (mode !== 'readonly') {
      const m = idbMeta(c.name);
      t.metaBefore = m === null ? null : JSON.stringify(m);
    }
    t.tx = idbMake(IDBTransaction, t);
    c.transactions.add(t.tx);
    idbTxQueue.push(t);
    idbPump();
    return t;
  }
  function idbCheckActive(t, what, iface) {
    if (t.commitRequested && !t.finished) throw idbErr('InvalidStateError', what, iface, 'The transaction is finished.');
    if (t.finished || !t.active) throw idbErr('TransactionInactiveError', what, iface, 'The transaction is not active.');
  }

  // ---- object stores ----
  function idbStoreMeta(s, what, iface = 'IDBObjectStore') {
    const m = idbMeta(s.t.dbName);
    const sm = m && m.stores[s.name];
    if (s.deleted || !sm) throw idbErr('InvalidStateError', what, iface, 'The object store has been deleted.');
    return sm;
  }
  function idbWritable(s, what, iface = 'IDBObjectStore') {
    idbStoreMeta(s, what, iface);
    idbCheckActive(s.t, what, iface);
    if (s.t.mode === 'readonly') throw idbErr('ReadOnlyError', what, iface, 'The transaction is read-only.');
  }
  // Removes a record and its index entries.
  function idbRemoveRecord(t, storeName, sm, k, v) {
    for (const [iname, idx] of Object.entries(sm.indexes)) {
      for (const ik of idbIndexKeys(idx, idbUnval(v))) {
        const e = ik + k;
        idbDel(t, idbIndexTable(storeName, iname), e, e, false, false);
      }
    }
  }
  // §5.4 "store a record into an object store".
  function idbStore(t, storeName, value, keyEnc, noOverwrite) {
    const m = idbMeta(t.dbName);
    const sm = m.stores[storeName];
    let key = keyEnc;
    if (key === null) {
      if (sm.current > 9007199254740992) throw new DOMException('Unable to generate a key.', 'ConstraintError');
      const n = sm.current;
      sm.current = n + 1;
      idbSaveMeta(t.dbName, m);
      key = idbEnc(n);
      if (sm.keyPath !== null) idbInject(value, sm.keyPath, n);
    } else if (sm.autoIncrement && key[0] === '1') {
      const n = idbKey(key);
      if (n >= sm.current) { sm.current = Math.min(Math.floor(n) + 1, 9007199254740993); idbSaveMeta(t.dbName, m); }
    }
    const table = idbStoreTable(storeName);
    const old = IDBH('idbGet', t.dbName, table, key);
    if (old !== null && old !== undefined && noOverwrite) throw new DOMException('Key already exists in the object store.', 'ConstraintError');
    const entries = [];
    for (const [iname, idx] of Object.entries(sm.indexes)) {
      for (const ik of idbIndexKeys(idx, value)) {
        if (idx.unique) {
          const hit = idbPairs(IDBH('idbScan', t.dbName, idbIndexTable(storeName, iname), ik, ik + '~', false, true, false, 1));
          if (hit.length && idbSplit(hit[0][0])[1] !== key) throw new DOMException(`Unable to add key to index '${iname}': at least one key does not satisfy the uniqueness requirements.`, 'ConstraintError');
        }
        entries.push([iname, ik]);
      }
    }
    if (old !== null && old !== undefined) idbRemoveRecord(t, storeName, sm, key, old);
    idbPut(t, table, key, idbVal(value));
    for (const [iname, ik] of entries) idbPut(t, idbIndexTable(storeName, iname), ik + key, '');
    return idbKey(key);
  }
  function idbAddOrPut(s, value, key, noOverwrite) {
    const what = noOverwrite ? 'add' : 'put';
    const sm = idbStoreMeta(s, what);
    idbCheckActive(s.t, what, 'IDBObjectStore');
    if (s.t.mode === 'readonly') throw idbErr('ReadOnlyError', what, 'IDBObjectStore', 'The transaction is read-only.');
    if (sm.keyPath !== null && key !== undefined) throw idbErr('DataError', what, 'IDBObjectStore', 'The object store uses in-line keys and the key parameter was provided.');
    if (sm.keyPath === null && !sm.autoIncrement && key === undefined) throw idbErr('DataError', what, 'IDBObjectStore', 'The object store uses out-of-line keys and has no key generator and the key parameter was not provided.');
    let enc = null;
    if (key !== undefined) enc = idbKeyOrThrow(key, what, 'IDBObjectStore');
    let clone;
    try { clone = idbUnval(idbVal(value)); } catch (e) {
      throw idbErr('DataCloneError', what, 'IDBObjectStore', 'The object could not be cloned.');
    }
    if (sm.keyPath !== null) {
      const k = idbEval(clone, sm.keyPath);
      if (k === IDB_FAIL) {
        if (!sm.autoIncrement) throw idbErr('DataError', what, 'IDBObjectStore', "Evaluating the object store's key path did not yield a value.");
        if (!idbCanInject(clone, sm.keyPath)) throw idbErr('DataError', what, 'IDBObjectStore', "A generated key could not be inserted into the value.");
      } else {
        enc = idbEnc(k);
        if (enc === null) throw idbErr('DataError', what, 'IDBObjectStore', "Evaluating the object store's key path yielded a value that is not a valid key.");
      }
    }
    const t = s.t, name = s.name;
    return idbQueue(t, idbRequest(s, t.tx), () => idbStore(t, name, clone, enc, noOverwrite));
  }
  // Reads `count` records of a store or index range (0: all).
  function idbRead(s, range, count, index) {
    const t = s.t;
    if (!index) return idbPairs(IDBH('idbScan', t.dbName, idbStoreTable(s.name), ...idbArgs(range), false, count));
    const entries = idbPairs(IDBH('idbScan', t.dbName, idbIndexTable(s.name, index), ...idbIndexArgs(range), false, count));
    return entries.map(([e]) => {
      const [ik, pk] = idbSplit(e);
      return [pk, IDBH('idbGet', t.dbName, idbStoreTable(s.name), pk), ik];
    });
  }
  function idbCount(a) {
    const n = Number(a);
    if (a === undefined) return 0;
    if (!Number.isFinite(n) || n < 0 || n > 4294967295) throw new TypeError(`Value is outside the 'unsigned long' value range.`);
    return Math.floor(n);
  }

  class IDBObjectStore {
    constructor() { throw new TypeError('Illegal constructor'); }
    get name() { return idbS(this).name; }
    set name(v) {
      const s = idbS(this);
      v = String(v);
      idbStoreMeta(s, 'name');
      if (s.t.mode !== 'versionchange') throw new DOMException("Failed to set the 'name' property on 'IDBObjectStore': The database is not running a version change transaction.", 'InvalidStateError');
      idbCheckActive(s.t, 'name', 'IDBObjectStore');
      if (v === s.name) return;
      const m = idbMeta(s.t.dbName);
      if (m.stores[v]) throw new DOMException("Failed to set the 'name' property on 'IDBObjectStore': An object store with the specified name already exists.", 'ConstraintError');
      const old = s.name;
      m.stores[v] = m.stores[old];
      delete m.stores[old];
      IDBH('idbRenameTable', s.t.dbName, idbStoreTable(old), idbStoreTable(v));
      for (const iname of Object.keys(m.stores[v].indexes)) IDBH('idbRenameTable', s.t.dbName, idbIndexTable(old, iname), idbIndexTable(v, iname));
      idbSaveMeta(s.t.dbName, m);
      const t = s.t, db = t.dbName;
      t.undo.push(() => {
        IDBH('idbRenameTable', db, idbStoreTable(v), idbStoreTable(old));
        for (const iname of Object.keys((idbMeta(db) && idbMeta(db).stores[v] || { indexes: {} }).indexes)) IDBH('idbRenameTable', db, idbIndexTable(v, iname), idbIndexTable(old, iname));
      });
      t.stores.delete(old);
      t.stores.set(v, this);
      s.name = v;
    }
    get keyPath() { const s = idbS(this); const sm = idbStoreMeta(s, 'keyPath'); if (!('kp' in s)) s.kp = Array.isArray(sm.keyPath) ? [...sm.keyPath] : sm.keyPath; return s.kp; }
    get indexNames() { const s = idbS(this); return idbNames(Object.keys(idbStoreMeta(s, 'indexNames').indexes)); }
    get transaction() { return idbS(this).t.tx; }
    get autoIncrement() { return idbStoreMeta(idbS(this), 'autoIncrement').autoIncrement; }
    put(value, key) { idbArgc(arguments.length, 1, 'put', 'IDBObjectStore'); return idbAddOrPut(idbS(this), value, key, false); }
    add(value, key) { idbArgc(arguments.length, 1, 'add', 'IDBObjectStore'); return idbAddOrPut(idbS(this), value, key, true); }
    delete(query) {
      const s = idbS(this);
      idbWritable(s, 'delete'); idbArgc(arguments.length, 1, 'delete', 'IDBObjectStore');
      const r = idbQuery(query, 'delete', 'IDBObjectStore', false);
      const t = s.t, name = s.name;
      return idbQueue(t, idbRequest(this, t.tx), () => {
        const sm = idbMeta(t.dbName).stores[name];
        for (const [k, v] of idbPairs(IDBH('idbScan', t.dbName, idbStoreTable(name), ...idbArgs(r), false, 0))) idbRemoveRecord(t, name, sm, k, v);
        idbDel(t, idbStoreTable(name), ...idbArgs(r));
        return undefined;
      });
    }
    clear() {
      const s = idbS(this);
      idbWritable(s, 'clear');
      const t = s.t, name = s.name;
      return idbQueue(t, idbRequest(this, t.tx), () => {
        const sm = idbMeta(t.dbName).stores[name];
        idbDel(t, idbStoreTable(name), null, null, false, false);
        for (const iname of Object.keys(sm.indexes)) idbDel(t, idbIndexTable(name, iname), null, null, false, false);
        return undefined;
      });
    }
    get(query) { idbArgc(arguments.length, 1, 'get', 'IDBObjectStore'); return idbGetLike(this, 'get', query, false); }
    getKey(query) { idbArgc(arguments.length, 1, 'getKey', 'IDBObjectStore'); return idbGetLike(this, 'getKey', query, true); }
    getAll(query, count) { return idbGetAllLike(this, 'getAll', query, count, false, null); }
    getAllKeys(query, count) { return idbGetAllLike(this, 'getAllKeys', query, count, true, null); }
    count(query) { return idbCountLike(this, query, null); }
    openCursor(query, direction = 'next') { return idbOpenCursor(this, 'openCursor', query, direction, false, null); }
    openKeyCursor(query, direction = 'next') { return idbOpenCursor(this, 'openKeyCursor', query, direction, true, null); }
    index(name) {
      idbArgc(arguments.length, 1, 'index', 'IDBObjectStore');
      const s = idbS(this);
      const sm = idbStoreMeta(s, 'index');
      if (s.t.finished) throw idbErr('InvalidStateError', 'index', 'IDBObjectStore', 'The transaction has finished.');
      name = String(name);
      if (!sm.indexes[name]) throw idbErr('NotFoundError', 'index', 'IDBObjectStore', 'The specified index was not found.');
      let i = s.indexes.get(name);
      if (!i) s.indexes.set(name, (i = idbMake(IDBIndex, { store: this, s, name, deleted: false })));
      return i;
    }
    createIndex(name, keyPath, options = {}) {
      idbArgc(arguments.length, 2, 'createIndex', 'IDBObjectStore');
      const s = idbS(this);
      name = String(name);
      keyPath = idbPathOf(keyPath);
      if (s.t.mode !== 'versionchange') throw idbErr('InvalidStateError', 'createIndex', 'IDBObjectStore', 'The database is not running a version change transaction.');
      const sm = idbStoreMeta(s, 'createIndex');
      idbCheckActive(s.t, 'createIndex', 'IDBObjectStore');
      if (sm.indexes[name]) throw idbErr('ConstraintError', 'createIndex', 'IDBObjectStore', `An index with the specified name already exists.`);
      if (!idbValidPath(keyPath)) throw idbErr('SyntaxError', 'createIndex', 'IDBObjectStore', 'The keyPath argument contains an invalid key path.');
      const unique = !!(options && options.unique), multiEntry = !!(options && options.multiEntry);
      if (multiEntry && Array.isArray(keyPath)) throw idbErr('InvalidAccessError', 'createIndex', 'IDBObjectStore', 'The keyPath argument was an array and the multiEntry option is true.');
      const m = idbMeta(s.t.dbName);
      const idx = { keyPath, unique, multiEntry };
      sm.indexes[name] = idx;
      idbSaveMeta(s.t.dbName, m);
      // The index over the records already stored (§5.4); a duplicate in a
      // unique index aborts the upgrade with ConstraintError.
      const t = s.t, table = idbIndexTable(s.name, name);
      let clash = false;
      for (const [k, v] of idbPairs(IDBH('idbScan', t.dbName, idbStoreTable(s.name), null, null, false, false, false, 0))) {
        for (const ik of idbIndexKeys(idx, idbUnval(v))) {
          if (unique && idbPairs(IDBH('idbScan', t.dbName, table, ik, ik + '~', false, true, false, 1)).length) clash = true;
          idbPut(t, table, ik + k, '');
        }
      }
      t.undo.push(() => IDBH('idbDropTable', t.dbName, table));
      if (clash) idbTask(() => idbAbort(t, new DOMException('Unable to add key to index: at least one key does not satisfy the uniqueness requirements.', 'ConstraintError')));
      return this.index(name);
    }
    deleteIndex(name) {
      idbArgc(arguments.length, 1, 'deleteIndex', 'IDBObjectStore');
      const s = idbS(this);
      name = String(name);
      if (s.t.mode !== 'versionchange') throw idbErr('InvalidStateError', 'deleteIndex', 'IDBObjectStore', 'The database is not running a version change transaction.');
      const sm = idbStoreMeta(s, 'deleteIndex');
      idbCheckActive(s.t, 'deleteIndex', 'IDBObjectStore');
      if (!sm.indexes[name]) throw idbErr('NotFoundError', 'deleteIndex', 'IDBObjectStore', 'The specified index was not found.');
      const m = idbMeta(s.t.dbName);
      delete sm.indexes[name];
      idbSaveMeta(s.t.dbName, m);
      idbDel(s.t, idbIndexTable(s.name, name), null, null, false, false);
      const i = s.indexes.get(name);
      if (i) { idbS(i).deleted = true; s.indexes.delete(name); }
    }
  }
  function idbSourceCheck(src, what) {
    const iface = src instanceof IDBIndex ? 'IDBIndex' : 'IDBObjectStore';
    if (src instanceof IDBIndex) {
      const i = idbS(src);
      const sm = idbStoreMeta(i.s, what, iface);
      if (i.deleted || !sm.indexes[i.name]) throw idbErr('InvalidStateError', what, iface, 'The index or its object store has been deleted.');
      idbCheckActive(i.s.t, what, iface);
      return { s: i.s, index: i.name, iface };
    }
    const s = idbS(src);
    idbStoreMeta(s, what, iface);
    idbCheckActive(s.t, what, iface);
    return { s, index: null, iface };
  }
  function idbGetLike(src, what, query, keyOnly) {
    const { s, index, iface } = idbSourceCheck(src, what);
    const r = idbQuery(query, what, iface, false);
    return idbQueue(s.t, idbRequest(src, s.t.tx), () => {
      const hit = idbRead(s, r, 1, index)[0];
      if (!hit) return undefined;
      return keyOnly ? idbKey(hit[0]) : idbUnval(hit[1]);
    });
  }
  function idbGetAllLike(src, what, query, count, keyOnly) {
    const { s, index, iface } = idbSourceCheck(src, what);
    const r = idbQuery(query, what, iface, true);
    const n = idbCount(count);
    return idbQueue(s.t, idbRequest(src, s.t.tx), () => idbRead(s, r, n, index).map(([k, v]) => (keyOnly ? idbKey(k) : idbUnval(v))));
  }
  function idbCountLike(src, query) {
    const { s, index, iface } = idbSourceCheck(src, 'count');
    const r = idbQuery(query, 'count', iface, true);
    return idbQueue(s.t, idbRequest(src, s.t.tx), () => (index
      ? IDBH('idbCount', s.t.dbName, idbIndexTable(s.name, index), ...idbIndexArgs(r))
      : IDBH('idbCount', s.t.dbName, idbStoreTable(s.name), ...idbArgs(r))));
  }

  class IDBIndex {
    constructor() { throw new TypeError('Illegal constructor'); }
    get name() { return idbS(this).name; }
    get objectStore() { return idbS(this).store; }
    get keyPath() { const i = idbS(this); const m = idbStoreMeta(i.s, 'keyPath', 'IDBIndex').indexes[i.name]; if (!('kp' in i)) i.kp = Array.isArray(m.keyPath) ? [...m.keyPath] : m.keyPath; return i.kp; }
    get multiEntry() { const i = idbS(this); return idbStoreMeta(i.s, 'multiEntry', 'IDBIndex').indexes[i.name].multiEntry; }
    get unique() { const i = idbS(this); return idbStoreMeta(i.s, 'unique', 'IDBIndex').indexes[i.name].unique; }
    get(query) { idbArgc(arguments.length, 1, 'get', 'IDBIndex'); return idbGetLike(this, 'get', query, false); }
    getKey(query) { idbArgc(arguments.length, 1, 'getKey', 'IDBIndex'); return idbGetLike(this, 'getKey', query, true); }
    getAll(query, count) { return idbGetAllLike(this, 'getAll', query, count, false); }
    getAllKeys(query, count) { return idbGetAllLike(this, 'getAllKeys', query, count, true); }
    count(query) { return idbCountLike(this, query); }
    openCursor(query, direction = 'next') { return idbOpenCursor(this, 'openCursor', query, direction, false); }
    openKeyCursor(query, direction = 'next') { return idbOpenCursor(this, 'openKeyCursor', query, direction, true); }
  }

  // ---- cursors (§4.8, §5.6.12 "iterate a cursor") ----
  const IDB_DIRECTIONS = ['next', 'nextunique', 'prev', 'prevunique'];
  class IDBCursor {
    constructor() { throw new TypeError('Illegal constructor'); }
    get source() { return idbS(this).source; }
    get direction() { return idbS(this).direction; }
    get key() { const c = idbS(this); return c.key; }
    get primaryKey() { const c = idbS(this); return c.primaryKey; }
    get request() { return idbS(this).req; }
    advance(count) {
      idbArgc(arguments.length, 1, 'advance', 'IDBCursor');
      const n = Number(count);
      if (!Number.isFinite(n) || n < 0 || n > 4294967295) throw new TypeError("Failed to execute 'advance' on 'IDBCursor': Value is outside the 'unsigned long' value range.");
      if (Math.floor(n) === 0) throw new TypeError("Failed to execute 'advance' on 'IDBCursor': A count argument with value 0 (zero) was supplied, must be greater than 0.");
      idbCursorGo(this, 'advance', Math.floor(n), null, null);
    }
    continue(key) {
      const c = idbS(this);
      let target = null;
      if (key !== undefined) {
        target = idbKeyOrThrow(key, 'continue', 'IDBCursor');
        const fwd = c.direction.startsWith('next');
        if (c.gotValue && c.keyEnc !== null && (fwd ? target <= c.keyEnc : target >= c.keyEnc)) {
          throw idbErr('DataError', 'continue', 'IDBCursor', 'The parameter is less than or equal to this cursor\'s position.');
        }
      }
      idbCursorGo(this, 'continue', 1, target, null);
    }
    continuePrimaryKey(key, primaryKey) {
      idbArgc(arguments.length, 2, 'continuePrimaryKey', 'IDBCursor');
      const c = idbS(this);
      if (!c.index) throw idbErr('InvalidAccessError', 'continuePrimaryKey', 'IDBCursor', "The cursor's source is not an index.");
      if (c.direction.endsWith('unique')) throw idbErr('InvalidAccessError', 'continuePrimaryKey', 'IDBCursor', "The cursor's direction is not 'next' or 'prev'.");
      const k = idbKeyOrThrow(key, 'continuePrimaryKey', 'IDBCursor'), p = idbKeyOrThrow(primaryKey, 'continuePrimaryKey', 'IDBCursor');
      idbCursorGo(this, 'continuePrimaryKey', 1, k, p);
    }
    update(value) {
      idbArgc(arguments.length, 1, 'update', 'IDBCursor');
      const c = idbS(this);
      const s = c.s;
      idbStoreMeta(s, 'update', 'IDBCursor');
      idbCheckActive(s.t, 'update', 'IDBCursor');
      if (s.t.mode === 'readonly') throw idbErr('ReadOnlyError', 'update', 'IDBCursor', 'The record may not be updated inside a read-only transaction.');
      if (!c.gotValue || c.keyOnly) throw idbErr('InvalidStateError', 'update', 'IDBCursor', c.keyOnly ? 'The cursor is a key cursor.' : 'The cursor is being iterated or has iterated past its end.');
      let clone;
      try { clone = idbUnval(idbVal(value)); } catch (e) { throw idbErr('DataCloneError', 'update', 'IDBCursor', 'The object could not be cloned.'); }
      const sm = idbMeta(s.t.dbName).stores[s.name];
      if (sm.keyPath !== null) {
        const k = idbEval(clone, sm.keyPath);
        if (k === IDB_FAIL || idbEnc(k) !== c.pkEnc) throw idbErr('DataError', 'update', 'IDBCursor', "The effective object store of this cursor uses in-line keys and evaluating the key path of the value parameter results in a different value than the cursor's effective key.");
      }
      const t = s.t, name = s.name, pk = c.pkEnc;
      return idbQueue(t, idbRequest(this, t.tx), () => idbStore(t, name, clone, pk, false));
    }
    delete() {
      const c = idbS(this);
      const s = c.s;
      idbStoreMeta(s, 'delete', 'IDBCursor');
      idbCheckActive(s.t, 'delete', 'IDBCursor');
      if (s.t.mode === 'readonly') throw idbErr('ReadOnlyError', 'delete', 'IDBCursor', 'The record may not be deleted inside a read-only transaction.');
      if (!c.gotValue || c.keyOnly) throw idbErr('InvalidStateError', 'delete', 'IDBCursor', c.keyOnly ? 'The cursor is a key cursor.' : 'The cursor is being iterated or has iterated past its end.');
      const t = s.t, name = s.name, pk = c.pkEnc;
      return idbQueue(t, idbRequest(this, t.tx), () => {
        const sm = idbMeta(t.dbName).stores[name];
        const v = IDBH('idbGet', t.dbName, idbStoreTable(name), pk);
        if (v !== null && v !== undefined) idbRemoveRecord(t, name, sm, pk, v);
        idbDel(t, idbStoreTable(name), pk, pk, false, false);
        return undefined;
      });
    }
  }
  class IDBCursorWithValue extends IDBCursor {
    get value() { return idbS(this).value; }
  }
  // Bound helpers over encoded strings: the tighter of two lower or upper
  // bounds ({ k, open }; k null is unbounded).
  const idbMaxLo = (a, b) => (a.k === null ? b : b.k === null ? a : a.k > b.k ? a : b.k > a.k ? b : { k: a.k, open: a.open || b.open });
  const idbMinHi = (a, b) => (a.k === null ? b : b.k === null ? a : a.k < b.k ? a : b.k < a.k ? b : { k: a.k, open: a.open || b.open });
  // The next record or index entry in the cursor's direction from its
  // position (or from `targetLo`/`targetHi`), within its range.
  function idbCursorFind(c, from) {
    const t = c.s.t;
    const table = c.index ? idbIndexTable(c.s.name, c.index) : idbStoreTable(c.s.name);
    const [rlo, rhi, rloOpen, rhiOpen] = c.index ? idbIndexArgs(c.range) : idbArgs(c.range);
    let lo = { k: rlo, open: rloOpen }, hi = { k: rhi, open: rhiOpen };
    const fwd = c.direction.startsWith('next');
    if (from) { if (fwd) lo = idbMaxLo(lo, from); else hi = idbMinHi(hi, from); }
    const hit = idbPairs(IDBH('idbScan', t.dbName, table, lo.k, hi.k, lo.k !== null && lo.open, hi.k !== null && hi.open, !fwd, 1))[0];
    if (!hit || c.direction !== 'prevunique' || !c.index) return hit || null;
    // prevunique: the first entry (lowest primary key) of that index key.
    const ik = idbSplit(hit[0])[0];
    return idbPairs(IDBH('idbScan', t.dbName, table, ik, ik + '~', false, true, false, 1))[0] || null;
  }
  function idbCursorSet(c, hit) {
    if (!hit) {
      c.gotValue = false;
      c.keyEnc = c.pkEnc = c.pos = null;
      c.key = c.primaryKey = c.value = undefined;
      return null;
    }
    const [e] = hit;
    c.pos = e;
    if (c.index) {
      const [ik, pk] = idbSplit(e);
      c.keyEnc = ik;
      c.pkEnc = pk;
      if (!c.keyOnly) {
        const v = IDBH('idbGet', c.s.t.dbName, idbStoreTable(c.s.name), pk);
        c.value = v === null || v === undefined ? undefined : idbUnval(v);
      }
    } else {
      c.keyEnc = c.pkEnc = e;
      if (!c.keyOnly) c.value = idbUnval(hit[1]);
    }
    c.key = idbKey(c.keyEnc);
    c.primaryKey = idbKey(c.pkEnc);
    c.gotValue = true;
    return c.cursor;
  }
  // One step from the current position, in the cursor's direction.
  function idbCursorStep(c, target, targetPk) {
    const fwd = c.direction.startsWith('next');
    const unique = c.direction.endsWith('unique');
    let from = null;
    if (target !== null && c.index) {
      if (targetPk !== null) from = fwd ? { k: target + targetPk, open: false } : { k: target + targetPk, open: false };
      else from = fwd ? { k: target, open: false } : { k: target + '~', open: true };
    } else if (target !== null) {
      from = { k: target, open: false };
    } else if (c.pos !== null) {
      if (c.index && unique) from = fwd ? { k: c.keyEnc + '~', open: false } : { k: c.keyEnc, open: true };
      else from = { k: c.pos, open: true };
    }
    return idbCursorFind(c, from);
  }
  function idbOpenCursor(src, what, query, direction, keyOnly) {
    const { s, index, iface } = idbSourceCheck(src, what);
    const r = idbQuery(query, what, iface, true);
    direction = String(direction);
    if (!IDB_DIRECTIONS.includes(direction)) throw new TypeError(`Failed to execute '${what}' on '${iface}': The provided value '${direction}' is not a valid enum value of type IDBCursorDirection.`);
    const c = { s, index, source: src, direction, range: r, keyOnly, pos: null, keyEnc: null, pkEnc: null, key: undefined, primaryKey: undefined, value: undefined, gotValue: false };
    c.cursor = idbMake(keyOnly ? IDBCursor : IDBCursorWithValue, c);
    c.req = idbRequest(src, s.t.tx);
    return idbQueue(s.t, c.req, () => idbCursorSet(c, idbCursorStep(c, null, null)));
  }
  function idbCursorGo(cursor, what, count, target, targetPk) {
    const c = idbS(cursor);
    const s = c.s;
    idbStoreMeta(s, what, 'IDBCursor');
    idbCheckActive(s.t, what, 'IDBCursor');
    if (!c.gotValue) throw idbErr('InvalidStateError', what, 'IDBCursor', 'The cursor is being iterated or has iterated past its end.');
    c.gotValue = false;
    const rs = idbS(c.req);
    rs.done = false;
    idbQueue(s.t, c.req, () => {
      let hit = null;
      for (let i = 0; i < count; i++) {
        hit = idbCursorStep(c, i === 0 ? target : null, i === 0 ? targetPk : null);
        if (!hit) break;
        idbCursorSet(c, hit);
      }
      return idbCursorSet(c, hit);
    });
  }

  // ---- connections ----
  class IDBDatabase extends EventTarget {
    constructor() { throw new TypeError('Illegal constructor'); }
    get name() { return idbS(this).name; }
    get version() { return idbS(this).version; }
    get objectStoreNames() {
      const c = idbS(this);
      const m = idbMeta(c.name);
      return idbNames(m ? Object.keys(m.stores) : []);
    }
    close() {
      const c = idbS(this);
      c.closePending = true;
      idbMaybeClose(this);
    }
    transaction(names, mode = 'readonly', options = {}) {
      idbArgc(arguments.length, 1, 'transaction', 'IDBDatabase');
      const c = idbS(this);
      mode = String(mode);
      if (mode !== 'readonly' && mode !== 'readwrite') throw new TypeError(`Failed to execute 'transaction' on 'IDBDatabase': The provided value '${mode}' is not a valid enum value of type IDBTransactionMode.`);
      if (c.upgrade && !c.upgrade.finished) throw idbErr('InvalidStateError', 'transaction', 'IDBDatabase', 'A version change transaction is running.');
      if (c.closePending) throw idbErr('InvalidStateError', 'transaction', 'IDBDatabase', 'The database connection is closing.');
      const list = typeof names === 'string' ? [names] : [...names].map(String);
      const scope = [...new Set(list)].sort();
      const m = idbMeta(c.name);
      for (const n of scope) if (!m || !m.stores[n]) throw idbErr('NotFoundError', 'transaction', 'IDBDatabase', 'One of the specified object stores was not found.');
      if (!scope.length) throw idbErr('InvalidAccessError', 'transaction', 'IDBDatabase', 'The transaction scope may not be empty.');
      const durability = options && ['default', 'strict', 'relaxed'].includes(options.durability) ? options.durability : 'default';
      return idbNewTx(this, scope, mode, durability).tx;
    }
    createObjectStore(name, options = {}) {
      idbArgc(arguments.length, 1, 'createObjectStore', 'IDBDatabase');
      const c = idbS(this);
      name = String(name);
      const t = c.upgrade;
      if (!t || t.finished) throw idbErr('InvalidStateError', 'createObjectStore', 'IDBDatabase', 'The database is not running a version change transaction.');
      idbCheckActive(t, 'createObjectStore', 'IDBDatabase');
      const keyPath = options && options.keyPath !== undefined ? idbPathOf(options.keyPath) : null;
      const autoIncrement = !!(options && options.autoIncrement);
      if (keyPath !== null && !idbValidPath(keyPath)) throw idbErr('SyntaxError', 'createObjectStore', 'IDBDatabase', 'The keyPath option is not a valid key path.');
      const m = idbMeta(c.name);
      if (m.stores[name]) throw idbErr('ConstraintError', 'createObjectStore', 'IDBDatabase', 'An object store with the specified name already exists.');
      if (autoIncrement && (keyPath === '' || Array.isArray(keyPath))) throw idbErr('InvalidAccessError', 'createObjectStore', 'IDBDatabase', 'The autoIncrement option was set but the keyPath option was empty or an array.');
      m.stores[name] = { keyPath, autoIncrement, current: 1, indexes: {} };
      idbSaveMeta(c.name, m);
      const db = c.name;
      t.undo.push(() => IDBH('idbDropTable', db, idbStoreTable(name)));
      return t.tx.objectStore(name);
    }
    deleteObjectStore(name) {
      idbArgc(arguments.length, 1, 'deleteObjectStore', 'IDBDatabase');
      const c = idbS(this);
      name = String(name);
      const t = c.upgrade;
      if (!t || t.finished) throw idbErr('InvalidStateError', 'deleteObjectStore', 'IDBDatabase', 'The database is not running a version change transaction.');
      idbCheckActive(t, 'deleteObjectStore', 'IDBDatabase');
      const m = idbMeta(c.name);
      const sm = m.stores[name];
      if (!sm) throw idbErr('NotFoundError', 'deleteObjectStore', 'IDBDatabase', 'The specified object store was not found.');
      idbDel(t, idbStoreTable(name), null, null, false, false);
      for (const iname of Object.keys(sm.indexes)) idbDel(t, idbIndexTable(name, iname), null, null, false, false);
      delete m.stores[name];
      idbSaveMeta(c.name, m);
      const s = t.stores.get(name);
      if (s) { idbS(s).deleted = true; t.stores.delete(name); }
    }
  }
  handlerAttributes(IDBDatabase, ['abort', 'close', 'error', 'versionchange'], idbHandlers);
  function idbMaybeClose(db) {
    const c = idbS(db);
    if (!c.closePending || c.closed || c.transactions.size) return;
    c.closed = true;
    const set = idbConnections.get(c.name);
    if (set) set.delete(db);
    for (const f of idbWaiters.splice(0)) f();
  }
  const idbWaiters = [];
  // Fires versionchange at this context's other open connections, then
  // waits until they have closed, firing blocked at `req` if any is left.
  function idbAwaitOthers(name, except, oldVersion, newVersion, req, then) {
    const others = [...(idbConnections.get(name) || [])].filter((d) => d !== except && !idbS(d).closePending);
    for (const d of others) {
      if (!idbS(d).closePending) idbFire(d, new IDBVersionChangeEvent('versionchange', { oldVersion, newVersion }));
    }
    const open = () => [...(idbConnections.get(name) || [])].some((d) => d !== except && !idbS(d).closed);
    if (!open()) { then(); return; }
    idbFire(req, new IDBVersionChangeEvent('blocked', { oldVersion, newVersion }));
    const wait = () => { if (open()) idbWaiters.push(() => idbTask(wait)); else then(); };
    wait();
  }
  function idbOpenFinish(req, ok, result, error) {
    const rs = idbS(req);
    rs.done = true;
    rs.transaction = null;
    rs.result = ok ? result : undefined;
    rs.error = ok ? null : error;
    idbFire(req, ok ? new Event('success') : new Event('error', { bubbles: true, cancelable: true }));
  }

  class IDBFactory {
    constructor() { throw new TypeError('Illegal constructor'); }
    open(name, version) {
      idbArgc(arguments.length, 1, 'open', 'IDBFactory');
      name = String(name);
      if (version !== undefined) {
        const v = Number(version);
        if (!Number.isFinite(v) || v < 1 || v > 9007199254740991) throw new TypeError(`Failed to execute 'open' on 'IDBFactory': Value is outside the 'unsigned long long' value range.`);
        version = Math.floor(v);
      }
      if (idbOrigin() === 'null') throw idbErr('SecurityError', 'open', 'IDBFactory', 'access to the Indexed Database API is denied in this context.');
      const req = idbRequest(null, null, IDBOpenDBRequest);
      idbTask(() => {
        const m = idbMeta(name, true);
        const oldVersion = m ? m.version : 0;
        const want = version === undefined ? (m ? m.version : 1) : version;
        if (want < oldVersion) {
          idbOpenFinish(req, false, undefined, new DOMException(`The requested version (${want}) is less than the existing version (${oldVersion}).`, 'VersionError'));
          return;
        }
        const db = idbMake(IDBDatabase, { name, version: oldVersion, closePending: false, closed: false, transactions: new Set(), upgrade: null });
        if (!idbConnections.has(name)) idbConnections.set(name, new Set());
        idbConnections.get(name).add(db);
        if (want === oldVersion) { idbS(db).version = want; idbOpenFinish(req, true, db, null); return; }
        idbAwaitOthers(name, db, oldVersion, want, req, () => {
          // §5.7 "run an upgrade transaction".
          const c = idbS(db);
          const before = idbMeta(name, true);
          const nm = before ? JSON.parse(JSON.stringify(before)) : { version: 0, stores: {} };
          nm.version = want;
          const t = idbNewTx(db, [], 'versionchange', 'default');
          t.metaBefore = before === null ? null : JSON.stringify(before);
          idbSaveMeta(name, nm);
          c.version = want;
          c.upgrade = t;
          t.started = true;
          const rs = idbS(req);
          rs.done = true;
          rs.result = db;
          rs.transaction = t.tx;
          t.onDone = (committed) => {
            c.upgrade = null;
            if (committed) {
              if (c.closePending) idbOpenFinish(req, false, undefined, new DOMException('The connection was closed.', 'AbortError'));
              else idbOpenFinish(req, true, db, null);
            } else {
              c.version = oldVersion;
              c.closePending = true;
              idbMaybeClose(db);
              idbOpenFinish(req, false, undefined, new DOMException('Version change transaction was aborted in upgradeneeded event handler.', 'AbortError'));
            }
          };
          t.active = true;
          const threw = idbFire(req, new IDBVersionChangeEvent('upgradeneeded', { oldVersion, newVersion: want }));
          if (threw && !t.finished) idbAbort(t, new DOMException('Uncaught exception in event handler.', 'AbortError'));
          else if (!t.finished) { t.pendingSteps++; idbTask(() => { t.pendingSteps--; idbStep(t); }); }
        });
      });
      return req;
    }
    deleteDatabase(name) {
      idbArgc(arguments.length, 1, 'deleteDatabase', 'IDBFactory');
      name = String(name);
      if (idbOrigin() === 'null') throw idbErr('SecurityError', 'deleteDatabase', 'IDBFactory', 'access to the Indexed Database API is denied in this context.');
      const req = idbRequest(null, null, IDBOpenDBRequest);
      idbTask(() => {
        const m = idbMeta(name, true);
        const oldVersion = m ? m.version : 0;
        idbAwaitOthers(name, null, oldVersion, null, req, () => {
          if (m) IDBH('idbDeleteDatabase', name);
          idbMetas.set(name, null);
          const rs = idbS(req);
          rs.done = true;
          rs.result = undefined;
          idbFire(req, new IDBVersionChangeEvent('success', { oldVersion, newVersion: null }));
        });
      });
      return req;
    }
    databases() {
      if (idbOrigin() === 'null') return Promise.reject(idbErr('SecurityError', 'databases', 'IDBFactory', 'access to the Indexed Database API is denied in this context.'));
      const flat = IDBH('idbDatabases', '');
      const out = [];
      for (let i = 0; i + 1 < flat.length; i += 2) {
        let v = 0;
        try { v = JSON.parse(flat[i + 1]).version; } catch (e) { /* unreadable metadata */ }
        out.push({ name: flat[i], version: v });
      }
      return Promise.resolve(out);
    }
    cmp(a, b) {
      if (!(this instanceof IDBFactory)) throw new TypeError('Illegal invocation');
      idbArgc(arguments.length, 2, 'cmp', 'IDBFactory');
      const x = idbKeyOrThrow(a, 'cmp', 'IDBFactory'), y = idbKeyOrThrow(b, 'cmp', 'IDBFactory');
      return x < y ? -1 : x > y ? 1 : 0;
    }
  }
  for (const C of [IDBRequest, IDBOpenDBRequest, IDBTransaction, IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBDatabase, IDBFactory, IDBKeyRange]) idl(C);
  const indexedDB = Object.create(IDBFactory.prototype);

  const props = {
    crypto, Crypto, SubtleCrypto, CryptoKey, DOMRect, DOMRectReadOnly, atob, btoa, Blob, File, FileReader, FormData, ErrorEvent, Worker, NodeList, RadioNodeList, HTMLCollection, HTMLFormControlsCollection, WebSocket, CloseEvent, EventSource, MediaSource, SourceBuffer, SourceBufferList, MediaCapabilities,
    window: g, self: g, top: joined ? parentWindow.top : framed ? parentWindow : g, parent: parentWindow, frames: g, globalThis: g, MessageEvent,
    MessageChannel, MessagePort, BroadcastChannel, MutationObserver, WebKitMutationObserver: MutationObserver, MutationRecord,
    NodeFilter, TreeWalker, NodeIterator, ResizeObserver, ResizeObserverEntry, ResizeObserverSize, IntersectionObserver, IntersectionObserverEntry,
    indexedDB, IDBFactory, IDBDatabase, IDBTransaction, IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBKeyRange, IDBRequest, IDBOpenDBRequest, IDBVersionChangeEvent, DOMStringList,
    customElements, CustomElementRegistry, HTMLUnknownElement, HTMLAllCollection, CDATASection, ProcessingInstruction,
    AnimationEvent, TransitionEvent, PageTransitionEvent, HashChangeEvent, PopStateEvent, StorageEvent, SubmitEvent, FormDataEvent, ToggleEvent,
    BeforeUnloadEvent, CompositionEvent, SecurityPolicyViolationEvent, GamepadEvent, DeviceOrientationEvent, DataTransfer, ClipboardEvent,
    WheelEvent, DragEvent, Touch, TouchEvent, ElementInternals, CustomStateSet, ShadowRoot, HTMLSlotElement, DOMImplementation,
    frameElement: joined ? joined.frameElement : null,
    name: H('windowName'),
    document, location, navigator, console, PromiseRejectionEvent, Performance, PerformanceEntry, PerformanceResourceTiming,
    PermissionsPolicy, FeaturePolicy: PermissionsPolicy, AnimationTimeline, DocumentTimeline, Animation, AnimationEffect, KeyframeEffect,
    AnimationPlaybackEvent, Storage, localStorage, sessionStorage, MimeType, Plugin, PluginArray, MimeTypeArray,
    Node, Element, HTMLElement, SVGElement, Text, Comment, CharacterData, DocumentFragment, DocumentType, Document,
    HTMLDocument, EventTarget, Event, CustomEvent, DOMTokenList,
    UIEvent, MouseEvent, PointerEvent, KeyboardEvent, InputEvent, FocusEvent, ProgressEvent, Range, Selection,
    getSelection: () => selection,
    DOMException, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, AbortSignal,
    ReadableStream, ReadableStreamDefaultReader, ReadableStreamDefaultController, WritableStream, WritableStreamDefaultWriter,
    WritableStreamDefaultController, TransformStream, TransformStreamDefaultController, ByteLengthQueuingStrategy, CountQueuingStrategy,
    TextEncoderStream, TextDecoderStream, CompressionStream, DecompressionStream,
    Headers, Request, Response, fetch, XMLHttpRequest, XMLHttpRequestEventTarget, XMLHttpRequestUpload,
    innerWidth: vw, innerHeight: vh, outerWidth: vw, outerHeight: vh, devicePixelRatio: H('devicePixelRatio'),
    scrollX: 0, scrollY: 0, pageXOffset: 0, pageYOffset: 0, screenX: 0, screenY: 0,
    screen: { width: vw, height: vh, availWidth: vw, availHeight: vh, colorDepth: 24, pixelDepth: 24 },
    history,
    performance,
    setTimeout: (fn, d, ...a) => addTimer(fn, d, a, false, true),
    setInterval: (fn, d, ...a) => addTimer(fn, d, a, true, true),
    clearTimeout: (id) => { timers.delete(id); },
    clearInterval: (id) => { timers.delete(id); },
    requestAnimationFrame: (fn) => { const id = ++rafSeq; const t = addTimer(() => { rafs.delete(id); fn(seen(vnow)); }, 16, [], false); const e = timers.get(t); if (e) e.frame = true; rafs.set(id, t); return id; },
    cancelAnimationFrame: (id) => { timers.delete(rafs.get(id)); rafs.delete(id); },
    requestIdleCallback: (fn) => addTimer(() => fn({ didTimeout: false, timeRemaining: () => 50 }), 1, [], false),
    cancelIdleCallback: (id) => { timers.delete(id); },
    queueMicrotask: (fn) => {
      if (typeof fn !== 'function') throw new TypeError("Failed to execute 'queueMicrotask' on 'Window': parameter 1 is not of type 'Function'.");
      nativeThen.call(resolvedPromise, () => { callReporting(fn, undefined, [], (e, at) => reportErrorOf(fn, e, at)); });
    },
    Image: function Image(w, h) {
      const img = document.createElement('img');
      if (w !== undefined) aSet(img, 'width', w);
      if (h !== undefined) aSet(img, 'height', h);
      return img;
    },
    Audio: function Audio(src) {
      const a = document.createElement('audio');
      aSet(a, 'preload', 'auto');
      if (src !== undefined) aSet(a, 'src', src);
      return a;
    },
    structuredClone: (v) => cloneFor("'structuredClone' on 'Window'", () => clone(v)),
    // CSSOM View §12: the viewport scrolls as the scrolling element does
    // (the root element; instant, `behavior` ignored); a frame's root
    // element scrolls its frame's viewport (ADR-0070).
    scrollTo(x, y) { const r = document.documentElement; if (r) r.scrollTo(x, y); },
    scroll(x, y) { const r = document.documentElement; if (r) r.scrollTo(x, y); },
    scrollBy(x, y) { const r = document.documentElement; if (r) r.scrollBy(x, y); },
    alert() {}, confirm: () => false, prompt: () => null,
    open: (...a) => openWindow(a[0], a[1], a[2]),
    focus() {}, blur() {}, print() { H('print'); },
    postMessage: postToSelf,
    getComputedStyle: (el) => {
      if (!isElementV(el)) throw new TypeError("Failed to execute 'getComputedStyle' on 'Window': parameter 1 is not of type 'Element'.");
      return computedFor(el);
    },
    matchMedia: (q) => {
      if (q === undefined) throw new TypeError("Failed to execute 'matchMedia' on 'Window': 1 argument required, but only 0 present.");
      const m = Object.create(MediaQueryList.prototype);
      mediaQueries.set(m, String(q));
      m.onchange = null;
      return m;
    },
    MediaQueryList, MediaQueryListEvent,
    CSS: {
      supports: () => true,
      escape: (s) => String(s).replace(/([^\w-])/g, '\\$1').replace(/^(\d)/, '\\3$1 '),
    },
  };
  for (const [k, v] of Object.entries(props)) {
    Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: k !== 'globalThis' });
  }
  // `window.name` names the navigable (HTML §7.3.1.7): setting it renames
  // it for targets, and for the window it is in when script opened that.
  if (!isWorker) {
    let windowName = String(props.name);
    Object.defineProperty(g, 'name', {
      get: () => windowName,
      set: (v) => { windowName = String(v); if (world && joined) world.renamed = true; H('setWindowName', windowName); },
      enumerable: true, configurable: true,
    });
  }
  // Every interface prototype has its name as Symbol.toStringTag (Web IDL
  // §3.7.3), so `Object.prototype.toString` says `[object HTMLDivElement]`.
  // Aliases (HTMLDocument for Document, webkitURL) are skipped; the one
  // document is an HTMLDocument.
  for (const [k, v] of Object.entries(props).concat(Object.entries(elementClasses).map(([, c]) => [c.name, c]), [['HTMLElement', HTMLElement]])) {
    if (typeof v !== 'function' || v.name !== k || !/^[A-Z]/.test(k) || !v.prototype) continue;
    if (!Object.prototype.hasOwnProperty.call(v.prototype, Symbol.toStringTag)) {
      Object.defineProperty(v.prototype, Symbol.toStringTag, { value: k, configurable: true });
    }
  }

  // Under V8 the window has them from EventTarget.prototype, as in Chrome
  // (which calls them on the window when called on nothing); QuickJS's
  // global object needs its own.
  if (!newNamedProperties) {
    for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) {
      const f = { [k](...a) { return ET[k].apply(g, a); } }[k];
      Object.defineProperty(f, 'length', { value: ET[k].length, configurable: true });
      Object.defineProperty(g, k, { value: f, writable: true, configurable: true });
    }
  }
  // Window's named properties object (Web IDL §3.7.4, HTML §7.2.2.3): the
  // document's elements with an id, and embed, form, img and object
  // elements with a name, as properties of window and so as globals, below
  // everything window and its prototypes have. One element is itself; two
  // or more a live HTMLCollection; a named iframe its window.
  // Made natively (`newNamedProperties`), with a V8 interceptor rather
  // than a Proxy, so strict code assigning to an undeclared name still
  // gets its ReferenceError.
  // The document's child frames, in the order they came to be (the frame
  // tree's, HTML §7.3.1 "create a new child navigable" appends): the
  // parsed ones in document order, later ones as script inserts them.
  let childFrameList = [];
  noteChildFrames = (inserted) => {
    if (inserted && childFrameList.length) childFrameList = childFrameList.filter((f) => !inserted.includes(f));
    const now = qsa(document, 'iframe, frame');
    if (now.length === childFrameList.length && childFrameList.every((f, i) => f === now[i])) return childFrameList;
    const present = new Set(now);
    childFrameList = childFrameList.filter((f) => present.delete(f));
    childFrameList.push(...present);
    return childFrameList;
  };
  function namedProperties(prototype) {
    let self;
    const has = Object.prototype.hasOwnProperty;
    // The named property visibility algorithm (Web IDL §3.10).
    const lookup = (k) => {
      if (typeof k !== 'string' || k === '' || has.call(g, k)) return undefined;
      for (let p = Window.prototype; p; p = Object.getPrototypeOf(p)) {
        if (p === self) continue;
        if (has.call(p, k)) return undefined;
      }
      // Child navigables by their names (HTML §7.2.2.3), which their
      // windows' scripts may have changed from the `<iframe name>`.
      if ((world && world.renamed) || H('framesRenamed')) {
        for (const f of noteChildFrames()) {
          if (frameName(f) === k && f.contentWindow) return f.contentWindow;
        }
      }
      let r;
      try { r = H('named', k); } catch (e) { return undefined; }
      if (!r) return undefined;
      const [found, frames] = r;
      if (frames.length) {
        const f = wrap(frames[0]);
        if (frameName(f) === k && f.contentWindow) return f.contentWindow;
      }
      if (found.length === 1) return wrap(found[0]);
      return found.length ? namedCollection(k) : undefined;
    };
    self = newNamedProperties(prototype, lookup);
    return self;
  }
  // The live HTMLCollection of the document's elements named `k`.
  function namedCollection(k) {
    const items = () => { const r = H('named', k); return r ? r[0].map(wrap) : []; };
    const index = (p) => typeof p === 'string' && /^(0|[1-9]\d*)$/.test(p);
    const base = Object.create(Object.prototype, {
      [Symbol.toStringTag]: { value: 'HTMLCollection', configurable: true },
      length: { get: () => items().length },
      item: { value: (i) => items()[i >>> 0] || null },
      namedItem: { value: (n) => { n = String(n); const a = items(); return (n && (a.find((e) => e.id === n) || a.find((e) => e.getAttribute('name') === n))) || null; } },
      [Symbol.iterator]: { value: function* values() { yield* items(); } },
    });
    return new Proxy(base, {
      get(t, p, r) { return index(p) ? items()[+p] : Reflect.get(t, p, r); },
      has(t, p) { return index(p) ? +p < items().length : Reflect.has(t, p); },
      ownKeys(t) { return items().map((_, i) => String(i)).concat(Reflect.ownKeys(t)); },
      getOwnPropertyDescriptor(t, p) { const v = index(p) ? items()[+p] : undefined; return v ? { value: v, enumerable: true, configurable: true, writable: false } : Reflect.getOwnPropertyDescriptor(t, p); },
    });
  }
  // window → Window.prototype → EventTarget.prototype, as in Chrome, so
  // code reading EventTarget.prototype's methods (polyfills that keep the
  // native ones) sees them on window too.
  if (!isWorker) {
    // Web IDL §3.7.6: the named properties object sits between them.
    // On V8 only: QuickJS has no interceptors, so there it is a plain
    // object and named access is missing.
    const windowProperties = newNamedProperties ? namedProperties(EventTarget.prototype)
      : Object.create(EventTarget.prototype, { [Symbol.toStringTag]: { value: 'WindowProperties', configurable: true } });
    Object.setPrototypeOf(Window.prototype, windowProperties);
    if (Object.getPrototypeOf(g) !== Window.prototype) Object.setPrototypeOf(g, Window.prototype);
  }
  // focus() and blur() belong to HTMLElement and SVGElement (HTML
  // §6.6.3, HTMLOrSVGElement), not Element.
  for (const k of ['focus', 'blur']) {
    const d = Object.getOwnPropertyDescriptor(Element.prototype, k);
    if (!d) continue;
    Object.defineProperty(HTMLElement.prototype, k, d);
    Object.defineProperty(SVGElement.prototype, k, d);
    delete Element.prototype[k];
  }
  // The viewport's scroll position, as the embedder shows it: replaceable
  // accessors, as in Chrome.
  if (!isWorker) {
    for (const [k, i] of [['scrollX', 0], ['pageXOffset', 0], ['scrollY', 1], ['pageYOffset', 1]]) {
      Object.defineProperty(g, k, {
        get() { return H('viewportScroll')[i]; },
        set(v) { Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: true }); },
        enumerable: true, configurable: true,
      });
    }
    // The window's size follows the embedder's (a resized window, a
    // zoom), as `resize` reports.
    for (const [k, i] of [['innerWidth', 0], ['outerWidth', 0], ['innerHeight', 1], ['outerHeight', 1]]) {
      Object.defineProperty(g, k, {
        get() { return joined && k.startsWith('outer') ? world.top[k] : H('viewport')[i]; },
        set(v) { Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: true }); },
        enumerable: true, configurable: true,
      });
    }
  }

  // GlobalEventHandlers (HTML §8.1.8.1): `on<event>` properties exist,
  // initially null, on elements, the document and the window; pages
  // feature-detect support with `'on' + type in window`.
  const handlerNames = ('abort auxclick beforeinput beforetoggle blur cancel canplay canplaythrough change click close contextmenu copy cuechange cut dblclick '
    + 'drag dragend dragenter dragleave dragover dragstart drop durationchange emptied ended error focus formdata input invalid keydown '
    + 'keypress keyup load loadeddata loadedmetadata loadstart mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup paste pause play '
    + 'playing pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup progress ratechange reset resize scroll '
    + 'scrollend securitypolicyviolation seeked seeking select selectionchange selectstart slotchange stalled submit suspend timeupdate toggle '
    + 'transitioncancel transitionend transitionrun transitionstart volumechange waiting wheel '
    + 'animationstart animationend animationiteration animationcancel beforematch beforexrselect command contentvisibilityautostatechange '
    + 'contextlost contextrestored gotpointercapture lostpointercapture mousewheel pointerrawupdate scrollsnapchange scrollsnapchanging '
    + 'webkitanimationend webkitanimationiteration webkitanimationstart webkittransitionend').split(' ');
  const windowOnly = ('afterprint appinstalled beforeinstallprompt beforeprint beforeunload devicemotion deviceorientation deviceorientationabsolute '
    + 'gamepadconnected gamepaddisconnected hashchange languagechange message messageerror offline online pagehide pagereveal pageshow pageswap popstate '
    + 'rejectionhandled search storage unhandledrejection unload').split(' ');
  // Event handler content attributes (HTML §8.1.8.1): `<el onclick="…">`
  // is compiled, when first read, as `function onclick(event) { … }` whose
  // scope is the document, then the element's form owner, then the
  // element. A handler set from script wins until the attribute changes;
  // removing the attribute clears it. `<body>` and `<frameset>` carry the
  // window's handlers for these events (HTML §8.1.8.2).
  const BODY_REFLECT = new Set(('blur error focus load resize scroll afterprint beforeprint beforeunload hashchange languagechange message '
    + 'messageerror offline online pagehide pageshow popstate rejectionhandled storage unhandledrejection unload').split(' '));
  const isBodyLike = (el) => el && el.nodeType === 1 && (el.localName === 'body' || el.localName === 'frameset');
  const compiledHandlers = new WeakMap(); // element -> {name: {src, fn}}
  // The handler compiled from `el`'s `on<n>` attribute (`null` if absent
  // or not valid script; the SyntaxError is reported). `forWindow`: a
  // body attribute for the window (`onerror` then takes five arguments).
  function attributeHandler(el, n, forWindow) {
    const src = aGet(el, 'on' + n);
    if (src === null) return null;
    let cache = compiledHandlers.get(el);
    if (!cache) compiledHandlers.set(el, (cache = Object.create(null)));
    const c = cache[n];
    if (c && c.src === src) return c.fn;
    if (H('scriptsBlocked', nid(el))) return null;
    let fn = null;
    try {
      const form = !forWindow && 'form' in el ? el.form : null;
      const params = forWindow && n === 'error' ? 'event, source, lineno, colno, error' : 'event';
      const scopes = 'with (__document) ' + (form ? 'with (__form) ' : '') + 'with (__element) ';
      fn = new Function('__document', '__form', '__element', `${scopes}return function on${n}(${params}) {\n${src}\n};`)(document, form, el);
    } catch (e) { reportError(e); }
    cache[n] = { src, fn };
    return fn;
  }
  // A handler slot: what script stored (with the attribute value seen
  // then) against the element's current attribute.
  function currentHandler(stored, el, n, forWindow) {
    const attr = el && el.nodeType === 1 ? aGet(el, 'on' + n) : null;
    if (stored && stored.attr === attr) return stored.fn;
    return attr === null ? null : attributeHandler(el, n, forWindow);
  }
  const windowHandlers = Object.create(null); // name -> {fn, attr}
  const bodyLike = () => {
    const b = document.body;
    return isBodyLike(b) ? b : null;
  };
  const windowHandler = (n) => currentHandler(windowHandlers[n], BODY_REFLECT.has(n) ? bodyLike() : null, n, true);
  function setWindowHandler(n, f) {
    const b = BODY_REFLECT.has(n) ? bodyLike() : null;
    windowHandlers[n] = { fn: typeof f === 'function' ? f : null, attr: b ? aGet(b, 'on' + n) : null };
    if (typeof f === 'function') registerHandler(g, n, false);
  }
  // An attribute change replaces a handler set from script (HTML §8.1.8.1:
  // the attribute's new value, or null when it is removed), and a newly
  // set handler takes its place among the listeners now.
  function handlerAttr(el, name, set) {
    name = String(name).toLowerCase();
    if (!name.startsWith('on') || !handlerNames.includes(name.slice(2)) && !windowOnly.includes(name.slice(2))) return;
    const n = name.slice(2);
    const forWindow = BODY_REFLECT.has(n) && isBodyLike(el);
    if (forWindow) delete windowHandlers[n];
    else if (el[$$h]) delete el[$$h][n];
    if (set) registerHandler(forWindow ? g : el, n, false);
  }
  for (const proto of [HTMLElement.prototype, Document.prototype]) {
    for (const n of handlerNames) {
      Object.defineProperty(proto, 'on' + n, {
        get() {
          if (BODY_REFLECT.has(n) && isBodyLike(this)) return windowHandler(n);
          return currentHandler(this[$$h] && this[$$h][n], this, n, false);
        },
        set(f) {
          if (BODY_REFLECT.has(n) && isBodyLike(this)) return setWindowHandler(n, f);
          const attr = this.nodeType === 1 ? aGet(this, 'on' + n) : null;
          (this[$$h] || (this[$$h] = Object.create(null)))[n] = { fn: typeof f === 'function' ? f : null, attr };
          if (typeof f === 'function') registerHandler(this, n, false);
        },
        configurable: true,
        enumerable: true,
      });
    }
  }
  for (const n of handlerNames.concat(windowOnly)) {
    if (('on' + n) in g) continue;
    if (isWorker) Object.defineProperty(g, 'on' + n, { value: null, writable: true, configurable: true, enumerable: true });
    else Object.defineProperty(g, 'on' + n, { get: () => windowHandler(n), set: (f) => setWindowHandler(n, f), configurable: true, enumerable: true });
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
  if (!setHooks || isWorker) Object.defineProperty(Window, Symbol.hasInstance, { value: (o) => o === g });
  for (const [k, value] of [['TEMPORARY', 0], ['PERSISTENT', 1]]) {
    for (const o of [Window, Window.prototype]) Object.defineProperty(o, k, { value, enumerable: true });
  }
  delete Window.prototype.constructor; // after the constants, as in Chrome
  Object.defineProperty(Window.prototype, 'constructor', { value: Window, writable: true, configurable: true });
  Object.defineProperty(Window.prototype, Symbol.toStringTag, { value: 'Window', configurable: true });
  // QuickJS tags its global object "global"; Chrome's window says Window.
  // (V8's global inherits Window.prototype's.)
  if (!isWorker && !newNamedProperties) Object.defineProperty(g, Symbol.toStringTag, { value: 'Window', configurable: true });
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
    origin: location.protocol === 'file:' || !docOrigin() ? 'null' : docOrigin(),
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
    close() { H('selfClose'); },
    clientInformation: navigator, webkitURL: URL,
    webkitRequestAnimationFrame: function webkitRequestAnimationFrame(callback) { return g.requestAnimationFrame(callback); },
    webkitCancelAnimationFrame: function webkitCancelAnimationFrame(handle) { return g.cancelAnimationFrame(handle); },
    visualViewport, scheduler: new Scheduler(), external,
  };
  for (const [k, v] of Object.entries(small)) {
    Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: !/^[A-Z]/.test(k) });
  }
  // A window script opened has its opener (HTML §7.2.2.1), unless
  // `noopener` cut it: a window on another thread.
  if (!isWorker) {
    const openerId = H('opener');
    if (openerId !== null && openerId !== undefined) g.opener = remoteWindow('opener', openerId);
  }
  if (!setHooks) Object.defineProperty(g, 'constructor', { value: Window, writable: true, configurable: true, enumerable: false });
  // `length` (the number of child frames) and `event` are live.
  const replaceable = (k, get) => Object.defineProperty(g, k, {
    get, set(v) { Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: true }); }, configurable: true, enumerable: true,
  });
  replaceable('length', () => (isWorker ? 0 : noteChildFrames().length));
  replaceable('event', () => currentEvent);
  // `location` is an accessor: assigning to it navigates (HTML §7.2.2).
  if (!isWorker) Object.defineProperty(g, 'location', { get() { return location; }, set(v) { location.assign(v); }, enumerable: true, configurable: !!setHooks });
  // Location (HTML §7.10.1): its members are the instance's own; the
  // interface gives it its prototype and name.
  if (!isWorker) {
    function Location() { throw new TypeError('Illegal constructor'); }
    Object.defineProperty(Location.prototype, Symbol.toStringTag, { value: 'Location', configurable: true });
    Object.setPrototypeOf(location, Location.prototype);
    // Its own, for what it must not inherit (HTML §7.2.4).
    Object.defineProperty(location, 'valueOf', { value: Object.prototype.valueOf });
    Object.defineProperty(location, Symbol.toPrimitive, { value: undefined });
    for (const k of Object.getOwnPropertyNames(location)) {
      const d = Object.getOwnPropertyDescriptor(location, k);
      if (d.configurable) Object.defineProperty(location, k, 'value' in d ? { writable: false, configurable: false } : { configurable: false });
    }
    Object.defineProperty(g, 'Location', { value: Location, writable: true, configurable: true, enumerable: false });
    Object.defineProperty(g, 'History', { value: History, writable: true, configurable: true, enumerable: false });
  }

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
      if (gone.includes(k) || /^(HTML|SVG)\w*Element$/.test(k) || /^WebGL/.test(k) || /^GPU/.test(k) || (k.startsWith('on') && handlerNames.includes(k.slice(2)) && k !== 'onerror')) delete g[k];
    }
    for (const k of ['onhashchange', 'onpopstate', 'onpageshow', 'onpagehide', 'onbeforeunload', 'onunload', 'onstorage', 'onafterprint', 'onbeforeprint']) delete g[k];
    function WorkerGlobalScope() { throw new TypeError('Illegal constructor'); }
    function DedicatedWorkerGlobalScope() { throw new TypeError('Illegal constructor'); }
    Object.setPrototypeOf(DedicatedWorkerGlobalScope.prototype, WorkerGlobalScope.prototype);
    Object.setPrototypeOf(WorkerGlobalScope.prototype, EventTarget.prototype);
    for (const C of [WorkerGlobalScope, DedicatedWorkerGlobalScope]) Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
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
        if (H('workerModule')) throw new TypeError("Failed to execute 'importScripts' on 'WorkerGlobalScope': Module scripts don't support importScripts().");
        for (const s of urls) {
          const u = new URL(String(s), location.href);
          const text = scriptText(u) ?? H('importScript', u.href);
          if (text === null) throw domError('NetworkError', `Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at '${u.href}' failed to load.`);
          (0, eval)(text);
        }
      },
    };
    for (const [k, v] of Object.entries(scope)) Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: k !== 'globalThis' });
    // WorkerNavigator and WorkerLocation (HTML §10.3.2, §10.3.3): the
    // window's values, through interfaces of their own.
    function WorkerNavigator() { throw new TypeError('Illegal constructor'); }
    for (const k of ['userAgent', 'appVersion', 'appName', 'appCodeName', 'product', 'platform', 'language', 'languages', 'onLine',
      'hardwareConcurrency', 'deviceMemory', 'userAgentData']) {
      Object.defineProperty(WorkerNavigator.prototype, k, { get: () => navigator[k], enumerable: true, configurable: true });
    }
    function WorkerLocation() { throw new TypeError('Illegal constructor'); }
    for (const k of ['href', 'origin', 'protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash']) {
      Object.defineProperty(WorkerLocation.prototype, k, { get: () => location[k], enumerable: true, configurable: true });
    }
    Object.defineProperty(WorkerLocation.prototype, 'toString', { value: function toString() { return location.href; }, writable: true, enumerable: true, configurable: true });
    for (const C of [WorkerNavigator, WorkerLocation]) {
      Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
      Object.defineProperty(g, C.name, { value: C, writable: true, configurable: true });
    }
    g.navigator = Object.create(WorkerNavigator.prototype);
    g.location = Object.create(WorkerLocation.prototype);
    // Web IDL §3.7: WorkerGlobalScope's members (with the
    // WindowOrWorkerGlobalScope mixin's) live on its prototype; only
    // DedicatedWorkerGlobalScope's own (postMessage, close, name,
    // onmessage…), the interface objects and the ECMAScript globals stay
    // on the global object.
    const SHARED = ['self', 'location', 'navigator', 'importScripts', 'onerror', 'onlanguagechange', 'onoffline', 'ononline',
      'onrejectionhandled', 'onunhandledrejection', 'fonts', 'crossOriginIsolated', 'isSecureContext', 'origin', 'scheduler', 'caches',
      'crypto', 'indexedDB', 'performance', 'trustedTypes', 'atob', 'btoa', 'setTimeout', 'clearTimeout', 'setInterval', 'clearInterval',
      'queueMicrotask', 'structuredClone', 'reportError', 'createImageBitmap', 'fetch'];
    for (const k of SHARED) {
      const d = Object.getOwnPropertyDescriptor(g, k);
      if (!d) continue;
      Object.defineProperty(WorkerGlobalScope.prototype, k, d);
      delete g[k];
    }
    for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) delete g[k]; // EventTarget.prototype's
    Object.setPrototypeOf(g, DedicatedWorkerGlobalScope.prototype);
    delete g[Symbol.toStringTag]; // QuickJS's own "global"; the prototype's applies
  }

  // Web IDL operations, attributes and constants are enumerable (Web IDL
  // §3.7.3–3.7.6); these were defined as class members or plain values,
  // which are not.
  for (const [owner, names] of [
    ['AbortSignal', 'abort any timeout'],
    ['CSSRule.prototype', 'CHARSET_RULE FONT_FACE_RULE IMPORT_RULE KEYFRAMES_RULE KEYFRAME_RULE MARGIN_RULE MEDIA_RULE NAMESPACE_RULE PAGE_RULE STYLE_RULE SUPPORTS_RULE'],
    ['CanvasGradient.prototype', 'addColorStop'],
    ['CanvasPattern.prototype', 'setTransform'],
    ['CanvasRenderingContext2D.prototype', 'arc arcTo beginPath bezierCurveTo canvas clearRect clip closePath createConicGradient createImageData createLinearGradient createPattern createRadialGradient drawFocusIfNeeded drawImage ellipse fill fillRect fillText getContextAttributes getImageData getLineDash getTransform isContextLost isPointInPath isPointInStroke lineTo measureText moveTo putImageData quadraticCurveTo rect reset resetTransform restore rotate roundRect save scale setLineDash setTransform stroke strokeRect strokeText transform translate'],
    ['DOMMatrix.prototype', 'invertSelf multiplySelf preMultiplySelf rotateSelf scaleSelf setMatrixValue translateSelf'],
    ['DOMMatrixReadOnly', 'fromFloat32Array fromFloat64Array fromMatrix'],
    ['DOMMatrixReadOnly.prototype', 'flipX flipY inverse is2D isIdentity multiply rotate scale skewX skewY toFloat32Array toFloat64Array toJSON toString transformPoint translate'],
    ['DOMPointReadOnly', 'fromPoint'],
    ['DOMPointReadOnly.prototype', 'matrixTransform toJSON w x y z'],
    ['DOMRect', 'fromRect'],
    ['DOMRectReadOnly', 'fromRect'],
    ['HTMLCanvasElement.prototype', 'captureStream getContext toBlob toDataURL transferControlToOffscreen'],
    ['IDBKeyRange', 'bound lowerBound only upperBound'],
    ['ImageBitmap.prototype', 'close height width'],
    ['ImageData.prototype', 'colorSpace data height width'],
    ['MediaError.prototype', 'MEDIA_ERR_ABORTED MEDIA_ERR_DECODE MEDIA_ERR_NETWORK MEDIA_ERR_SRC_NOT_SUPPORTED code message'],
    ['MediaSource', 'canConstructInDedicatedWorker isTypeSupported'],
    ['Path2D.prototype', 'addPath'],
    ['PerformanceObserver', 'supportedEntryTypes'],
    ['Response', 'error json redirect'],
    ['URL', 'canParse parse'],
    ['WebGLContextEvent.prototype', 'statusMessage'],
    ['WebKitCSSMatrix.prototype', 'invertSelf multiplySelf preMultiplySelf rotateSelf scaleSelf setMatrixValue translateSelf'],
    ['XMLHttpRequest', 'DONE HEADERS_RECEIVED LOADING OPENED UNSENT'],
    ['XMLHttpRequest.prototype', 'DONE HEADERS_RECEIVED LOADING OPENED UNSENT'],
  ]) {
    const [iface, proto] = owner.split('.');
    // (Not the ones canvas.js defines when first used: it does the same.)
    const gd = Object.getOwnPropertyDescriptor(g, iface);
    if (!gd || !('value' in gd) || !gd.value) continue;
    const o = proto ? gd.value.prototype : gd.value;
    if (!o) continue;
    for (const n of names.split(' ')) {
      const d = Object.getOwnPropertyDescriptor(o, n);
      if (d && !d.enumerable && d.configurable) Object.defineProperty(o, n, Object.assign(d, { enumerable: true }));
    }
  }

  // Hooks for the host's script runner (non-enumerable).
  // The pointer (UI Events §3.4, Pointer Events §4): the element under it,
  // its last position (for movementX/Y), the pressed element and click
  // counting.
  const ptr = { over: null, x: null, y: null, down: null, downOk: true, clicks: 0, downAt: -Infinity, downX: 0, downY: 0 };
  // Dispatches a trusted event: page coordinates include the scroll.
  // An event the platform fires (a load, an error, `readystatechange`…):
  // trusted (DOM §2.2 `isTrusted`), and dispatched with the platform's
  // own `dispatchEvent`, whatever the page put on the target. Returns
  // whether no listener canceled it.
  function firePlatformEvent(target, type, init) {
    const e = new Event(type, init);
    e[EV].trusted = true;
    return ET.dispatchEvent.call(target, e);
  }
  // A message the platform delivers (postMessage, ports, workers,
  // sockets, event streams) is a trusted event (HTML §9.4.3).
  function trustedMessageEvent(type, init) {
    const e = new MessageEvent(type, init);
    e[EV].trusted = true;
    return e;
  }
  function trustedEvent(cls, type, target, init) {
    const e = new cls(type, init);
    e[EV].trusted = true;
    if (e instanceof MouseEvent) {
      const st = evState(e);
      st.pageX = st.clientX + (g.scrollX || 0);
      st.pageY = st.clientY + (g.scrollY || 0);
    }
    return ET.dispatchEvent.call(target, e);
  }
  // Moves the hover to `t` (null: off this document): out and leave from
  // the old element (leave from it outward), over and enter to the new one
  // (enter from the outermost new ancestor inward); pointer events before
  // their mouse counterparts.
  function pointerHover(t, init) {
    const old = ptr.over && ptr.over.isConnected ? ptr.over : null;
    ptr.over = t;
    if (old === t) return;
    const elements = (n) => { const a = []; for (; n; n = n.parentNode) if (n instanceof Element) a.push(n); return a; };
    const oldChain = elements(old);
    const newChain = elements(t);
    const leaving = oldChain.filter((n) => !newChain.includes(n));
    const entering = newChain.filter((n) => !oldChain.includes(n)).reverse();
    const base = { clientX: init.clientX || 0, clientY: init.clientY || 0, screenX: init.screenX || 0, screenY: init.screenY || 0, buttons: init.buttons || 0, view: g };
    const boundary = (cls, out, leave, over, enter) => {
      if (old) {
        trustedEvent(cls, out, old, Object.assign({}, base, { bubbles: true, cancelable: true, composed: true, relatedTarget: t }));
        for (const n of leaving) trustedEvent(cls, leave, n, Object.assign({}, base, { relatedTarget: t }));
      }
      if (t) {
        trustedEvent(cls, over, t, Object.assign({}, base, { bubbles: true, cancelable: true, composed: true, relatedTarget: old }));
        for (const n of entering) trustedEvent(cls, enter, n, Object.assign({}, base, { relatedTarget: old }));
      }
    };
    boundary(PointerEvent, 'pointerout', 'pointerleave', 'pointerover', 'pointerenter');
    boundary(MouseEvent, 'mouseout', 'mouseleave', 'mouseover', 'mouseenter');
  }
  // The next timer due in this window's realm and its frames' (ADR-0070):
  // [realm or null for this one, due].
  function nextAcrossRealms() {
    const own = ownNextTimer();
    let best = null, due = own && own.due, order = own && own.order, frame = !!(own && own.frame);
    if (world && realmKey === 0) {
      for (const r of world.realms.values()) {
        if (r.key === 0 || r.closed) continue;
        const t = r.nextTimer();
        if (t && (due === null || t.due < due || (t.due === due && t.order < order))) { best = r; due = t.due; order = t.order; frame = !!t.frame; }
      }
    }
    return [best, due, frame];
  }
  function ownNextTimer() {
    let d = null;
    for (const t of timers.values()) if (d === null || t.due < d.due || (t.due === d.due && t.order < d.order)) d = t;
    return d;
  }
  // An <iframe> in a frame's document is that frame's window's to handle
  // (its parent): `hook` runs there, the window made first if script had
  // not reached it (before the <iframe> is wrapped: its wrapper is that
  // window's). Whether it did.
  function ownerRealm(id) {
    if (!world) return null;
    const owner = H('heldOwner', id);
    const mine = joined && joined.frameElement ? nid(joined.frameElement) : null;
    if (owner === null || owner === mine) return null;
    const fe = wrap(owner);
    if (!fe || !fe.contentWindow) return null;
    return [...world.realms.values()].find((x) => x.frameElement === fe && !x.closed) || null;
  }
  function byOwner(id, hook) {
    const r = ownerRealm(id);
    if (!r || !r[hook]) return false;
    r[hook](id);
    return true;
  }
  const hooks = {
    __runNextTimer(limit) {
      if (!world || world.realms.size < 2) return runNextTimer(limit);
      const [r, due] = nextAcrossRealms();
      if (!r) return runNextTimer(limit);
      if (due > limit) return false;
      r.setNow(vnow);
      // The frame's task runs with its realm entered (its script is the
      // incumbent one, e.g. for `postMessage`'s source).
      const ran = realmCall ? realmCall(r.g, r.runNext, limit) : r.runNext(limit);
      vnow = Math.max(vnow, r.now());
      return ran;
    },
    __transitions: runTransitions,
    __fire(type) {
      if (isWorker) return; // a worker has no document to load
      // HTML §13.2.7 "the end": parsing done, `interactive`, then the
      // deferred scripts, then DOMContentLoaded.
      if (type === 'interactive' || (type === 'DOMContentLoaded' && docState === 'loading')) {
        startParserMedia();
        docState = 'interactive';
        firePlatformEvent(document, 'readystatechange');
      }
      if (type === 'DOMContentLoaded') {
        firePlatformEvent(document, 'DOMContentLoaded', { bubbles: true });
      } else if (type === 'load') {
        // The parser's stylesheets have loaded before the window has, and
        // so have those script inserted that are still connected.
        startLinkLoads(document, true);
        for (const [el, finish] of [...linkPending]) if (linkHref(el) !== null) finish();
        docState = 'complete';
        firePlatformEvent(document, 'readystatechange');
        firePlatformEvent(g, 'load');
        firePlatformEvent(g, 'pageshow');
      }
    },
    // Whether a stylesheet a script inserted still delays the window's
    // `load` (HTML §4.2.4): the load loop runs timers until it has loaded.
    __loadDelayed() { for (const el of linkPending.keys()) if (linkHref(el) !== null) return true; return false; },
    __vnow: () => vnow,
    // After load the clock is the wall clock's at each task's start, so a
    // timer set by a message or input handler counts from now (ADR-0066).
    __setNow: (t) => { if (t > vnow) vnow = t; },
    // DevTools (ADR-0041): a protocol message for the page's agent, and
    // the console input the embedder evaluates around those two calls.
    __devtools: (json) => devtools.handle(json),
    __devtoolsBefore: (json) => devtools.before(json),
    __devtoolsEvaluated: (json, slot, threw) => devtools.evaluated(json, slot, threw),
    // When the next timer is due (virtual ms), or null.
    // With `plain`, null as well when the next task is an animation frame
    // (which a render comes before).
    __nextDue(plain) { const n = nextAcrossRealms(); return plain && n[2] ? null : n[1]; },
    // Trusted user input from the embedder (UI Events §3–5). Returns
    // whether the default action should happen.
    __user(kind, id, init) {
      if (kind === 'leave') { pointerHover(null, {}); ptr.x = ptr.y = null; return true; }
      // Input at a node of a frame's document is that frame's window's
      // (its events, its focus).
      if (id !== null && world) {
        const r = ownerRealm(id);
        if (r && r.user) return r.user(kind, id, init);
      }
      const t = id === null ? (active || document.body) : wrap(id);
      if (!t) return true;
      if (kind === 'click' || kind === 'down' || (kind === 'keydown' && init.key !== 'Escape')) activateAll(true);
      init = Object.assign({ bubbles: true, cancelable: true, view: g }, init);
      const fire = (cls, type, extra) => trustedEvent(cls, type, t, Object.assign({}, init, extra));
      switch (kind) {
        case 'click': // a whole click at one point (tests and older callers)
          hooks.__user('down', id, init);
          return hooks.__user('up', id, init);
        case 'hover':
          pointerHover(t, init);
          return true;
        case 'wheel': {
          // UI Events §5.2, pixels. Chrome makes it cancelable only when a
          // listener on its path is not passive (it waits for none other).
          const blocking = (n) => { const a = listenersOf(n) && listenersOf(n).wheel; return !!a && a.some((x) => !x.removed && !x.passive); };
          let cancelable = blocking(g);
          for (let n = t; n && !cancelable; n = n.parentNode || (n instanceof ShadowRoot ? n.host : null)) cancelable = blocking(n);
          if (cancelable) return fire(WheelEvent, 'wheel', { composed: true, deltaMode: 0, cancelable });
          // Nothing can cancel it: Chrome scrolls first, and the event
          // reaches the page after (`wheeldone`), seeing the new offsets.
          wheelQueue.push(() => fire(WheelEvent, 'wheel', { composed: true, deltaMode: 0, cancelable }));
          return true;
        }
        case 'wheeldone':
          for (const f of wheelQueue.splice(0)) f();
          return true;
        case 'move': {
          pointerHover(t, init);
          const movement = ptr.x === null ? {} : { movementX: init.clientX - ptr.x, movementY: init.clientY - ptr.y };
          ptr.x = init.clientX;
          ptr.y = init.clientY;
          fire(PointerEvent, 'pointermove', Object.assign({ pressure: init.buttons ? 0.5 : 0 }, movement));
          fire(MouseEvent, 'mousemove', movement);
          return true;
        }
        case 'down': {
          pointerHover(t, init);
          // Clicks in quick succession at about the same place count up
          // (`detail`; the second also fires dblclick).
          const now = Date.now();
          const near = Math.abs(init.clientX - ptr.downX) <= 4 && Math.abs(init.clientY - ptr.downY) <= 4;
          ptr.clicks = now - ptr.downAt < 500 && near ? ptr.clicks + 1 : 1;
          ptr.downAt = now;
          ptr.downX = init.clientX;
          ptr.downY = init.clientY;
          fire(PointerEvent, 'pointerdown', { buttons: 1, pressure: 0.5 });
          const down = fire(MouseEvent, 'mousedown', { buttons: 1, detail: ptr.clicks });
          if (down) {
            // Focus moves to the clicked focusable element, else to none.
            let f = t;
            while (f && !(f instanceof Element && isFocusable(f))) f = f.parentNode;
            focusWindow();
            moveFocus(f || null);
          }
          ptr.down = t;
          ptr.downOk = down;
          return down;
        }
        case 'up': {
          pointerHover(t, init);
          fire(PointerEvent, 'pointerup', {});
          fire(MouseEvent, 'mouseup', { detail: ptr.clicks });
          // click goes to the nearest common ancestor of the pressed and
          // released elements (UI Events §3.5).
          const pressed = ptr.down && ptr.down.isConnected ? ptr.down : null;
          ptr.down = null;
          if (!pressed) return false;
          const chain = new Set();
          for (let n = pressed; n; n = n.parentNode) chain.add(n);
          let at = t;
          while (at && !chain.has(at)) at = at.parentNode;
          if (!at || at.nodeType === 9) return false;
          const clicked = trustedEvent(PointerEvent, 'click', at, Object.assign({}, init, { detail: ptr.clicks }));
          if (ptr.clicks === 2) trustedEvent(MouseEvent, 'dblclick', at, Object.assign({}, init, { detail: 2 }));
          // A canceled mousedown keeps the focus and the caret where they
          // were, and nothing else: the click still follows a link, checks
          // a box or submits (UI Events §3.4.2; Baidu's top links cancel
          // every mousedown).
          const caretOnly = !ptr.downOk && t.closest && t.closest('textarea, select, input:not([type=checkbox], [type=radio], [type=submit], [type=button], [type=reset], [type=image], [type=file], [type=color])');
          return clicked && !caretOnly && at === t;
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
        // `input` and `change` have no view (as in Chrome).
        case 'input':
          return fire(InputEvent, 'input', { cancelable: false, view: null });
        case 'change':
          return fire(Event, 'change', { cancelable: false, view: null });
        default:
          return true;
      }
    },
    // The user followed a link to a fragment of this document.
    __fragment(u) { fragmentNavigate(u); },
    // The HTML parser inserted these nodes ([parent, child] id pairs, in
    // order): each insertion is a `childList` record, as in Chrome (DOM
    // §4.2.3 "insert" runs for parser insertions too).
    __parserAdded(flat) {
      if (!moShared.count) return;
      for (let i = 0; i + 1 < flat.length; i += 2) {
        const parent = wrap(flat[i]), child = wrap(flat[i + 1]);
        if (!parent || !child) continue;
        moQueue('childList', parent, { addedNodes: [child], previousSibling: sibling(child, -1, false), nextSibling: sibling(child, 1, false) });
      }
    },
    // HTML §8.1.7.3 "update the rendering": the resize steps (`resize` at
    // the window when its size changed), then the scroll steps (CSSOM
    // View §13.1: `scroll` at the document, bubbling to the window, when
    // the viewport scrolled; at each element the embedder scrolled,
    // not bubbling).
    __viewportSteps(resized, scrolled, elements) {
      if (isWorker) return;
      if (resized) firePlatformEvent(g, 'resize');
      if (scrolled) {
        H('msgTrace', `scroll y=${Math.round(g.scrollY)} of ${document.documentElement.scrollHeight}`);
        firePlatformEvent(document, 'scroll', { bubbles: true });
      }
      for (const id of elements) {
        const el = wrap(id);
        if (el && el.isConnected) firePlatformEvent(el, 'scroll');
      }
    },
    // A message from another window (see remoteWindow).
    __message(json, origin, kind, id) {
      let m;
      try { m = decodeMessage(json); } catch (e) { return; }
      if (workerClosed) return;
      const source = kind === 'owner' ? null : kind === 'parent' ? parentWindow : remoteWindow(kind, id);
      ET.dispatchEvent.call(g, trustedMessageEvent('message', { data: m.data, origin, source, ports: m.ports }));
    },
    // From a worker this context started.
    __workerMessage(id, json) {
      const there = world && world.frameWorkers && world.frameWorkers.get(id);
      if (there) there.message(json); else workerMessage(id, json);
    },
    __workerError(id, msg) {
      const there = world && world.frameWorkers && world.frameWorkers.get(id);
      if (there) there.error(msg); else workerError(id, msg);
    },
    // For a port whose other end is in another context.
    __portMessage(ch, end, json) {
      const p = remotePorts.get(ch + ':' + end);
      if (!p || p[$$closed]) { H('msgTrace', `port ${ch}:${end} message dropped: ${p ? 'port closed' : 'no such port here'}`); return; }
      let m;
      try { m = decodeMessage(json); } catch (e) { H('msgTrace', `port ${ch}:${end} message undecodable: ${e}`); return; }
      const n = (listenersOf(p) && listenersOf(p).message ? listenersOf(p).message.length : 0) + (p[$$onmessage] ? 1 : 0);
      H('msgTrace', `port ${ch}:${end} message to ${n} listener(s)${p[$$started] ? '' : ', port not started (queued)'}`);
      p[$$queue].push([m.data, m.ports]);
      hm(p, $$flush).call(p);
    },
    // A user submission of form `id` (submitter `sub` or null).
    __submit(id, sub) { submitSteps(wrap(id), sub === null ? null : wrap(sub)); },
    // Fires `load` / `error` on a script element after it ran or failed.
    __scriptDone(id, ok) { firePlatformEvent(wrap(id), ok ? 'load' : 'error'); },
    // A frame finished loading: `load` at its <iframe>. A same-origin
    // frame whose scripts are this runtime's to run (ADR-0070) first gets
    // its window, which runs them and its own load.
    // The document of frame `id`, held in this tree, has arrived (ADR-0070):
    // a frame whose scripts are this runtime's to run gets its window,
    // which parses the document and runs them as the parser reaches them.
    // The viewports of these frames scrolled (CSSOM View §13.1 scroll
    // steps): `scroll` at each one's document, bubbling to its window.
    __framesScrolled(ids) {
      if (!world) return;
      for (const id of ids) {
        // A frame in a frame's document: that frame's window's.
        const owner = ownerRealm(id);
        if (owner && owner.framesScrolled) { owner.framesScrolled([id]); continue; }
        const fe = wrap(id);
        const r = fe && [...world.realms.values()].find((x) => !x.closed && x.frameElement === fe);
        if (r && r.scrolled) r.scrolled();
      }
    },
    __frameReady(id) {
      if (byOwner(id, 'frameReady')) return;
      const el = wrap(id);
      if (!el || !world) return;
      const a = adoptedFrame(el);
      if (!a || !a[2] || world.ran.has(a[0])) return;
      world.ran.add(a[0]);
      remoteFrames.delete(el);
      const known = frameRealms.get(el);
      const r = startRealm(el, a, true, known && !known.closed ? known : null);
      if (!r) {
        if (known) closeRealm(el, known);
        return;
      }
      r.docKey = a[0];
      r.loadPending = true;
      r.parse();
    },
    // A frame finished loading: `load` at its <iframe>. A same-origin
    // frame whose scripts are this runtime's to run (ADR-0070) first gets
    // its window's `load` (and its scripts, if its document was not
    // parsed here as it arrived).
    __frameLoaded(id) {
      if (byOwner(id, 'frameLoaded')) return;
      const el = wrap(id);
      if (!el) return;
      const src = (aGet(el, 'src') || '').trim();
      if (src && !aHas(el, 'srcdoc')) {
        const u = H('resolve', src);
        if (u && /^https?:/.test(u)) frameResourceEntry(u);
      }
      if (world) {
        const a = adoptedFrame(el);
        const known = frameRealms.get(el);
        if (a) remoteFrames.delete(el);
        else if (!blankFrame(el) && !aHas(el, 'srcdoc')) {
          remoteFrames.add(el);
          if (known && known.docKey === 'initial') closeRealm(el, known);
        }
        if (a && a[2] && !world.ran.has(a[0])) {
          world.ran.add(a[0]);
          const r = startRealm(el, a, true, known && !known.closed ? known : null);
          if (r) {
            r.docKey = a[0];
            r.load();
          } else if (known) closeRealm(el, known);
        } else if (known && known.loadPending && !known.closed) {
          known.loadPending = false;
          known.finishLoad();
        }
      }
      firePlatformEvent(el, 'load');
    },
    // A module script's evaluation promise (ADR-0068): its rejection is
    // reported as an uncaught error (HTML §8.1.4.2 "run a module script").
    __moduleRan() {
      const p = g.__chrominosModule;
      delete g.__chrominosModule;
      if (p && typeof p === 'object') nativeThen.call(p, undefined, (e) => reportError(e));
    },
    // A promise of this realm rejected with no handler by the end of a
    // microtask checkpoint (HTML §8.1.7.4 "notify about rejected
    // promises"): `unhandledrejection` at this window, cancelable, as a
    // task; what no listener cancels is logged. Returns true: the
    // rejection is this realm's to report.
    __rejection(promise, reason, text) {
      if (realmClosed) return true;
      // As a task, after the tasks already queued (Chrome posts it).
      addTimer(() => {
        const e = new PromiseRejectionEvent('unhandledrejection', { promise, reason, cancelable: true });
        e[EV].trusted = true;
        if (ET.dispatchEvent.call(g, e)) H('log', 'error', 'Uncaught (in promise) ' + String(text).replace(/^Uncaught /, ''), true);
      }, 0, [], false);
      return true;
    },
    // An error the host found ("Name: message"), reported as uncaught.
    __reportErrorText(text) {
      const m = /^(SyntaxError|TypeError): ([^]*)$/.exec(text);
      reportError(m ? new (m[1] === 'SyntaxError' ? SyntaxError : TypeError)(m[2]) : text);
    },
    // Extensions' mail and content scripts, taken from the host (ADR-0060).
    // A link of the page opened a window: that uses the activation up.
    __windowOpened() { activateAll(false); },
    __extMail() {
      for (let m = H('ext', 'take'); m !== null && m !== undefined; m = H('ext', 'take')) extension().mail(JSON.parse(m));
    },
  };
  // Extensions (ADR-0060, ADR-0061). A content script runs in an isolated
  // world of its extension's: a realm of its own (its own built-ins and
  // global variables) whose global has this page's platform APIs as they
  // were before the page's scripts ran, and the page's DOM. `window` there
  // is the world's global; its listeners go to the page's window.
  let extApi = null;
  const extension = () => extApi || (extApi = startEval(H('ext', 'api'))({ H, g, isolatedWorld, realmRun, pageChrome: () => platformChrome }));
  let platformChrome = null;
  function isolatedWorld() {
    const w = newRealm && newRealm();
    if (!w) return null;
    const own = { window: w, self: w, frames: w, document: g.document, location: g.location, top: g.top, parent: g.parent };
    for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) own[k] = (...a) => ET[k].apply(g, a);
    for (const [k, d] of platformGlobals) {
      if (k === 'chrome' || k in own || Object.prototype.hasOwnProperty.call(w, k)) continue;
      try { Object.defineProperty(w, k, d); } catch (e) { /* fixed in the realm */ }
    }
    for (const [k, v] of Object.entries(own)) {
      try { Object.defineProperty(w, k, { value: v, writable: true, configurable: true, enumerable: true }); } catch (e) { /* fixed in the realm */ }
    }
    Object.setPrototypeOf(w, g.Window.prototype);
    otherWindows.add(w);
    if (nativeToString && w.Function) w.Function.prototype.toString = nativeToString(w.Function.prototype.toString);
    return w;
  }
  // ---- WebAssembly (WebAssembly JS API §5, Web API §3) ------------------------
  // V8 provides WebAssembly (ADR-0055). Its asynchronous compile and
  // instantiate finish on V8's background threads, which the event loop
  // cannot wait for, so they are defined over the synchronous Module and
  // Instance and settle at the next microtask checkpoint. compileStreaming
  // and instantiateStreaming, which V8 adds only for an embedder that hands
  // it a Response's bytes, read the prelude's Response. Chrome's messages.
  if (g.WebAssembly) {
    const W = g.WebAssembly;
    const { Module, Instance, CompileError, LinkError, RuntimeError } = W;
    const renamed = (e, name) => {
      if ((e instanceof TypeError || e instanceof CompileError || e instanceof LinkError || e instanceof RuntimeError) && typeof e.message === 'string') {
        e.message = e.message.replace(/^WebAssembly\.(Module|Instance)\(\)/, `WebAssembly.${name}()`);
      }
      return e;
    };
    const compile = (bytes, name) => new Promise((resolve) => resolve(new Module(bytes))).catch((e) => { throw renamed(e, name); });
    const instantiate = (module, imports, name) => new Promise((resolve) => resolve(new Instance(module, imports))).catch((e) => { throw renamed(e, name); });
    const fail = (m) => new TypeError(`Failed to execute 'compile' on 'WebAssembly': ${m}`);
    const fromResponse = (source) => Promise.resolve(source).then((r) => {
      if (!(r instanceof Response)) throw fail('An argument must be provided, which must be a Response or Promise<Response> object');
      if (String(r.headers.get('content-type') || '').trim().toLowerCase() !== 'application/wasm') throw fail("Incorrect response MIME type. Expected 'application/wasm'.");
      if (!r.ok) throw fail('HTTP status code is not ok');
      if (r.bodyUsed) throw fail('Cannot compile WebAssembly.Module from an already read Response');
      return r.arrayBuffer();
    }).then((bytes) => compile(bytes, 'compileStreaming'));
    const methods = {
      compile(bytes) { return compile(bytes, 'compile'); },
      instantiate(source, imports = undefined) {
        if (source instanceof Module) return instantiate(source, imports, 'instantiate');
        return compile(source, 'instantiate').then((module) => instantiate(module, imports, 'instantiate').then((instance) => ({ module, instance })));
      },
      compileStreaming(source) { return fromResponse(source); },
      instantiateStreaming(source, imports = undefined) {
        return fromResponse(source).then((module) => instantiate(module, imports, 'instantiate').then((instance) => ({ module, instance })));
      },
    };
    for (const k of Object.keys(methods)) Object.defineProperty(W, k, { value: methods[k], writable: true, enumerable: true, configurable: true });
  }

  // ---- Members Chrome has that pages look for (FR-JS-14) ----------------------
  // Found with CHROMINOS_API_LOG on Google's pages and reCAPTCHA; each is
  // checked against Chrome by the platform suite. Values are a desktop
  // Chrome's on a fresh profile.
  {
    const illegal = (name) => { throw new TypeError(`Failed to construct '${name}': Illegal constructor`); };
    const KEY = Symbol('internal');
    const S = Symbol('state');
    const state = (o) => { if (!o || !o[S]) throw new TypeError('Illegal invocation'); return o[S]; };
    // An interface whose instances only this prelude makes.
    const iface = (name, Base, members) => {
      const C = Base
        ? { [name]: class extends Base { constructor(k, st) { if (k !== KEY) illegal(name); super(); Object.defineProperty(this, S, { value: st }); } } }[name]
        : { [name]: class { constructor(k, st) { if (k !== KEY) illegal(name); Object.defineProperty(this, S, { value: st }); } } }[name];
      for (const [k, d] of Object.entries(Object.getOwnPropertyDescriptors(members))) {
        Object.defineProperty(C.prototype, k, Object.assign(d, { enumerable: true, configurable: true }));
      }
      delete C.prototype.constructor; // after the members, as in Chrome
      Object.defineProperty(C.prototype, 'constructor', { value: C, writable: true, configurable: true });
      Object.defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
      return C;
    };
    const handler = (o, k) => ({ get() { return state(this)[k] || null; }, set(v) { state(this)[k] = typeof v === 'function' ? v : null; } });
    const expose = {};

    // PerformanceObserver (Performance Timeline §3): entries of the
    // observed types, delivered in a task.
    const PerformanceObserverEntryList = iface('PerformanceObserverEntryList', null, {
      getEntries() { return state(this).slice(); },
      getEntriesByType(t) { return state(this).filter((e) => e.entryType === String(t)); },
      getEntriesByName(n, t) { return state(this).filter((e) => e.name === String(n) && (t === undefined || e.entryType === String(t))); },
    });
    const observers = new Set();
    const supportedEntryTypes = Object.freeze(['element', 'event', 'first-input', 'largest-contentful-paint', 'layout-shift', 'long-animation-frame', 'longtask', 'mark', 'measure', 'navigation', 'paint', 'resource', 'visibility-state']);
    class PerformanceObserver {
      constructor(callback) {
        if (typeof callback !== 'function') throw new TypeError("Failed to construct 'PerformanceObserver': The callback provided as parameter 1 is not a function.");
        Object.defineProperty(this, S, { value: { callback, types: new Set(), buffer: [], queued: false } });
      }
      observe(options) {
        const st = state(this);
        options = options || {};
        if (options.entryTypes === undefined && options.type === undefined) throw new TypeError("Failed to execute 'observe' on 'PerformanceObserver': A Performance Observer MUST have either type or entryTypes, but not both.");
        const types = options.entryTypes !== undefined ? [...options.entryTypes].map(String) : [String(options.type)];
        for (const t of types) if (supportedEntryTypes.includes(t)) st.types.add(t);
        observers.add(this);
        if (options.buffered) for (const e of performance.getEntries()) if (st.types.has(e.entryType)) this[S].buffer.push(e);
        if (st.buffer.length) hm(this, $$queue).call(this);
      }
      disconnect() { const st = state(this); observers.delete(this); st.types.clear(); st.buffer = []; }
      takeRecords() { const st = state(this); const r = st.buffer; st.buffer = []; return r; }
      [$$queue]() {
        const st = this[S];
        if (st.queued) return;
        st.queued = true;
        addTimer(() => {
          st.queued = false;
          const entries = st.buffer;
          st.buffer = [];
          if (entries.length) st.callback.call(this, new PerformanceObserverEntryList(KEY, entries), this);
        }, 0, [], false);
      }
      static get supportedEntryTypes() { return supportedEntryTypes; }
    }
    idl(PerformanceObserver);
    Object.defineProperty(PerformanceObserver, 'supportedEntryTypes', Object.assign(Object.getOwnPropertyDescriptor(PerformanceObserver, 'supportedEntryTypes'), { enumerable: true }));
    perfNotify = (e) => {
      for (const o of observers) if (o[S].types.has(e.entryType)) { o[S].buffer.push(e); hm(o, $$queue).call(o); }
    };
    Object.assign(expose, { PerformanceObserver, PerformanceObserverEntryList });

    // Trusted Types (W3C Trusted Types §2): policies wrap strings; sinks
    // accept the wrappers as strings (no CSP enforces them here).
    const trusted = (name) => iface(name, null, {
      toString() { return state(this).v; },
      toJSON() { return state(this).v; },
    });
    const TrustedHTML = trusted('TrustedHTML');
    const TrustedScript = trusted('TrustedScript');
    const TrustedScriptURL = trusted('TrustedScriptURL');
    const make = (C, fn, policy, kind) => function (input, ...args) {
      const f = state(this).options[fn];
      if (typeof f !== 'function') throw new TypeError(`Failed to execute '${fn}' on 'TrustedTypePolicy': Policy ${policy(this)}'s TrustedTypePolicyOptions did not specify a '${fn}' member.`);
      const r = f.call(undefined, String(input), ...args);
      return new C(KEY, { v: r === null || r === undefined ? '' : String(r), kind });
    };
    const policyName = (p) => state(p).name;
    const TrustedTypePolicy = iface('TrustedTypePolicy', null, {
      get name() { return state(this).name; },
      createHTML: make(TrustedHTML, 'createHTML', policyName),
      createScript: make(TrustedScript, 'createScript', policyName),
      createScriptURL: make(TrustedScriptURL, 'createScriptURL', policyName),
    });
    const emptyHTML = new TrustedHTML(KEY, { v: '' });
    const emptyScript = new TrustedScript(KEY, { v: '' });
    const TrustedTypePolicyFactory = iface('TrustedTypePolicyFactory', EventTarget, {
      createPolicy(name, options) {
        if (arguments.length < 1) throw new TypeError("Failed to execute 'createPolicy' on 'TrustedTypePolicyFactory': 1 argument required, but only 0 present.");
        const o = options || {};
        const p = new TrustedTypePolicy(KEY, { name: String(name), options: { createHTML: o.createHTML, createScript: o.createScript, createScriptURL: o.createScriptURL } });
        if (String(name) === 'default') state(this).defaultPolicy = p;
        return p;
      },
      isHTML(v) { return v instanceof TrustedHTML; },
      isScript(v) { return v instanceof TrustedScript; },
      isScriptURL(v) { return v instanceof TrustedScriptURL; },
      get emptyHTML() { return emptyHTML; },
      get emptyScript() { return emptyScript; },
      get defaultPolicy() { return state(this).defaultPolicy; },
      getAttributeType() { return null; },
      getPropertyType() { return null; },
      get onbeforecreatepolicy() { return state(this).onbeforecreatepolicy || null; },
      set onbeforecreatepolicy(v) { state(this).onbeforecreatepolicy = typeof v === 'function' ? v : null; },
    });
    const trustedTypes = new TrustedTypePolicyFactory(KEY, { defaultPolicy: null });
    Object.assign(expose, { TrustedHTML, TrustedScript, TrustedScriptURL, TrustedTypePolicy, TrustedTypePolicyFactory });
    Object.defineProperty(g, 'trustedTypes', { value: trustedTypes, writable: true, configurable: true, enumerable: true });

    if (!isWorker) {
      // window.chrome: what a page sees without extensions.
      const loadTimes = function loadTimes() {
        const sec = (ms) => ms / 1000;
        return {
          requestTime: sec(timing.navigationStart), startLoadTime: sec(timing.navigationStart), commitLoadTime: sec(timing.responseStart),
          finishDocumentLoadTime: sec(timing.domContentLoadedEventEnd), finishLoadTime: sec(timing.loadEventEnd), firstPaintTime: sec(timing.domContentLoadedEventEnd),
          firstPaintAfterLoadTime: 0, navigationType: 'Other', wasFetchedViaSpdy: true, wasNpnNegotiated: true, npnNegotiatedProtocol: 'h2',
          wasAlternateProtocolAvailable: false, connectionInfo: 'h2',
        };
      };
      const csi = function csi() { return { startE: timing.navigationStart, onloadT: timing.domContentLoadedEventEnd, pageT: vnow, tran: 15 }; };
      const app = {
        isInstalled: false,
        InstallState: { DISABLED: 'disabled', INSTALLED: 'installed', NOT_INSTALLED: 'not_installed' },
        RunningState: { CANNOT_RUN: 'cannot_run', READY_TO_RUN: 'ready_to_run', RUNNING: 'running' },
        getDetails() { return null; },
        getIsInstalled() { return false; },
        installState(cb) { if (typeof cb === 'function') addTimer(() => cb('not_installed'), 0, [], false); },
        runningState() { return 'cannot_run'; },
      };
      Object.defineProperty(g, 'chrome', { value: { loadTimes, csi, app }, writable: true, configurable: true, enumerable: true });

      // Permissions (Permissions §5): every name Chrome knows, `prompt`
      // as on a fresh profile; the ones Chrome grants without asking.
      const PermissionStatus = iface('PermissionStatus', EventTarget, {
        get name() { return state(this).name; },
        get state() { return state(this).state; },
        get onchange() { return state(this).onchange || null; },
        set onchange(v) { state(this).onchange = typeof v === 'function' ? v : null; },
      });
      const permissionNames = ['accelerometer', 'ambient-light-sensor', 'background-fetch', 'background-sync', 'camera', 'captured-surface-control', 'clipboard-read',
        'clipboard-write', 'display-capture', 'fullscreen', 'geolocation', 'gyroscope', 'idle-detection', 'keyboard-lock', 'local-fonts', 'local-network-access',
        'magnetometer', 'microphone', 'midi', 'nfc', 'notifications', 'payment-handler', 'periodic-background-sync', 'persistent-storage', 'pointer-lock', 'push',
        'screen-wake-lock', 'speaker-selection', 'storage-access', 'system-wake-lock', 'top-level-storage-access', 'web-app-installation', 'window-management'];
      const granted = ['accelerometer', 'background-fetch', 'background-sync', 'clipboard-write', 'gyroscope', 'magnetometer', 'midi', 'payment-handler', 'screen-wake-lock'];
      const Permissions = iface('Permissions', null, {
        query(desc) {
          return new Promise((resolve) => {
            if (arguments.length < 1) throw new TypeError("Failed to execute 'query' on 'Permissions': 1 argument required, but only 0 present.");
            if (!desc || typeof desc !== 'object' || desc.name === undefined) throw new TypeError("Failed to execute 'query' on 'Permissions': Failed to read the 'name' property from 'PermissionDescriptor': Required member is undefined.");
            const name = String(desc.name);
            if (!permissionNames.includes(name)) throw new TypeError(`Failed to execute 'query' on 'Permissions': The provided value '${name}' is not a valid enum value of type PermissionName.`);
            resolve(new PermissionStatus(KEY, { name, state: granted.includes(name) ? 'granted' : 'prompt' }));
          });
        },
      });
      // Network Information, Battery Status and Storage (their WICG/W3C
      // specs): a wired, plugged-in desktop on a fast connection.
      const NetworkInformation = iface('NetworkInformation', EventTarget, {
        get effectiveType() { return '4g'; }, get rtt() { return 50; }, get downlink() { return 10; }, get saveData() { return false; },
        get onchange() { return state(this).onchange || null; }, set onchange(v) { state(this).onchange = typeof v === 'function' ? v : null; },
      });
      const batteryMembers = { get charging() { return true; }, get chargingTime() { return 0; }, get dischargingTime() { return Infinity; }, get level() { return 1; } };
      for (const h of ['onchargingchange', 'onchargingtimechange', 'ondischargingtimechange', 'onlevelchange']) Object.defineProperty(batteryMembers, h, Object.assign(handler(null, h), { enumerable: true, configurable: true }));
      const BatteryManager = iface('BatteryManager', EventTarget, batteryMembers);
      const StorageManager = iface('StorageManager', null, {
        estimate() { return Promise.resolve({ quota: 299977904946, usage: 0, usageDetails: {} }); },
        persisted() { return Promise.resolve(false); },
        persist() { return Promise.resolve(false); },
      });
      const permissions = new Permissions(KEY, {});
      const connection = new NetworkInformation(KEY, {});
      let battery = null;
      const storage = new StorageManager(KEY, {});
      Object.assign(expose, { Permissions, PermissionStatus, NetworkInformation, BatteryManager, StorageManager });

      // Navigator as an interface (HTML §8.9.1): its members on the
      // prototype, the object itself with no own properties.
      function Navigator() { illegal(); }
      const UserActivation = iface('UserActivation', null, {
        get hasBeenActive() { state(this); return stickyActivation; },
        get isActive() { state(this); return pageNow() < activeUntil; },
      });
      expose.UserActivation = UserActivation;
      const navValues = Object.assign({}, navigator, { permissions, connection, storage, userActivation: new UserActivation(KEY, {}) });
      navValues.getBattery = function getBattery() {
        if (!battery) battery = Promise.resolve(new BatteryManager(KEY, {}));
        return battery;
      };
      for (const k of Object.keys(navigator)) delete navigator[k];
      for (const [k, v] of Object.entries(navValues)) {
        const d = typeof v === 'function'
          ? { value: v, writable: true }
          : { get() { if (this !== navigator) throw new TypeError('Illegal invocation'); return navValues[k]; } };
        Object.defineProperty(Navigator.prototype, k, Object.assign(d, { enumerable: true, configurable: true }));
      }
      // WebGPU's entry point (FR-WEBGPU-1), loading webgpu.js on first use.
      Object.defineProperty(Navigator.prototype, 'gpu', {
        get() { if (this !== navigator) throw new TypeError('Illegal invocation'); return loadCanvas().gpu(); },
        enumerable: true, configurable: true,
      });
      Object.defineProperty(Navigator.prototype, Symbol.toStringTag, { value: 'Navigator', configurable: true });
      Object.setPrototypeOf(navigator, Navigator.prototype);
      expose.Navigator = Navigator;

      // Screen and ScreenOrientation (CSSOM View §4.3, Screen Orientation).
      const ScreenOrientation = iface('ScreenOrientation', EventTarget, {
        get type() { return vw >= vh ? 'landscape-primary' : 'portrait-primary'; },
        get angle() { return 0; },
        lock() { return Promise.reject(domError('NotSupportedError', 'screen.orientation.lock() is not available on this device.')); },
        unlock() {},
        get onchange() { return state(this).onchange || null; }, set onchange(v) { state(this).onchange = typeof v === 'function' ? v : null; },
      });
      const orientation = new ScreenOrientation(KEY, {});
      const Screen = iface('Screen', EventTarget, {
        get width() { return vw; }, get height() { return vh; }, get availWidth() { return vw; }, get availHeight() { return vh; },
        get availLeft() { return 0; }, get availTop() { return 0; }, get colorDepth() { return 24; }, get pixelDepth() { return 24; },
        get orientation() { return orientation; }, get isExtended() { return false; },
        get onchange() { return state(this).onchange || null; }, set onchange(v) { state(this).onchange = typeof v === 'function' ? v : null; },
      });
      replaceable('screen', ((sc) => () => sc)(new Screen(KEY, {})));
      Object.assign(expose, { Screen, ScreenOrientation });


      // Document members (HTML §3.1, Storage Access, Prerendering).
      Object.defineProperties(Document.prototype, {
        getElementsByName: { value: function getElementsByName(name) {
          const sel = `[name="${String(name).replace(/["\\]/g, '\\$&')}"]`;
          return nodeList(liveItems(() => qsa(this, sel)));
        }, writable: true, enumerable: true, configurable: true },
        contentType: { get() { return parsedTypes.get(this) || 'text/html'; }, enumerable: true, configurable: true },
        prerendering: { get() { return false; }, enumerable: true, configurable: true },
        hasStorageAccess: { value: function hasStorageAccess() { return Promise.resolve(true); }, writable: true, enumerable: true, configurable: true },
        requestStorageAccess: { value: function requestStorageAccess() { return Promise.resolve(); }, writable: true, enumerable: true, configurable: true },
      });

      // HTMLElement members (HTML §6.6.3, §8.5.1, §6.4).
      const focusable = ['a', 'area', 'button', 'frame', 'iframe', 'input', 'object', 'select', 'textarea'];
      const nonces = new WeakMap();
      Object.defineProperties(HTMLElement.prototype, {
        tabIndex: {
          get() {
            const v = /^\s*([+-]?\d+)/.exec(aGet(this, 'tabindex') || '');
            if (v) return Math.max(-2147483648, Math.min(2147483647, parseInt(v[1], 10)));
            return focusable.includes(this.localName) || this.isContentEditable ? 0 : -1;
          },
          set(v) { aSet(this, 'tabindex', String(v | 0)); },
          enumerable: true, configurable: true,
        },
        nonce: {
          get() { return nonces.has(this) ? nonces.get(this) : aGet(this, 'nonce') || ''; },
          set(v) { nonces.set(this, String(v)); },
          enumerable: true, configurable: true,
        },
      });
      for (const k of ['autofocus', 'inert']) {
        if (!Object.prototype.hasOwnProperty.call(HTMLElement.prototype, k)) {
          Object.defineProperty(HTMLElement.prototype, k, { get() { return aHas(this, k); }, set(v) { aToggle(this, k, !!v); }, enumerable: true, configurable: true });
        }
      }
      // autocomplete (HTML §4.10.18.7.1): the form's is `on` or `off`;
      // a control's is its value's tokens, lowercased.
      const FIELDS = new Set(('name honorific-prefix given-name additional-name family-name honorific-suffix nickname organization-title username '
        + 'new-password current-password one-time-code organization street-address address-line1 address-line2 address-line3 address-level4 address-level3 '
        + 'address-level2 address-level1 country country-name postal-code cc-name cc-given-name cc-additional-name cc-family-name cc-number cc-exp '
        + 'cc-exp-month cc-exp-year cc-csc cc-type transaction-currency transaction-amount language bday bday-day bday-month bday-year sex url photo').split(' '));
      const CONTACT = new Set('tel tel-country-code tel-national tel-area-code tel-local tel-local-prefix tel-local-suffix tel-extension email impp'.split(' '));
      // The tokens when they make a valid autofill detail list, else ''.
      const detailTokens = (t) => {
        if (t.length === 1 && (t[0] === 'on' || t[0] === 'off')) return t[0];
        let i = t.length - 1;
        if (!t.length) return '';
        if (t[i] === 'webauthn') i -= 1;
        if (i < 0) return 'webauthn';
        if (CONTACT.has(t[i])) { i -= 1; if (/^(home|work|mobile|fax|pager)$/.test(t[i])) i -= 1; } else if (FIELDS.has(t[i])) i -= 1; else return '';
        if (t[i] === 'shipping' || t[i] === 'billing') i -= 1;
        if (i >= 0 && t[i].startsWith('section-')) i -= 1;
        return i < 0 ? t.join(' ') : '';
      };
      const autocomplete = (form) => ({
        get() {
          const v = (aGet(this, 'autocomplete') || '').trim().toLowerCase();
          return form ? (v === 'off' ? 'off' : 'on') : detailTokens(v.split(/\s+/).filter(Boolean));
        },
        set(v) { aSet(this, 'autocomplete', String(v)); },
        enumerable: true, configurable: true,
      });
      Object.defineProperty(g.HTMLFormElement.prototype, 'autocomplete', autocomplete(true));
      for (const c of ['HTMLInputElement', 'HTMLSelectElement', 'HTMLTextAreaElement']) Object.defineProperty(g[c].prototype, 'autocomplete', autocomplete(false));

      // WebKitCSSMatrix: Chrome's alias of DOMMatrix (canvas.js defines it).
      Object.defineProperty(g, 'WebKitCSSMatrix', {
        get() { return g.DOMMatrix; },
        set(v) { Object.defineProperty(g, 'WebKitCSSMatrix', { value: v, writable: true, configurable: true }); },
        configurable: true,
      });

      // ---- members on the interfaces Chrome puts them on (DOM, HTML).
      // Polyfills such as ShadyDOM copy native members by reading each
      // prototype's own descriptors, so the place matters.
      const method = (f) => ({ value: f, writable: true, enumerable: true, configurable: true });
      const accessor = (get, set) => ({ get, set, enumerable: true, configurable: true });
      // HTMLElement and SVGElement (HTMLOrSVGElement, ElementCSSInlineStyle).
      for (const k of ['style', 'dataset', 'hidden', 'click', 'attachInternals']) {
        const d = Object.getOwnPropertyDescriptor(Element.prototype, k);
        if (!d) continue;
        Object.defineProperty(HTMLElement.prototype, k, d);
        if (k === 'style' || k === 'dataset') Object.defineProperty(SVGElement.prototype, k, d);
        delete Element.prototype[k];
      }
      // HTMLOrSVGElement's focus members and GlobalEventHandlers.
      for (const k of Object.getOwnPropertyNames(HTMLElement.prototype)) {
        if (/^on|^(autofocus|nonce)$/.test(k) && !(k in SVGElement.prototype)) Object.defineProperty(SVGElement.prototype, k, Object.getOwnPropertyDescriptor(HTMLElement.prototype, k));
      }
      const reflectBool = (attr) => accessor(function () { return aHas(this, attr); }, function (v) { aToggle(this, attr, !!v); });
      const reflectStr = (attr, dflt = '') => accessor(function () { const v = aGet(this, attr); return v === null ? dflt : v; }, function (v) { aSet(this, attr, String(v)); });
      const editable = (el) => {
        for (let n = el; n && n.nodeType === 1; n = n.parentNode) {
          const v = aGet(n, 'contenteditable');
          if (v === null) continue;
          if (v === '' || v.toLowerCase() === 'true' || v.toLowerCase() === 'plaintext-only') return true;
          if (v.toLowerCase() === 'false') return false;
        }
        return false;
      };
      Object.defineProperties(HTMLElement.prototype, {
        accessKey: reflectStr('accesskey'),
        autocapitalize: reflectStr('autocapitalize'),
        autocorrect: accessor(function () { return (aGet(this, 'autocorrect') || '').toLowerCase() !== 'off'; }, function (v) { aSet(this, 'autocorrect', v ? 'on' : 'off'); }),
        contentEditable: accessor(function () {
          const v = aGet(this, 'contenteditable');
          if (v === null) return 'inherit';
          const l = v.toLowerCase();
          return l === '' || l === 'true' ? 'true' : l === 'false' ? 'false' : l === 'plaintext-only' ? 'plaintext-only' : 'inherit';
        }, function (v) {
          const l = String(v).toLowerCase();
          if (l === 'inherit') aRemove(this, 'contenteditable');
          else if (l === 'true' || l === 'false' || l === 'plaintext-only') aSet(this, 'contenteditable', l);
          else throw domError('SyntaxError', `Failed to set the 'contentEditable' property on 'HTMLElement': The value provided ('${v}') is not one of 'true', 'false', 'plaintext-only', or 'inherit'.`);
        }),
        isContentEditable: accessor(function () { return editable(this); }),
        draggable: accessor(function () {
          const v = (aGet(this, 'draggable') || '').toLowerCase();
          if (v === 'true') return true;
          if (v === 'false') return false;
          return this.localName === 'img' || (this.localName === 'a' && aHas(this, 'href'));
        }, function (v) { aSet(this, 'draggable', v ? 'true' : 'false'); }),
        spellcheck: accessor(function () { return (aGet(this, 'spellcheck') || '').toLowerCase() !== 'false'; }, function (v) { aSet(this, 'spellcheck', v ? 'true' : 'false'); }),
        translate: accessor(function () {
          for (let n = this; n && n.nodeType === 1; n = n.parentNode) {
            const v = aGet(n, 'translate');
            if (v !== null) return v.toLowerCase() !== 'no';
          }
          return true;
        }, function (v) { aSet(this, 'translate', v ? 'yes' : 'no'); }),
        inputMode: reflectStr('inputmode'),
        enterKeyHint: reflectStr('enterkeyhint'),
        virtualKeyboardPolicy: reflectStr('virtualkeyboardpolicy'),
        writingSuggestions: accessor(function () { return (aGet(this, 'writingsuggestions') || '').toLowerCase() === 'false' ? 'false' : 'true'; }, function (v) { aSet(this, 'writingsuggestions', String(v)); }),
        outerText: accessor(function () { return this.innerText; }, function (v) { this.replaceWith(document.createTextNode(String(v))); }),
        popover: accessor(function () {
          const v = aGet(this, 'popover');
          if (v === null) return null;
          const l = v.toLowerCase();
          return l === 'manual' || l === 'hint' ? l : 'auto';
        }, function (v) { if (v === null) aRemove(this, 'popover'); else aSet(this, 'popover', String(v)); }),
        showPopover: method(function showPopover() { if (this[$$popoverOpen]) return; this[$$popoverOpen] = true; H('popover', me(this), true); this.dispatchEvent(new ToggleEvent('toggle', { oldState: 'closed', newState: 'open' })); }),
        hidePopover: method(function hidePopover() { if (!this[$$popoverOpen]) return; this[$$popoverOpen] = false; H('popover', me(this), false); this.dispatchEvent(new ToggleEvent('toggle', { oldState: 'open', newState: 'closed' })); }),
        togglePopover: method(function togglePopover(force) {
          const open = force === undefined ? !this[$$popoverOpen] : !!force;
          if (open) this.showPopover(); else this.hidePopover();
          return open;
        }),
      });
      // Element.
      const ARIA = ['ariaAtomic', 'ariaAutoComplete', 'ariaBrailleLabel', 'ariaBrailleRoleDescription', 'ariaBusy', 'ariaChecked', 'ariaColCount',
        'ariaColIndex', 'ariaColIndexText', 'ariaColSpan', 'ariaCurrent', 'ariaDescription', 'ariaDisabled', 'ariaExpanded', 'ariaHasPopup',
        'ariaHidden', 'ariaInvalid', 'ariaKeyShortcuts', 'ariaLabel', 'ariaLevel', 'ariaLive', 'ariaModal', 'ariaMultiLine', 'ariaMultiSelectable',
        'ariaOrientation', 'ariaPlaceholder', 'ariaPosInSet', 'ariaPressed', 'ariaReadOnly', 'ariaRelevant', 'ariaRequired', 'ariaRoleDescription',
        'ariaRowCount', 'ariaRowIndex', 'ariaRowIndexText', 'ariaRowSpan', 'ariaSelected', 'ariaSetSize', 'ariaSort', 'ariaValueMax', 'ariaValueMin',
        'ariaValueNow', 'ariaValueText'];
      for (const k of ARIA) {
        // Keep an existing reflection if one is defined elsewhere.
        if (Object.prototype.hasOwnProperty.call(Element.prototype, k)) continue;
        const attr = 'aria-' + k.slice(4).toLowerCase();
        const d = Object.getOwnPropertyDescriptor(HTMLElement.prototype, k);
        Object.defineProperty(Element.prototype, k, d || accessor(function () { return aGet(this, attr); },
          function (v) { if (v === null) aRemove(this, attr); else aSet(this, attr, String(v)); }));
        if (d) delete HTMLElement.prototype[k];
      }
      if (!Object.prototype.hasOwnProperty.call(Element.prototype, 'role')) {
        Object.defineProperty(Element.prototype, 'role', accessor(function () { return aGet(this, 'role'); },
          function (v) { if (v === null) aRemove(this, 'role'); else aSet(this, 'role', String(v)); }));
      }
      const pointerCaptures = new Map();
      Object.defineProperties(Element.prototype, {
        hasAttributes: method(function hasAttributes() { return this.attributes.length > 0; }),
        hasAttributeNS: method(function hasAttributeNS(_, n) { return aHas(this, n); }),
        removeAttributeNS: method(function removeAttributeNS(_, n) { aRemove(this, n); }),
        getAttributeNode: method(function getAttributeNode(n) { return attrNode(this, String(n).toLowerCase()); }),
        getAttributeNodeNS: method(function getAttributeNodeNS(_, n) { return attrNode(this, String(n)); }),
        setAttributeNode: method(function setAttributeNode(a) { return attrAttach(this, a, "setAttributeNode' on 'Element"); }),
        setAttributeNodeNS: method(function setAttributeNodeNS(a) { return this.setAttributeNode(a); }),
        removeAttributeNode: method(function removeAttributeNode(a) { aRemove(this, a.name); return a; }),
        getElementsByTagNameNS: method(function getElementsByTagNameNS(_, n) { return this.getElementsByTagName(n); }),
        prefix: accessor(function () { return null; }),
        part: accessor(function () { return new DOMTokenList(this, 'part'); }, function (v) { aSet(this, 'part', String(v)); }),
        getHTML: method(function getHTML() { return this.innerHTML; }),
        setHTMLUnsafe: method(function setHTMLUnsafe(html) { this.innerHTML = html; }),
        setHTML: method(function setHTML(html) { this.innerHTML = html; }),
        moveBefore: method(function moveBefore(n, ref) { return this.insertBefore(n, ref); }),
        scrollIntoViewIfNeeded: method(function scrollIntoViewIfNeeded() { this.scrollIntoView(); }),
        animate: method(function animate(keyframes, options) {
          if (arguments.length < 1) throw new TypeError("Failed to execute 'animate' on 'Element': 1 argument required, but only 0 present.");
          return makeAnimation(this, keyframes, options);
        }),
        getAnimations: method(function getAnimations(opts) { return animationsIn(this, !!(opts && opts.subtree)); }),
        setPointerCapture: method(function setPointerCapture(id) { pointerCaptures.set(id, this); }),
        releasePointerCapture: method(function releasePointerCapture(id) { if (pointerCaptures.get(id) === this) pointerCaptures.delete(id); }),
        hasPointerCapture: method(function hasPointerCapture(id) { return pointerCaptures.get(id) === this; }),
        requestFullscreen: method(function requestFullscreen() { return Promise.reject(new TypeError('Permissions check failed')); }),
        webkitRequestFullscreen: method(function webkitRequestFullscreen() {}),
        webkitRequestFullScreen: method(function webkitRequestFullScreen() {}),
        requestPointerLock: method(function requestPointerLock() { return Promise.reject(domError('NotSupportedError', 'Pointer lock is not supported.')); }),
        currentCSSZoom: accessor(function () { return 1; }),
      });
      for (const n of ['onbeforecopy', 'onbeforecut', 'onbeforepaste', 'onfullscreenchange', 'onfullscreenerror', 'onsearch', 'onwebkitfullscreenchange', 'onwebkitfullscreenerror']) {
        for (const P of [Element.prototype, Document.prototype]) {
          if (!Object.prototype.hasOwnProperty.call(P, n)) Object.defineProperty(P, n, accessor(function () { return (this[$$h] && this[$$h][n.slice(2)]) || null; }, function (f) { (this[$$h] || (this[$$h] = Object.create(null)))[n.slice(2)] = typeof f === 'function' ? f : null; }));
        }
      }
      // A finished Web Animation, for code that only awaits it.
      // Element.animate (Web Animations §6.4): a KeyframeEffect played
      // on the document timeline.
      function makeAnimation(el, keyframes, options) {
        const a = new Animation(new KeyframeEffect(el, keyframes, options), timelineOf(document));
        if (options && typeof options === 'object' && options.id !== undefined) a.id = options.id;
        a.play();
        return a;
      }
      // Node.
      Object.defineProperties(Node.prototype, {
        // An about:blank document's base URL is its creator's (HTML §2.4.3
        // "fallback base URL").
        baseURI: accessor(function () {
          const b = document.querySelector('base[href]');
          const fallback = location.protocol === 'about:' && inheritedOrigin ? H('fallbackBase') || location.href : location.href;
          try { return b ? new URL(aGet(b, 'href'), fallback).href : fallback; } catch (e) { return fallback; }
        }),
        normalize: method(function normalize() {
          for (const c of [...this.childNodes]) {
            if (c.nodeType === 1) { c.normalize(); continue; }
            if (c.nodeType !== 3) continue;
            if (c.data === '') { c.remove(); continue; }
            let t = '';
            for (let n = c.nextSibling; n && n.nodeType === 3; n = c.nextSibling) { t += n.data; n.remove(); }
            if (t) c.data += t;
          }
        }),
        lookupNamespaceURI: method(function lookupNamespaceURI(p) { return p === null || p === undefined || p === '' ? 'http://www.w3.org/1999/xhtml' : null; }),
        lookupPrefix: method(function lookupPrefix() { return null; }),
        isDefaultNamespace: method(function isDefaultNamespace(ns) { return ns === 'http://www.w3.org/1999/xhtml'; }),
      });
      // CharacterData (DOM §4.10) and Text.
      const cdIndex = (cd, offset, op) => {
        offset = Number(offset) >>> 0;
        if (offset > cd.length) throw domError('IndexSizeError', `Failed to execute '${op}' on 'CharacterData': The offset ${offset} is greater than the node's length (${cd.length}).`);
        return offset;
      };
      Object.defineProperties(CharacterData.prototype, {
        appendData: method(function appendData(s) { this.data += String(s); }),
        insertData: method(function insertData(o, s) { o = cdIndex(this, o, 'insertData'); this.data = this.data.slice(0, o) + String(s) + this.data.slice(o); }),
        deleteData: method(function deleteData(o, n) { o = cdIndex(this, o, 'deleteData'); this.data = this.data.slice(0, o) + this.data.slice(o + (Number(n) >>> 0)); }),
        replaceData: method(function replaceData(o, n, s) { o = cdIndex(this, o, 'replaceData'); this.data = this.data.slice(0, o) + String(s) + this.data.slice(o + (Number(n) >>> 0)); }),
        substringData: method(function substringData(o, n) { o = cdIndex(this, o, 'substringData'); return this.data.substr(o, Number(n) >>> 0); }),
        before: method(Element.prototype.before),
        after: method(Element.prototype.after),
        replaceWith: method(Element.prototype.replaceWith),
        previousElementSibling: accessor(function () { let n = this.previousSibling; while (n && n.nodeType !== 1) n = n.previousSibling; return n; }),
        nextElementSibling: accessor(function () { let n = this.nextSibling; while (n && n.nodeType !== 1) n = n.nextSibling; return n; }),
      });
      Object.defineProperty(Text.prototype, 'splitText', method(function splitText(o) {
        o = cdIndex(this, o, 'splitText');
        const rest = document.createTextNode(this.data.slice(o));
        this.data = this.data.slice(0, o);
        if (this.parentNode) this.parentNode.insertBefore(rest, this.nextSibling);
        return rest;
      }));
      // Document.
      const docLegacy = { alinkColor: '', bgColor: '', fgColor: '', linkColor: '', vlinkColor: '' };
      let designMode = 'off';
      Object.defineProperties(Document.prototype, {
        createAttribute: method(function createAttribute(n) { return attrDetached(String(n).toLowerCase(), ''); }),
        createAttributeNS: method(function createAttributeNS(_, n) { return this.createAttribute(String(n).replace(/^.*:/, '')); }),
        createCDATASection: method(function createCDATASection() { throw domError('NotSupportedError', "Failed to execute 'createCDATASection' on 'Document': This operation is not supported for HTML documents."); }),
        createProcessingInstruction: method(function createProcessingInstruction() { throw domError('NotSupportedError', 'Processing instructions are not supported here.'); }),
        getElementsByTagNameNS: method(function getElementsByTagNameNS(_, n) { return this.getElementsByTagName(n); }),
        dir: accessor(function () { const h = this.documentElement; const v = h && (aGet(h, 'dir') || '').toLowerCase(); return v === 'ltr' || v === 'rtl' || v === 'auto' ? v : ''; },
          function (v) { if (this.documentElement) aSet(this.documentElement, 'dir', String(v)); }),
        // The host of the document's origin (HTML §7.5.2).
        domain: accessor(function () { try { return new URL(docOrigin()).hostname; } catch (e) { return ''; } }, function () {}),
        designMode: accessor(function () { return designMode; }, function (v) { designMode = String(v).toLowerCase() === 'on' ? 'on' : 'off'; }),
        lastModified: accessor(function () {
          const d = new Date(), p = (x) => String(x).padStart(2, '0');
          return `${p(d.getMonth() + 1)}/${p(d.getDate())}/${d.getFullYear()} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
        }),
        inputEncoding: accessor(function () { return 'UTF-8'; }),
        xmlEncoding: accessor(function () { return null; }),
        xmlVersion: accessor(function () { return null; }, function () {}),
        xmlStandalone: accessor(function () { return false; }, function () {}),
        rootElement: accessor(function () { return null; }),
        // [LegacyLenientSetter]: assigning does nothing, and does not throw in strict mode.
        fullscreen: accessor(function () { return false; }, function () {}),
        fullscreenEnabled: accessor(function () { return policyAllows('fullscreen'); }, function () {}),
        featurePolicy: accessor(function () { return policyOf(this); }),
        timeline: accessor(function () { return timelineOf(this); }),
        fullscreenElement: accessor(function () { return null; }, function () {}),
        webkitIsFullScreen: accessor(function () { return false; }),
        webkitFullscreenEnabled: accessor(function () { return false; }),
        webkitFullscreenElement: accessor(function () { return null; }),
        webkitCurrentFullScreenElement: accessor(function () { return null; }),
        webkitHidden: accessor(function () { return this.hidden; }),
        webkitVisibilityState: accessor(function () { return this.visibilityState; }),
        pictureInPictureEnabled: accessor(function () { return false; }),
        pictureInPictureElement: accessor(function () { return null; }),
        pointerLockElement: accessor(function () { return null; }),
        wasDiscarded: accessor(function () { return false; }),
        exitFullscreen: method(function exitFullscreen() { return Promise.reject(new TypeError('Document not active')); }),
        webkitExitFullscreen: method(function webkitExitFullscreen() {}),
        webkitCancelFullScreen: method(function webkitCancelFullScreen() {}),
        exitPictureInPicture: method(function exitPictureInPicture() { return Promise.reject(domError('InvalidStateError', 'There is no Picture-in-Picture element in this document.')); }),
        exitPointerLock: method(function exitPointerLock() {}),
        execCommand: method(function execCommand() { return false; }),
        queryCommandEnabled: method(function queryCommandEnabled() { return false; }),
        queryCommandIndeterm: method(function queryCommandIndeterm() { return false; }),
        queryCommandState: method(function queryCommandState() { return false; }),
        queryCommandSupported: method(function queryCommandSupported() { return false; }),
        queryCommandValue: method(function queryCommandValue() { return ''; }),
        captureEvents: method(function captureEvents() {}),
        releaseEvents: method(function releaseEvents() {}),
        clear: method(function clear() {}),
        getAnimations: method(function getAnimations() { return animationsIn(this, true); }),
        moveBefore: method(function moveBefore(n, ref) { return this.insertBefore(n, ref); }),
        caretRangeFromPoint: method(function caretRangeFromPoint(x, y) {
          const el = this.elementFromPoint(x, y);
          if (!el) return null;
          const r = new Range();
          r.setStart(el, 0);
          r.setEnd(el, 0);
          return r;
        }),
      });
      for (const [k, v] of Object.entries(docLegacy)) {
        Object.defineProperty(Document.prototype, k, accessor(function () { return this[$$legacy] && k in this[$$legacy] ? this[$$legacy][k] : v; },
          function (x) { (this[$$legacy] || (this[$$legacy] = {}))[k] = String(x); }));
      }
      for (const n of ['onreadystatechange', 'onvisibilitychange', 'onfreeze', 'onresume', 'onpointerlockchange', 'onpointerlockerror', 'onprerenderingchange']) {
        if (!Object.prototype.hasOwnProperty.call(Document.prototype, n)) {
          Object.defineProperty(Document.prototype, n, accessor(function () { return (this[$$h] && this[$$h][n.slice(2)]) || null; }, function (f) { (this[$$h] || (this[$$h] = Object.create(null)))[n.slice(2)] = typeof f === 'function' ? f : null; }));
        }
      }
      // Instance properties of `document` that Chrome defines on the
      // prototype.
      if (!Object.prototype.hasOwnProperty.call(Document.prototype, 'doctype')) {
        const own = Object.getOwnPropertyDescriptor(document, 'doctype');
        Object.defineProperty(Document.prototype, 'doctype', own && own.get ? own : accessor(function () { return [...this.childNodes].find((n) => n.nodeType === 10) || null; }));
        if (own) delete document.doctype;
      }
      // Ranges (DOM §5.5): boundary comparisons and content operations.
      for (const [k, v] of [['START_TO_START', 0], ['START_TO_END', 1], ['END_TO_END', 2], ['END_TO_START', 3]]) {
        Object.defineProperty(Range, k, { value: v, enumerable: true });
        Object.defineProperty(Range.prototype, k, { value: v, enumerable: true });
      }
      // Compares boundary point (a, ao) with (b, bo): -1, 0 or 1.
      const comparePoints = (a, ao, b, bo) => {
        if (a === b) return ao === bo ? 0 : ao < bo ? -1 : 1;
        const pos = a.compareDocumentPosition(b);
        if (pos & Node.DOCUMENT_POSITION_CONTAINED_BY) {
          let child = b;
          while (child.parentNode !== a) child = child.parentNode;
          return indexOf(child) < ao ? 1 : -1;
        }
        if (pos & Node.DOCUMENT_POSITION_CONTAINS) return -comparePoints(b, bo, a, ao);
        return pos & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1;
      };
      // The nodes a range fully or partly covers, outermost first.
      const rangeChildren = (r, op) => {
        const frag = document.createDocumentFragment();
        const sc = r.startContainer, ec = r.endContainer;
        if (sc === ec && (sc.nodeType === 3 || sc.nodeType === 8)) {
          frag.appendChild(document.createTextNode(sc.data.slice(r.startOffset, r.endOffset)));
          if (op === 'extract') sc.data = sc.data.slice(0, r.startOffset) + sc.data.slice(r.endOffset);
          return frag;
        }
        const anc = r.commonAncestorContainer;
        for (const c of [...anc.childNodes]) {
          const startCmp = comparePoints(anc, indexOf(c) + 1, sc, r.startOffset);
          const endCmp = comparePoints(anc, indexOf(c), ec, r.endOffset);
          if (startCmp <= 0 || endCmp >= 0) continue;
          frag.appendChild(op === 'extract' ? c : c.cloneNode(true));
        }
        return frag;
      };
      Object.defineProperties(Range.prototype, {
        compareBoundaryPoints: method(function compareBoundaryPoints(how, src) {
          const [a, ao] = how === 0 || how === 3 ? [this.startContainer, this.startOffset] : [this.endContainer, this.endOffset];
          const [b, bo] = how === 0 || how === 1 ? [src.startContainer, src.startOffset] : [src.endContainer, src.endOffset];
          if (how === 1) return comparePoints(this.endContainer, this.endOffset, src.startContainer, src.startOffset);
          if (how === 3) return comparePoints(this.startContainer, this.startOffset, src.endContainer, src.endOffset);
          return comparePoints(a, ao, b, bo);
        }),
        comparePoint: method(function comparePoint(n, o) {
          if (comparePoints(n, o, this.startContainer, this.startOffset) < 0) return -1;
          if (comparePoints(n, o, this.endContainer, this.endOffset) > 0) return 1;
          return 0;
        }),
        isPointInRange: method(function isPointInRange(n, o) { return this.comparePoint(n, o) === 0; }),
        intersectsNode: method(function intersectsNode(n) {
          const p = n.parentNode;
          if (!p) return true;
          const i = indexOf(n);
          return comparePoints(p, i, this.endContainer, this.endOffset) < 0 && comparePoints(p, i + 1, this.startContainer, this.startOffset) > 0;
        }),
        cloneContents: method(function cloneContents() { return rangeChildren(this, 'clone'); }),
        extractContents: method(function extractContents() { const f = rangeChildren(this, 'extract'); this.collapse(true); return f; }),
        surroundContents: method(function surroundContents(el) { const f = this.extractContents(); el.appendChild(f); this.insertNode(el); this.selectNode(el); }),
        createContextualFragment: method(function createContextualFragment(html) {
          const t = document.createElement('template');
          t.innerHTML = String(html);
          return document.importNode(t.content, true);
        }),
        expand: method(function expand() {}),
      });
      // ShadowRoot.
      Object.defineProperties(ShadowRoot.prototype, {
        getSelection: method(function getSelection() { return document.getSelection(); }),
        setHTML: method(function setHTML(h) { this.innerHTML = h; }),
        getAnimations: method(function getAnimations() { return animationsIn(this, true); }),
        onslotchange: accessor(function () { return (this[$$h] && this[$$h].slotchange) || null; }, function (f) { (this[$$h] || (this[$$h] = Object.create(null))).slotchange = typeof f === 'function' ? f : null; }),
      });
      // HTMLTemplateElement's declarative shadow root reflections.
      Object.defineProperties(g.HTMLTemplateElement.prototype, {
        shadowRootDelegatesFocus: reflectBool('shadowrootdelegatesfocus'),
        shadowRootClonable: reflectBool('shadowrootclonable'),
        shadowRootSerializable: reflectBool('shadowrootserializable'),
        shadowRootSlotAssignment: reflectStr('shadowrootslotassignment', 'named'),
      });
    }
    for (const [k, v] of Object.entries(expose)) Object.defineProperty(g, k, { value: v, writable: true, configurable: true });
  }

  // CHROMINOS_API_LOG=1 (debugging sites): log each member a page looks up
  // that this engine does not have, once per context, so a site that fails
  // shows which web APIs it reached for. A logging proxy is put between
  // the probed objects and the end of their prototype chains, where only
  // lookups that found nothing arrive.
  if (H('apiLog')) {
    const seen = new Set();
    const skip = new Set(['then', 'toJSON', 'constructor', 'prototype', 'length', 'name', 'nodeType', 'Symbol(Symbol.toPrimitive)']);
    const probe = (obj, label) => {
      const proto = Object.getPrototypeOf(obj);
      if (!proto) return;
      const note = (t, p) => {
        if (typeof p !== 'string' || p.startsWith('__') || /^on[a-zA-Z]/.test(p) || skip.has(p) || p in t) return;
        const k = label + '.' + p;
        if (!seen.has(k)) { seen.add(k); H('log', 'info', 'missing API ' + k); }
      };
      try {
        Object.setPrototypeOf(obj, new Proxy(proto, {
          get(t, p, r) { note(t, p); return Reflect.get(t, p, r); },
          has(t, p) { note(t, p); return Reflect.has(t, p); },
        }));
      } catch (e) { /* not extensible */ }
    };
    // Window members and globals, then every DOM object (elements, the
    // document, events targets), then navigator and screen.
    const top = (o) => { while (Object.getPrototypeOf(o) && Object.getPrototypeOf(o) !== Object.prototype) o = Object.getPrototypeOf(o); return o; };
    probe(top(g), 'window');
    if (EventTarget.prototype !== top(g)) probe(EventTarget.prototype, 'dom');
    if (g.navigator) probe(top(g.navigator), 'navigator');
    if (g.screen) probe(top(g.screen), 'screen');
  }
  // What a blank frame's window is given: the globals as they are now,
  // before any page script.
  if (!isWorker) platformGlobals = Object.getOwnPropertyNames(g).map((k) => [k, Object.getOwnPropertyDescriptor(g, k)]);
  platformChrome = g.chrome || null;
  // An extension's own page or background worker has `chrome` (ADR-0060).
  {
    const info = H('ext', 'info', '{}');
    if (info) Object.defineProperty(g, 'chrome', { value: extension().own(JSON.parse(info)), writable: true, configurable: true, enumerable: true });
  }

  // Platform functions are built-in function objects: converted to a
  // string they give the NativeFunction form (ECMA-262 §20.2.3.5), not
  // the source this prelude happens to implement them with. Libraries
  // test `/native code/` to tell a real `fetch`, `Promise` or
  // `querySelector` from a polyfill or a page's patch. Every function
  // reachable from the globals now (interfaces, their prototypes' methods
  // and accessors, statics, and objects like `navigator`) is recorded;
  // what pages define later prints its own source.
  // Operations a page takes from another window and calls on this one's
  // objects act on their receiver, as Web IDL's do (§3.7.6): libraries
  // keep pristine copies of `setTimeout`, `History.prototype.pushState`
  // or `Document.prototype.createElement` from a blank frame and call them
  // on the page's own window, history or document (ADR-0070). Each such
  // member checks its receiver and, when it is another window's, runs
  // that window's own.
  let awareWindow = null;
  const pristine = { window: Object.create(null), history: Object.create(null), document: Object.create(null) };
  if (world) {
    const ownerOf = (kind, obj) => {
      if (obj === null || (typeof obj !== 'object' && typeof obj !== 'function')) return null;
      for (const r of world.realms.values()) if (r[kind] === obj && !r.closed) return r;
      return null;
    };
    // Objects of the kind that are no realm's own: inert documents.
    const isKind = {
      window: (o) => otherWindows.has(o),
      history: () => false,
      document: (o) => isNodeV(o) && nType(o) === 9,
    };
    // Web IDL §3.7.6: an operation that returns a promise rejects it.
    const wrongReceiver = (name) => {
      const e = new TypeError(name === 'fetch' ? "Failed to execute 'fetch' on 'Window': Illegal invocation" : 'Illegal invocation');
      if (name === 'fetch') return new Promise((_, reject) => reject(e));
      throw e;
    };
    const receiverAware = (f, kind, key, self) => {
      if (typeof f !== 'function') return f;
      pristine[kind][key] = f;
      const name = f.name || key;
      const w = { [name](...args) {
        if (this !== self && this !== undefined && this !== null) {
          const r = world.realms.size > 1 ? ownerOf(kind, this) : null;
          if (r && r.key !== realmKey && r.pristine[kind][key]) return r.pristine[kind][key].apply(this, args);
          if (!r && !isKind[kind](this)) return wrongReceiver(name);
        }
        return f.apply(this, args);
      } }[name];
      Object.defineProperty(w, 'length', { value: f.length, configurable: true });
      return w;
    };
    const aware = (holder, keys, kind, self) => {
      for (const k of keys) {
        if (typeof k !== 'string' || k === 'constructor') continue;
        const d = Object.getOwnPropertyDescriptor(holder, k);
        if (!d || !d.configurable) continue;
        if ('value' in d) {
          if (typeof d.value === 'function' && !/^[A-Z]/.test(k)) Object.defineProperty(holder, k, { ...d, value: receiverAware(d.value, kind, k, self) });
        } else {
          Object.defineProperty(holder, k, { ...d, get: d.get && receiverAware(d.get, kind, 'get ' + k, self), set: d.set && receiverAware(d.set, kind, 'set ' + k, self) });
        }
      }
    };
    const windowNames = ('setTimeout setInterval clearTimeout clearInterval requestAnimationFrame cancelAnimationFrame requestIdleCallback '
      + 'cancelIdleCallback fetch getComputedStyle matchMedia getSelection scrollTo scroll scrollBy open postMessage').split(' ');
    // (The attributes are made aware below, as the window's accessors.)
    const windowOperations = ('alert atob blur btoa captureEvents close confirm find focus moveBy moveTo print prompt '
      + 'queueMicrotask releaseEvents reportError resizeBy resizeTo stop structuredClone webkitCancelAnimationFrame webkitRequestAnimationFrame').split(' ');
    aware(g, isWorker ? windowNames : windowNames.concat(windowOperations), 'window', g);
    awareWindow = (k, d) => {
      const w = { ...d };
      for (const part of ['get', 'set']) {
        const f = d[part];
        if (!f) continue;
        w[part] = receiverAware(f, 'window', part + ' ' + k, g);
        Object.defineProperty(w[part], 'name', { value: part + ' ' + k, configurable: true });
        natives.set(w[part], part + ' ' + k);
      }
      return w;
    };
    // `postMessage` is native code, so that the incumbent realm (HTML
    // §8.1.4.4) is its caller's, which it hands on to whichever window's
    // `postMessage` runs (`world.caller`): the message's `source`.
    const pm = Object.getOwnPropertyDescriptor(g, 'postMessage');
    if (withIncumbent && pm && pm.configurable && typeof pm.value === 'function') {
      const inner = pm.value;
      const outer = withIncumbent(function postMessage(from, ...a) {
        if (a.length < 1) throw new TypeError("Failed to execute 'postMessage' on 'Window': 1 argument required, but only 0 present.");
        const was = world.caller;
        world.caller = from;
        try { return inner.apply(this, a); } finally { world.caller = was; }
      }, 'postMessage', 1);
      if (outer) Object.defineProperty(g, 'postMessage', { ...pm, value: outer });
    }
    if (!isWorker) {
      aware(History.prototype, Reflect.ownKeys(History.prototype), 'history', history);
      aware(Document.prototype, Reflect.ownKeys(Document.prototype), 'document', document);
    }
  }
  const natives = world ? world.natives : new WeakMap();
  const record = (f, name) => { if (typeof f === 'function' && !natives.has(f)) natives.set(f, name); };
  const recordMembers = (o) => {
    for (const k of Reflect.ownKeys(o)) {
      let d;
      try { d = Object.getOwnPropertyDescriptor(o, k); } catch (e) { continue; }
      if (!d) continue;
      const name = typeof k === 'symbol' ? `[${k.description}]` : k;
      if ('value' in d) record(d.value, typeof d.value === 'function' && d.value.name && !/^(value|get|set)$/.test(d.value.name) ? d.value.name : name);
      else { record(d.get, 'get ' + name); record(d.set, 'set ' + name); }
    }
  };
  // Other windows (`parent`, `top`, `opener`) are not this realm's
  // platform: their globals include the page's own functions.
  const isWindowObject = (v) => { try { return v.window === v; } catch (e) { return true; } };
  // Accessors are not called: some install their interface on first use.
  recordNative = (o, k) => {
    const d = Object.getOwnPropertyDescriptor(o, k);
    if (!d || !('value' in d)) return;
    const v = d.value;
    if (typeof v === 'function') {
      record(v, v.name || k);
      recordMembers(v);
      if (v.prototype && typeof v.prototype === 'object') recordMembers(v.prototype);
    } else if (v && typeof v === 'object' && v !== g && !isWindowObject(v)) {
      for (let p = v, n = 0; p && p !== Object.prototype && n < 6; p = Object.getPrototypeOf(p), n++) recordMembers(p);
    }
  };
  for (const k of Object.getOwnPropertyNames(g)) recordNative(g, k);
  recordMembers(g);
  nativeToString = (realmToString) => {
    const toString = function toString() {
      const name = natives.get(this);
      return name === undefined ? realmToString.call(this) : `function ${name}() { [native code] }`;
    };
    natives.set(toString, 'toString');
    return toString;
  };
  Function.prototype.toString = nativeToString(Function.prototype.toString);

  // Web IDL's shapes (§3.7): interface objects are not enumerable on the
  // global; a prototype's operations and attributes are, its accessors
  // are named `get x`/`set x`, its constants are read-only; the window's
  // attributes are accessors ([LegacyUnforgeable] ones not configurable,
  // [Replaceable] ones replaced by what script sets).
  if (!isWorker) {
    const seen = new Set();
    const shapeMembers = (o) => {
      if (!o || seen.has(o)) return;
      seen.add(o);
      for (const k of Object.getOwnPropertyNames(o)) {
        if (k === 'constructor' || k === 'prototype' || k.startsWith('_')) continue;
        const d = Object.getOwnPropertyDescriptor(o, k);
        if (!d || !d.configurable) continue;
        if ('value' in d) {
          if (typeof d.value === 'number' && /^[A-Z][A-Z0-9_]+$/.test(k)) Object.defineProperty(o, k, { value: d.value, writable: false, enumerable: true, configurable: false });
          else if (typeof d.value === 'function' && !d.enumerable && natives.has(d.value)) Object.defineProperty(o, k, { ...d, enumerable: true });
          continue;
        }
        for (const [part, f] of [['get', d.get], ['set', d.set]]) {
          if (typeof f === 'function' && f.name !== part + ' ' + k) {
            try { Object.defineProperty(f, 'name', { value: part + ' ' + k, configurable: true }); } catch (e) { /* frozen */ }
            natives.set(f, part + ' ' + k);
          }
        }
        if (!d.enumerable) Object.defineProperty(o, k, { ...d, enumerable: true });
      }
    };
    for (const k of Object.getOwnPropertyNames(g)) {
      const d = Object.getOwnPropertyDescriptor(g, k);
      if (!d || !('value' in d) || typeof d.value !== 'function' || !/^[A-Z]/.test(k) || !natives.has(d.value)) continue;
      const C = d.value;
      if (!C.prototype || typeof C.prototype !== 'object' || /^(Object|Function|Array|Number|Boolean|String|Symbol|BigInt|Date|RegExp|Error|Promise|Map|Set|WeakMap|WeakSet|WeakRef|Proxy|Reflect|JSON|Math|Intl|Atomics|ArrayBuffer|SharedArrayBuffer|DataView|FinalizationRegistry|Iterator|AsyncIterator|DisposableStack|AsyncDisposableStack|\w*Error|\w*Array)$/.test(k)) continue;
      if (d.enumerable && d.configurable) Object.defineProperty(g, k, { ...d, enumerable: false });
      shapeMembers(C.prototype);
      for (const c of Object.getOwnPropertyNames(C)) {
        const cd = Object.getOwnPropertyDescriptor(C, c);
        if (cd && cd.configurable && typeof cd.value === 'number' && /^[A-Z][A-Z0-9_]+$/.test(c)) Object.defineProperty(C, c, { value: cd.value, writable: false, enumerable: true, configurable: false });
      }
    }
    const accessor = (k, setter, configurable) => {
      const d = Object.getOwnPropertyDescriptor(g, k);
      if (!d || !d.configurable) return;
      let get = d.get;
      let set = d.set;
      if ('value' in d) {
        const v = d.value;
        get = Object.getOwnPropertyDescriptor({ get [k]() { return v; } }, k).get;
        set = undefined;
      }
      if (setter && !set) set = Object.getOwnPropertyDescriptor({ set [k](x) { Object.defineProperty(g, k, { value: x, writable: true, enumerable: true, configurable: true }); } }, k).set;
      if (!setter) set = undefined;
      for (const [part, f] of [['get', get], ['set', set]]) {
        if (typeof f !== 'function') continue;
        try { Object.defineProperty(f, 'name', { value: part + ' ' + k, configurable: true }); } catch (e) { /* frozen */ }
        natives.set(f, part + ' ' + k);
      }
      Object.defineProperty(g, k, { get, set, enumerable: true, configurable });
    };
    // Operations' lengths: their required arguments (Web IDL §3.7.6).
    const lengths = { setTimeout: 1, setInterval: 1, clearTimeout: 0, clearInterval: 0, requestAnimationFrame: 1, cancelAnimationFrame: 1,
      requestIdleCallback: 1, cancelIdleCallback: 1, queueMicrotask: 1, structuredClone: 1, postMessage: 1, fetch: 1, getComputedStyle: 1,
      matchMedia: 1, atob: 1, btoa: 1, alert: 0, confirm: 0, prompt: 0, open: 0, close: 0, focus: 0, blur: 0, print: 0, stop: 0,
      scrollTo: 0, scroll: 0, scrollBy: 0, getSelection: 0, reportError: 1, createImageBitmap: 1 };
    const setLength = (o, k, n) => {
      const d = Object.getOwnPropertyDescriptor(o, k);
      if (d && typeof d.value === 'function' && d.value.length !== n) {
        try { Object.defineProperty(d.value, 'length', { value: n, configurable: true }); } catch (e) { /* frozen */ }
      }
    };
    for (const [k, n] of Object.entries(lengths)) setLength(g, k, n);
    for (const [k, n] of [['addEventListener', 2], ['removeEventListener', 2], ['dispatchEvent', 1]]) { setLength(EventTarget.prototype, k, n); setLength(g, k, n); }
    for (const k of ['window', 'document', 'top']) accessor(k, false, !!setHooks);
    for (const k of ['closed', 'customElements', 'history', 'frameElement', 'navigator', 'isSecureContext', 'crossOriginIsolated', 'crypto', 'indexedDB',
      'localStorage', 'sessionStorage', 'originAgentCluster', 'trustedTypes']) accessor(k, false, true);
    // A document with an opaque origin has no storage (HTML §12.2.2).
    if (opaqueOrigin) {
      for (const k of ['localStorage', 'sessionStorage', 'caches']) {
        const why = k === 'caches' ? 'Cache storage is disabled because the context is sandboxed' : 'The document is sandboxed';
        const { get } = Object.getOwnPropertyDescriptor({
          get [k]() { throw domError('SecurityError', `Failed to read the '${k}' property from 'Window': ${why} and lacks the 'allow-same-origin' flag.`); },
        }, k);
        natives.set(get, 'get ' + k);
        Object.defineProperty(g, k, { get, set: undefined, enumerable: true, configurable: true });
      }
    }
    for (const k of ['self', 'frames', 'parent', 'opener', 'name', 'origin', 'locationbar', 'menubar', 'personalbar', 'scrollbars', 'statusbar', 'toolbar',
      'status', 'external', 'visualViewport', 'screenX', 'screenY', 'devicePixelRatio', 'clientInformation', 'screenLeft', 'screenTop', 'scheduler',
      'performance', 'length', 'event', 'screen', 'innerWidth', 'innerHeight', 'outerWidth', 'outerHeight', 'scrollX', 'scrollY', 'pageXOffset', 'pageYOffset']) {
      accessor(k, true, true);
    }
  }
  // A removed frame's window is closed, with no parent, top or frame
  // element (HTML §7.2.2.2).
  if (joined) {
    for (const [k, closedValue] of [['closed', true], ['frameElement', null], ['parent', null], ['top', null]]) {
      const d = Object.getOwnPropertyDescriptor(g, k);
      if (!d || !d.configurable) continue;
      const inner = d.get || (() => d.value);
      const { get } = Object.getOwnPropertyDescriptor({ get [k]() { return realmClosed ? closedValue : inner.call(g); } }, k);
      natives.set(get, 'get ' + k);
      Object.defineProperty(g, k, { get, set: d.set, enumerable: true, configurable: true });
    }
  }
  // The window's own properties, in Chrome's order: V8's, then the
  // interfaces', then the window's members. Its attributes act on the
  // window they are called on (HTML §7.2.2, Web IDL §3.7.6).
  if (setHooks && !isWorker) {
    const order = (
      'console Option Image Audio webkitURL webkitRTCPeerConnection webkitMediaStream WebKitMutationObserver WebKitCSSMatrix FeaturePolicy '
      + 'XPathResult XPathExpression XPathEvaluator XMLSerializer XMLHttpRequestUpload XMLHttpRequestEventTarget XMLHttpRequest XMLDocument '
      + 'WritableStreamDefaultWriter WritableStreamDefaultController WritableStream Worker WindowControlsOverlayGeometryChangeEvent '
      + 'WindowControlsOverlay Window WheelEvent WebSocket WebGLVertexArrayObject WebGLUniformLocation WebGLTransformFeedback WebGLTexture '
      + 'WebGLSync WebGLShaderPrecisionFormat WebGLShader WebGLSampler WebGLRenderingContext WebGLRenderbuffer WebGLQuery WebGLProgram WebGLObject '
      + 'WebGLFramebuffer WebGLContextEvent WebGLBuffer WebGLActiveInfo WebGL2RenderingContext WaveShaperNode VisualViewport VisibilityStateEntry '
      + 'VirtualKeyboardGeometryChangeEvent ViewTransitionTypeSet ViewTransition ViewTimeline VideoPlaybackQuality VideoFrame VideoColorSpace '
      + 'ValidityState VTTCue UserActivation URLSearchParams URLPattern URL UIEvent TrustedTypePolicyFactory TrustedTypePolicy TrustedScriptURL '
      + 'TrustedScript TrustedHTML TreeWalker TransitionEvent TransformStreamDefaultController TransformStream TrackEvent TouchList TouchEvent '
      + 'Touch ToggleEvent TimeRanges TextUpdateEvent TextTrackList TextTrackCueList TextTrackCue TextTrack TextMetrics TextFormatUpdateEvent '
      + 'TextFormat TextEvent TextEncoderStream TextEncoder TextDecoderStream TextDecoder Text TaskSignal TaskPriorityChangeEvent TaskController '
      + 'TaskAttributionTiming SyncManager Subscriber SubmitEvent StyleSheetList StyleSheet StylePropertyMapReadOnly StylePropertyMap StorageEvent '
      + 'Storage StereoPannerNode StaticRange SourceBufferList SourceBuffer ShadowRoot Selection SecurityPolicyViolationEvent ScrollTimeline '
      + 'ScriptProcessorNode ScreenOrientation Screen Scheduling Scheduler SVGViewElement SVGUseElement SVGUnitTypes SVGTransformList SVGTransform '
      + 'SVGTitleElement SVGTextPositioningElement SVGTextPathElement SVGTextElement SVGTextContentElement SVGTSpanElement SVGSymbolElement '
      + 'SVGSwitchElement SVGStyleElement SVGStringList SVGStopElement SVGSetElement SVGScriptElement SVGSVGElement SVGRectElement SVGRect '
      + 'SVGRadialGradientElement SVGPreserveAspectRatio SVGPolylineElement SVGPolygonElement SVGPointList SVGPoint SVGPatternElement '
      + 'SVGPathElement SVGNumberList SVGNumber SVGMetadataElement SVGMatrix SVGMaskElement SVGMarkerElement SVGMPathElement '
      + 'SVGLinearGradientElement SVGLineElement SVGLengthList SVGLength SVGImageElement SVGGraphicsElement SVGGradientElement SVGGeometryElement '
      + 'SVGGElement SVGForeignObjectElement SVGFilterElement SVGFETurbulenceElement SVGFETileElement SVGFESpotLightElement '
      + 'SVGFESpecularLightingElement SVGFEPointLightElement SVGFEOffsetElement SVGFEMorphologyElement SVGFEMergeNodeElement SVGFEMergeElement '
      + 'SVGFEImageElement SVGFEGaussianBlurElement SVGFEFuncRElement SVGFEFuncGElement SVGFEFuncBElement SVGFEFuncAElement SVGFEFloodElement '
      + 'SVGFEDropShadowElement SVGFEDistantLightElement SVGFEDisplacementMapElement SVGFEDiffuseLightingElement SVGFEConvolveMatrixElement '
      + 'SVGFECompositeElement SVGFEComponentTransferElement SVGFEColorMatrixElement SVGFEBlendElement SVGEllipseElement SVGElement SVGDescElement '
      + 'SVGDefsElement SVGComponentTransferFunctionElement SVGClipPathElement SVGCircleElement SVGAnimationElement SVGAnimatedTransformList '
      + 'SVGAnimatedString SVGAnimatedRect SVGAnimatedPreserveAspectRatio SVGAnimatedNumberList SVGAnimatedNumber SVGAnimatedLengthList '
      + 'SVGAnimatedLength SVGAnimatedInteger SVGAnimatedEnumeration SVGAnimatedBoolean SVGAnimatedAngle SVGAnimateTransformElement '
      + 'SVGAnimateMotionElement SVGAnimateElement SVGAngle SVGAElement Response ResizeObserverSize ResizeObserverEntry ResizeObserver Request '
      + 'ReportingObserver ReportBody ReadableStreamDefaultReader ReadableStreamDefaultController ReadableStreamBYOBRequest '
      + 'ReadableStreamBYOBReader ReadableStream ReadableByteStreamController Range RadioNodeList RTCTrackEvent RTCStatsReport '
      + 'RTCSessionDescription RTCSctpTransport RTCRtpTransceiver RTCRtpSender RTCRtpReceiver RTCPeerConnectionIceEvent '
      + 'RTCPeerConnectionIceErrorEvent RTCPeerConnection RTCIceTransport RTCIceCandidate RTCErrorEvent RTCError RTCEncodedVideoFrame '
      + 'RTCEncodedAudioFrame RTCDtlsTransport RTCDataChannelEvent RTCDTMFToneChangeEvent RTCDTMFSender RTCCertificate PromiseRejectionEvent '
      + 'ProcessingInstruction PopStateEvent PointerEvent PluginArray Plugin PictureInPictureWindow PictureInPictureEvent PermissionsPolicy '
      + 'Permissions PermissionStatus PeriodicWave PerformanceTimingConfidence PerformanceTiming PerformanceSoftNavigation PerformanceServerTiming '
      + 'PerformanceResourceTiming PerformancePaintTiming PerformanceObserverEntryList PerformanceObserver PerformanceNavigationTiming '
      + 'PerformanceNavigation PerformanceMeasure PerformanceMark PerformanceLongTaskTiming PerformanceEventTiming PerformanceEntry '
      + 'PerformanceElementTiming Performance Path2D PannerNode PageTransitionEvent PageRevealEvent OverconstrainedError OscillatorNode '
      + 'OffscreenCanvasRenderingContext2D OffscreenCanvas OfflineAudioContext OfflineAudioCompletionEvent Observable NodeList NodeIterator '
      + 'NodeFilter Node NetworkInformation NavigatorUAData Navigator NavigationTransition NavigationPrecommitController NavigationHistoryEntry '
      + 'NavigationDestination NavigationCurrentEntryChangeEvent NavigationActivation Navigation NavigateEvent NamedNodeMap MutationRecord '
      + 'MutationObserver MouseEvent MimeTypeArray MimeType MessagePort MessageEvent MessageChannel MediaStreamTrackVideoStats '
      + 'MediaStreamTrackProcessor MediaStreamTrackGenerator MediaStreamTrackEvent MediaStreamTrackAudioStats MediaStreamTrack MediaStreamEvent '
      + 'MediaStreamAudioSourceNode MediaStreamAudioDestinationNode MediaStream MediaSourceHandle MediaSource MediaRecorder MediaQueryListEvent '
      + 'MediaQueryList MediaList MediaError MediaEncryptedEvent MediaElementAudioSourceNode MediaCapabilities MathMLElement Location '
      + 'LayoutShiftAttribution LayoutShift LargestContentfulPaint KeyframeEffect KeyboardEvent IntersectionObserverEntry IntersectionObserver '
      + 'InterestEvent InteractionContentfulPaint InputEvent InputDeviceInfo InputDeviceCapabilities Ink ImageData ImageBitmapRenderingContext '
      + 'ImageBitmap IdleDeadline IIRFilterNode IDBVersionChangeEvent IDBTransaction IDBRequest IDBRecord IDBOpenDBRequest IDBObjectStore '
      + 'IDBKeyRange IDBIndex IDBFactory IDBDatabase IDBCursorWithValue IDBCursor History HighlightRegistry Highlight Headers HashChangeEvent '
      + 'HTMLVideoElement HTMLUnknownElement HTMLUListElement HTMLTrackElement HTMLTitleElement HTMLTimeElement HTMLTextAreaElement '
      + 'HTMLTemplateElement HTMLTableSectionElement HTMLTableRowElement HTMLTableElement HTMLTableColElement HTMLTableCellElement '
      + 'HTMLTableCaptionElement HTMLStyleElement HTMLSpanElement HTMLSourceElement HTMLSlotElement HTMLSelectedContentElement HTMLSelectElement '
      + 'HTMLScriptElement HTMLQuoteElement HTMLProgressElement HTMLPreElement HTMLPictureElement HTMLParamElement HTMLParagraphElement '
      + 'HTMLOutputElement HTMLOptionsCollection HTMLOptionElement HTMLOptGroupElement HTMLObjectElement HTMLOListElement HTMLModElement '
      + 'HTMLMeterElement HTMLMetaElement HTMLMenuElement HTMLMediaElement HTMLMarqueeElement HTMLMapElement HTMLLinkElement HTMLLegendElement '
      + 'HTMLLabelElement HTMLLIElement HTMLInputElement HTMLImageElement HTMLIFrameElement HTMLHtmlElement HTMLHeadingElement HTMLHeadElement '
      + 'HTMLHRElement HTMLFrameSetElement HTMLFrameElement HTMLFormElement HTMLFormControlsCollection HTMLFontElement HTMLFieldSetElement '
      + 'HTMLEmbedElement HTMLElement HTMLDocument HTMLDivElement HTMLDirectoryElement HTMLDialogElement HTMLDetailsElement HTMLDataListElement '
      + 'HTMLDataElement HTMLDListElement HTMLCollection HTMLCanvasElement HTMLButtonElement HTMLBodyElement HTMLBaseElement HTMLBRElement '
      + 'HTMLAudioElement HTMLAreaElement HTMLAnchorElement HTMLAllCollection GeolocationPositionError GeolocationPosition GeolocationCoordinates '
      + 'Geolocation GamepadHapticActuator GamepadEvent GamepadButton Gamepad GainNode FormDataEvent FormData FontFaceSetLoadEvent FontFaceSet '
      + 'FontFace FocusEvent FileReader FileList File External EventTarget EventSource EventCounts Event ErrorEvent EncodedVideoChunk '
      + 'EncodedAudioChunk ElementInternals Element EditContext DynamicsCompressorNode DragEvent DocumentType DocumentTimeline DocumentFragment '
      + 'Document DelegatedInkTrailPresenter DelayNode DecompressionStream DataTransferItemList DataTransferItem DataTransfer DOMTokenList '
      + 'DOMStringMap DOMStringList DOMRectReadOnly DOMRectList DOMRect DOMQuad DOMPointReadOnly DOMPoint DOMParser DOMMatrixReadOnly DOMMatrix '
      + 'DOMImplementation DOMException DOMError CustomStateSet CustomEvent CustomElementRegistry Crypto CountQueuingStrategy ConvolverNode '
      + 'ContentVisibilityAutoStateChangeEvent ConstantSourceNode CompressionStream CompositionEvent Comment CommandEvent CloseWatcher CloseEvent '
      + 'ClipboardEvent CharacterData CharacterBoundsUpdateEvent ChannelSplitterNode ChannelMergerNode CaretPosition CanvasRenderingContext2D '
      + 'CanvasPattern CanvasGradient CanvasCaptureMediaStreamTrack CSSViewTransitionRule CSSVariableReferenceValue CSSUnparsedValue CSSUnitValue '
      + 'CSSTranslate CSSTransition CSSTransformValue CSSTransformComponent CSSSupportsRule CSSStyleValue CSSStyleSheet CSSStyleRule '
      + 'CSSStyleDeclaration CSSStartingStyleRule CSSSkewY CSSSkewX CSSSkew CSSScopeRule CSSScale CSSRuleList CSSRule CSSRotate CSSPropertyRule '
      + 'CSSPositionValue CSSPositionTryRule CSSPositionTryDescriptors CSSPerspective CSSPageRule CSSNumericValue CSSNumericArray '
      + 'CSSNestedDeclarations CSSNamespaceRule CSSMediaRule CSSMatrixComponent CSSMathValue CSSMathSum CSSMathProduct CSSMathNegate CSSMathMin '
      + 'CSSMathMax CSSMathInvert CSSMathClamp CSSMarginRule CSSLayerStatementRule CSSLayerBlockRule CSSKeywordValue CSSKeyframesRule '
      + 'CSSKeyframeRule CSSImportRule CSSImageValue CSSGroupingRule CSSFontPaletteValuesRule CSSFontFaceRule CSSCounterStyleRule CSSContainerRule '
      + 'CSSConditionRule CSSAnimation CSS CSPViolationReportBody CDATASection ByteLengthQueuingStrategy BrowserCaptureMediaStreamTrack '
      + 'BroadcastChannel BlobEvent Blob BiquadFilterNode BeforeUnloadEvent BeforeInstallPromptEvent BaseAudioContext BarProp AudioWorkletNode '
      + 'AudioSinkInfo AudioScheduledSourceNode AudioProcessingEvent AudioParamMap AudioParam AudioNode AudioListener AudioDestinationNode '
      + 'AudioData AudioContext AudioBufferSourceNode AudioBuffer Attr AnimationTimeline AnimationPlaybackEvent AnimationEvent AnimationEffect '
      + 'Animation AnalyserNode AbstractRange AbortSignal AbortController window self document name location customElements history navigation '
      + 'locationbar menubar personalbar scrollbars statusbar toolbar status closed frames length top opener parent frameElement navigator origin '
      + 'external screen innerWidth innerHeight scrollX pageXOffset scrollY pageYOffset visualViewport screenX screenY outerWidth outerHeight '
      + 'devicePixelRatio onpagereveal event clientInformation offscreenBuffering screenLeft screenTop styleMedia onsearch onappinstalled '
      + 'onbeforeinstallprompt onabort onbeforeinput onbeforematch onbeforetoggle onblur oncancel oncanplay oncanplaythrough onchange onclick '
      + 'onclose oncommand oncontentvisibilityautostatechange oncontextlost oncontextmenu oncontextrestored oncuechange ondblclick ondrag ondragend '
      + 'ondragenter ondragleave ondragover ondragstart ondrop ondurationchange onemptied onended onerror onfocus onformdata oninput oninvalid '
      + 'onkeydown onkeypress onkeyup onload onloadeddata onloadedmetadata onloadstart onmousedown onmouseenter onmouseleave onmousemove onmouseout '
      + 'onmouseover onmouseup onmousewheel onpause onplay onplaying onprogress onratechange onreset onresize onscroll onscrollend '
      + 'onsecuritypolicyviolation onseeked onseeking onselect onslotchange onstalled onsubmit onsuspend ontimeupdate ontoggle onvolumechange '
      + 'onwaiting onwebkitanimationend onwebkitanimationiteration onwebkitanimationstart onwebkittransitionend onwheel onauxclick '
      + 'ongotpointercapture onlostpointercapture onpointerdown onpointermove onpointerup onpointercancel onpointerover onpointerout onpointerenter '
      + 'onpointerleave onselectstart onselectionchange onanimationcancel onanimationend onanimationiteration onanimationstart ontransitionrun '
      + 'ontransitionstart ontransitionend ontransitioncancel onbeforexrselect onafterprint onbeforeprint onbeforeunload onhashchange '
      + 'onlanguagechange onmessage onmessageerror onoffline ononline onpagehide onpageshow onpopstate onrejectionhandled onstorage '
      + 'onunhandledrejection onunload isSecureContext crossOriginIsolated scheduler performance trustedTypes crypto indexedDB localStorage '
      + 'sessionStorage alert atob blur btoa cancelAnimationFrame cancelIdleCallback captureEvents clearInterval clearTimeout close confirm '
      + 'createImageBitmap fetch find focus getComputedStyle getSelection matchMedia moveBy moveTo open postMessage print prompt queueMicrotask '
      + 'releaseEvents reportError requestAnimationFrame requestIdleCallback requestResize resizeBy resizeTo scroll scrollBy scrollTo setInterval '
      + 'setTimeout stop structuredClone webkitCancelAnimationFrame webkitRequestAnimationFrame Temporal WebAssembly chrome crashReport cookieStore '
      + 'ondevicemotion ondeviceorientation ondeviceorientationabsolute onpointerrawupdate caches documentPictureInPicture '
      + 'AbsoluteOrientationSensor Accelerometer AudioDecoder AudioEncoder AudioWorklet BatteryManager Cache CacheStorage ClipboardChangeEvent '
      + 'CookieChangeEvent CookieStore CookieStoreManager CreateMonitor Credential CredentialsContainer CryptoKey DeviceMotionEvent '
      + 'DeviceMotionEventAcceleration DeviceMotionEventRotationRate DeviceOrientationEvent FederatedCredential GPU GPUAdapter GPUAdapterInfo '
      + 'GPUBindGroup GPUBindGroupLayout GPUBuffer GPUBufferUsage GPUCanvasContext GPUColorWrite GPUCommandBuffer GPUCommandEncoder '
      + 'GPUCompilationInfo GPUCompilationMessage GPUComputePassEncoder GPUComputePipeline GPUDevice GPUDeviceLostInfo GPUError GPUExternalTexture '
      + 'GPUInternalError GPUMapMode GPUOutOfMemoryError GPUPipelineError GPUPipelineLayout GPUQuerySet GPUQueue GPURenderBundle '
      + 'GPURenderBundleEncoder GPURenderPassEncoder GPURenderPipeline GPUSampler GPUShaderModule GPUShaderStage GPUSupportedFeatures '
      + 'GPUSupportedLimits GPUTexture GPUTextureUsage GPUTextureView GPUUncapturedErrorEvent GPUValidationError GravitySensor Gyroscope '
      + 'IdleDetector ImageCapture ImageDecoder ImageTrack ImageTrackList Keyboard KeyboardLayoutMap LinearAccelerationSensor Lock LockManager '
      + 'MIDIAccess MIDIConnectionEvent MIDIInput MIDIInputMap MIDIMessageEvent MIDIOutput MIDIOutputMap MIDIPort MediaDeviceInfo MediaDevices '
      + 'MediaKeyMessageEvent MediaKeySession MediaKeyStatusMap MediaKeySystemAccess MediaKeys NavigationPreloadManager NavigatorManagedData '
      + 'OrientationSensor PasswordCredential RelativeOrientationSensor ScreenDetailed ScreenDetails Sensor SensorErrorEvent '
      + 'ServiceWorkerRegistration StorageManager SubtleCrypto VideoDecoder VideoEncoder VirtualKeyboard WGSLLanguageFeatures WebTransport '
      + 'WebTransportBidirectionalStream WebTransportDatagramDuplexStream WebTransportError Worklet XRDOMOverlayState XRLayer XRWebGLBinding '
      + 'AudioPlaybackStats AuthenticatorAssertionResponse AuthenticatorAttestationResponse AuthenticatorResponse PublicKeyCredential '
      + 'BarcodeDetector Bluetooth BluetoothCharacteristicProperties BluetoothDevice BluetoothRemoteGATTCharacteristic '
      + 'BluetoothRemoteGATTDescriptor BluetoothRemoteGATTServer BluetoothRemoteGATTService CanvasPaintEvent ElementGeometryUpdateEvent '
      + 'ElementImage CaptureController Clipboard ClipboardItem ServiceWorker ServiceWorkerContainer CrashReportContext DevicePosture '
      + 'DigitalCredential DocumentPictureInPicture EyeDropper FetchLaterResult FileSystemDirectoryHandle FileSystemFileHandle FileSystemHandle '
      + 'FileSystemWritableFileStream FileSystemObserver FontData FragmentDirective HID HIDConnectionEvent HIDDevice HIDInputReportEvent '
      + 'IdentityCredential IdentityCredentialError IdentityProvider NavigatorLogin LanguageDetector LanguageModel NotRestoredReasonDetails '
      + 'NotRestoredReasons OTPCredential PaymentAddress PaymentRequest PaymentRequestUpdateEvent PaymentResponse PaymentManager '
      + 'PaymentMethodChangeEvent Presentation PresentationAvailability PresentationConnection PresentationConnectionAvailableEvent '
      + 'PresentationConnectionCloseEvent PresentationConnectionList PresentationReceiver PresentationRequest PressureObserver PressureRecord '
      + 'Serial SerialPort SharedWorker SpeechRecognitionPhrase StorageBucket StorageBucketManager Summarizer Translator USB USBAlternateInterface '
      + 'USBConfiguration USBConnectionEvent USBDevice USBEndpoint USBInTransferResult USBInterface USBIsochronousInTransferPacket '
      + 'USBIsochronousInTransferResult USBIsochronousOutTransferPacket USBIsochronousOutTransferResult USBOutTransferResult WakeLock '
      + 'WakeLockSentinel WebTransportDatagramsWritable WebTransportReceiveStream WebTransportSendGroup WebTransportSendStream XRAnchor XRAnchorSet '
      + 'XRBoundedReferenceSpace XRCPUDepthInformation XRCamera XRDepthInformation XRFrame XRHand XRHitTestResult XRHitTestSource XRInputSource '
      + 'XRInputSourceArray XRInputSourceEvent XRInputSourcesChangeEvent XRJointPose XRJointSpace XRLightEstimate XRLightProbe XRPose XRRay '
      + 'XRReferenceSpace XRReferenceSpaceEvent XRRenderState XRRigidTransform XRSession XRSessionEvent XRSpace XRSystem '
      + 'XRTransientInputHitTestResult XRTransientInputHitTestSource XRView XRViewerPose XRViewport XRWebGLDepthInformation XRWebGLLayer '
      + 'XRCompositionLayer XRProjectionLayer XRCubeLayer XRCylinderLayer XREquirectLayer XRLayerEvent XRQuadLayer XRSubImage XRWebGLSubImage '
      + 'XRPlane XRPlaneSet XRVisibilityMaskChangeEvent fetchLater getScreenDetails queryLocalFonts showDirectoryPicker showOpenFilePicker '
      + 'showSaveFilePicker originAgentCluster viewport onpageswap credentialless fence launchQueue speechSynthesis oninstallresult '
      + 'onscrollsnapchange onscrollsnapchanging ongamepadconnected ongamepaddisconnected AnimationTrigger BackgroundFetchManager '
      + 'BackgroundFetchRecord BackgroundFetchRegistration BluetoothUUID CSSFontFeatureValuesRule CSSFunctionDeclarations CSSFunctionDescriptors '
      + 'CSSFunctionRule CSSPseudoElement ChapterInformation CropTarget DocumentPictureInPictureEvent Fence FencedFrameConfig '
      + 'HTMLFencedFrameElement HTMLCameraElement HTMLMicrophoneElement HTMLGeolocationElement HTMLInstallElement InstallResultEvent '
      + 'HTMLUserMediaElement IntegrityViolationReportBody LaunchParams LaunchQueue MediaMetadata MediaSession NodeRange OpaqueRange Notification '
      + 'Origin PageSwapEvent PerformanceLongAnimationFrameTiming PerformanceScriptTiming ProgressEvent RTCDataChannel PeriodicSyncManager Profiler '
      + 'PushManager PushSubscription PushSubscriptionOptions QuotaExceededError RTCRtpScriptTransform RemotePlayback RestrictionTarget Sanitizer '
      + 'SnapEvent SpeechGrammar SpeechGrammarList SpeechRecognition SpeechRecognitionErrorEvent SpeechRecognitionEvent SpeechSynthesis '
      + 'SpeechSynthesisErrorEvent SpeechSynthesisEvent SpeechSynthesisUtterance SpeechSynthesisVoice TimelineTrigger TimelineTriggerRange '
      + 'TimelineTriggerRangeList TrustedHTMLParserOptions Viewport WebSocketError WebSocketStream webkitSpeechGrammar webkitSpeechGrammarList '
      + 'webkitSpeechRecognition webkitSpeechRecognitionError webkitSpeechRecognitionEvent webkitRequestFileSystem webkitResolveLocalFileSystemURL').split(' ');
    const rank = new Map(order.map((k, i) => [k, i]));
    const fixed = new Set(['window', 'document', 'location', 'top']); // [LegacyUnforgeable]
    const platform = Reflect.ownKeys(g).filter((k) => typeof k === 'symbol' || rank.has(k) || !engineNames.has(k));
    const at = (k) => (rank.has(k) ? rank.get(k) : order.length);
    const lazy = new Set(lazyCanvas.filter((a) => a[0] === g).map((a) => a[1]));
    for (const k of platform.map((name, i) => [at(name), i, name]).sort((a, b) => a[0] - b[0] || a[1] - b[1]).map((a) => a[2])) {
      let d = Object.getOwnPropertyDescriptor(g, k);
      if (!d.configurable) continue;
      if (lazy.has(k) && d.get) {
        delete g[k];
        lazyProperty(g, k, k === 'createImageBitmap', () => lazyGlobal(k));
        continue;
      }
      if (/^([A-Z]|webkit[A-Z](?!equest|ancel)|console$)/.test(String(k))) d.enumerable = false;
      if (d.get && awareWindow && typeof k === 'string' && !/^[A-Z]/.test(k)) d = awareWindow(k, d);
      if (fixed.has(k)) d.configurable = false;
      delete g[k];
      Object.defineProperty(g, k, d);
    }
  }

  // (Not the interfaces canvas.js defines when first used: looking at one
  // would load it, and its helpers are its own.)
  const lazyNames = new Set(lazyCanvas.filter((a) => a[0] === g).map((a) => a[1]));
  for (const k of Object.getOwnPropertyNames(g)) {
    if (!/^[A-Z]/.test(k) || lazyNames.has(k)) continue;
    const d = Object.getOwnPropertyDescriptor(g, k);
    const proto = d && typeof d.value === 'function' && d.value.prototype;
    if (!proto || typeof proto !== 'object') continue;
    for (const sym of HIDDEN) {
      const m = Object.getOwnPropertyDescriptor(proto, sym);
      if (!m || typeof m.value !== 'function' || !m.configurable) continue;
      if (!HM.has(proto)) HM.set(proto, {});
      HM.get(proto)[sym] = m.value;
      delete proto[sym];
    }
  }

  if (setHooks) {
    setHooks(hooks, isWorker ? undefined : (i) => {
      const frames = noteChildFrames();
      if (i === undefined) return frames.length;
      return i < frames.length ? frames[i].contentWindow || undefined : undefined;
    });
  } else {
    for (const [k, v] of Object.entries(hooks)) Object.defineProperty(g, k, { value: v });
  }

  // This window among the page's realms (ADR-0070): what the others use
  // to wrap its nodes, read their ids, run its timers and close it.
  if (world) {
    const bootKeys = new Set(Reflect.ownKeys(g));
    const api = {
      key: realmKey, g, frameElement: joined ? joined.frameElement : null, closed: false, docKey: null,
      // The window's properties script added (see `startRealm`).
      userProps: () => Reflect.ownKeys(g).filter((k) => !bootKeys.has(k) && arrayIndex(k) < 0).map((k) => [k, Object.getOwnPropertyDescriptor(g, k)]),
      window: g, history, document, pristine,
      make: makeWrapper, nidOwn, runInline,
      // Of its own nodes, and of the proxies of its selects and forms.
      nid: (n) => { const i = nidOwn(n); return i === undefined && proxiedNodes.has(n) ? nidOwn(proxiedNodes.get(n)) : i; },
      frameLoaded: (id) => hooks.__frameLoaded(id),
      frameReady: (id) => hooks.__frameReady(id),
      user: (kind, id, init) => hooks.__user(kind, id, init),
      scrolled: () => trustedEvent(Event, 'scroll', document, { bubbles: true }),
      functionProto: Function.prototype,
      reportError: (e, at) => reportError(e, at),
      mutationRecords: (raw) => raw.map((a) => new MutationRecord(...a)),
      // Another window changed a storage area this one shares: a
      // `storage` event at this window, as a task (HTML §12.2.1).
      storageEvent(kind, map, key, oldValue, newValue, url) {
        const area = kind === 'local' ? localStorage : sessionStorage;
        if (storageData.get(area) !== map) return;
        addTimer(() => trustedEvent(StorageEvent, 'storage', g, { key, oldValue, newValue, url, storageArea: area }), 0, [], false);
      },
      activated,
      framesScrolled: (ids) => hooks.__framesScrolled(ids),
      nextTimer: ownNextTimer,
      runNext: runNextTimer,
      setNow: (t) => { if (t > vnow) vnow = t; },
      now: () => vnow,
      // HTML §7.4.2.5 "unload a document": `pagehide` (not persisted,
      // there is no back/forward cache here) and `visibilitychange` to
      // hidden; a navigation away first asks `beforeunload` (§7.4.2.4).
      unload(navigating) {
        if (api.closed || unloadingDoc) return;
        if (navigating) trustedEvent(BeforeUnloadEvent, 'beforeunload', g, { cancelable: true });
        unloadingDoc = true;
        trustedEvent(PageTransitionEvent, 'pagehide', g, { persisted: false });
        firePlatformEvent(document, 'visibilitychange', { bubbles: true });
      },
      close(reused) {
        if (api.closed) return;
        // The window's next document starts without this one's listeners,
        // but for the initial about:blank one's (its Window is kept).
        if (api.docKey !== 'initial') listenerMaps.delete(g);
        api.closed = true;
        realmClosed = true;
        timers.clear();
        for (const r of childRealms) r.close();
        childRealms.clear();
        H('realmClose', realmKey);
        if (dropRealm && !reused) dropRealm(g);
      },
    };
    // A frame's document whose scripts are this realm's to run: they run
    // in document order (deferred ones after the others), then the
    // document finishes loading (`DOMContentLoaded`, `load`).
    const classicType = (el) => {
      if (aHas(el, 'nomodule')) return false;
      const t = (aGet(el, 'type') || '').trim().toLowerCase();
      return t === '' || /^(text|application)\/(x-)?(java|ecma)script$/.test(t) || t === 'text/jscript' || t === 'text/livescript';
    };
    const moduleType = (el) => (aGet(el, 'type') || '').trim().toLowerCase() === 'module';
    // Runs script element `el` of this realm's document: a classic script
    // (inline, or fetched now), or a module script.
    const runScript = (el) => {
      const external = aHas(el, 'src');
      if (moduleType(el)) {
        const url = external ? el.src : location.href;
        const ok = realmModule ? realmModule(g, external ? null : el.textContent, url) : false;
        if (ok === false) { if (external) firePlatformEvent(el, 'error'); return; }
        if (ok && typeof ok === 'object') nativeThen.call(ok, () => { if (external) firePlatformEvent(el, 'load'); }, (e) => reportError(e));
        return;
      }
      const url = external ? el.src : location.href;
      const text = external ? (url ? H('importScript', url) : null) : el.textContent;
      if (text === null) { firePlatformEvent(el, 'error'); return; }
      const previous = H('setCurrentScript', nid(el));
      const at = external ? null : H('scriptPosition', nid(el));
      try { realmRunReporting(text, url, at ? at[0] : 0, at ? at[1] : 0); } finally { H('setCurrentScript', previous); }
      if (external) firePlatformEvent(el, 'load');
    };
    // A frame's document whose scripts are this realm's to run: parsed
    // here from its source when the host has it, each script run as the
    // parser reaches it (HTML §13.2.6.4.4: parser-blocking ones at once,
    // with `document.write` writing after them; `defer` and module
    // scripts after parsing, in order; `async` ones then), else run in
    // document order on the document as parsed; then `DOMContentLoaded`.
    api.parse = () => {
      const later = [];
      const asyncs = [];
      if (H('realmParse')) {
        for (let id = H('realmPump'); id !== null; id = H('realmPump')) {
          const el = wrap(id);
          if (!el || !(classicType(el) || moduleType(el))) continue;
          if (moduleType(el)) { (aHas(el, 'async') ? asyncs : later).push(el); continue; }
          if (aHas(el, 'src') && aHas(el, 'async')) { asyncs.push(el); continue; }
          if (aHas(el, 'src') && aHas(el, 'defer')) { later.push(el); continue; }
          H('parserPushIP');
          runScript(el);
          // External scripts `document.write` wrote block the parser too.
          for (let p = H('takeParserPending'); p !== null; p = H('takeParserPending')) runScript(wrap(p));
          H('parserPopIP');
        }
      } else {
        const all = Array.from(document.querySelectorAll('script')).filter((el) => classicType(el) || moduleType(el));
        for (const el of all) {
          if (moduleType(el)) (aHas(el, 'async') ? asyncs : later).push(el);
          else if (aHas(el, 'src') && aHas(el, 'async')) asyncs.push(el);
          else if (aHas(el, 'src') && aHas(el, 'defer')) later.push(el);
          else runScript(el);
        }
      }
      hooks.__fire('interactive');
      for (const el of later) runScript(el);
      hooks.__fire('DOMContentLoaded');
      for (const el of asyncs) runScript(el);
    };
    api.finishLoad = () => hooks.__fire('load');
    // A `javascript:` URL navigating this window (see `jsUrlFrameLoads`):
    // the script runs here; a string result is parsed as the new document
    // (HTML §7.4.6 steps 7-12), which then finishes loading.
    api.jsUrl = (code) => {
      let v;
      // (A script that throws ends the navigation: no `load`, as Chrome.)
      try { v = (0, eval)(code); } catch (e) { reportError(e); return; }
      if (realmClosed) return;
      // Not a string: the document stays, and the frame's load is done.
      if (typeof v !== 'string') {
        if (joined && joined.frameElement) joined.frameLoad(joined.frameElement);
        return;
      }
      if (!H('docOpen')) return;
      docState = 'loading';
      runWritten(H('docWrite', v));
      document.close();
    };
    api.load = () => {
      api.parse();
      api.finishLoad();
    };
    world.realms.set(realmKey, api);
    if (realmKey === 0) world.now = () => vnow;
  }
})(globalThis);
