// The `chrome` extension API (ADR-0060) for an extension's pages, its
// background service worker, and its content scripts' isolated worlds
// (ADR-0061). Calls reach the browser through `H('ext', name, json)`
// (`extension_api.rs`); answers that come later, messages and events
// arrive as mail (`mail()`). Evaluated by the prelude on first use; the
// value is the function below.
(function (env) {
  'use strict';
  const { H, g, isolatedWorld, realmRun, pageChrome } = env;
  const call = (name, args) => {
    const r = H('ext', name, JSON.stringify(args === undefined ? {} : args));
    return r === null || r === undefined ? undefined : JSON.parse(r);
  };
  // Messages and stored values travel as JSON, as in Chrome.
  const json = (v) => (v === undefined ? undefined : JSON.parse(JSON.stringify(v)));
  let nextReq = 1;
  const waiting = new Map();
  // A call answered later: resolves with `{value}`, `{error}` or `{closed}`.
  const request = (name, args) => new Promise((resolve) => {
    const req = nextReq++;
    waiting.set(req, resolve);
    call(name, Object.assign({}, args, { req }));
  });
  const now = (value) => Promise.resolve({ value });
  const errorText = (e) => (e && typeof e === 'object' && 'message' in e ? String(e.message) : String(e));

  class ChromeEvent {
    constructor() { this.listeners = []; }
    addListener(f) { if (typeof f === 'function' && !this.listeners.includes(f)) this.listeners.push(f); }
    removeListener(f) { const i = this.listeners.indexOf(f); if (i >= 0) this.listeners.splice(i, 1); }
    hasListener(f) { return this.listeners.includes(f); }
    hasListeners() { return this.listeners.length > 0; }
  }

  // Open ports here, by id (ids are the browser's, unique across
  // contexts): `{ port, target }`.
  const ports = new Map();
  // Chrome's `Port`: own `sender`, `onMessage`, `onDisconnect`, `name`,
  // `disconnect` and `postMessage` (in that order), nothing on its
  // prototype.
  class Port {}
  function makePort(target, id, name, sender) {
    const port = new Port();
    let open = true;
    const onDisconnect = new ChromeEvent();
    const onMessage = new ChromeEvent();
    const at = (args) => Object.assign({ ext: target.ext, port: id }, args);
    Object.assign(port, {
      sender,
      onMessage,
      onDisconnect,
      name,
      disconnect() {
        if (!open) return;
        open = false;
        ports.delete(id);
        call('port.close', at());
      },
      postMessage(message) {
        if (arguments.length === 0) throw new TypeError('Insufficient number of arguments.');
        if (!open) throw new Error('Attempting to use a disconnected port object');
        // As JSON, `undefined` as null; what JSON can't hold is refused.
        let text;
        try { text = message === undefined ? 'null' : JSON.stringify(message); } catch (e) { text = undefined; }
        if (text === undefined) throw new Error('Could not serialize message.');
        call('port.post', at({ msg: JSON.parse(text) }));
      },
    });
    ports.set(id, {
      port,
      target,
      closed(error) {
        if (!open) return;
        open = false;
        ports.delete(id);
        const run = () => {
          for (const l of onDisconnect.listeners.slice()) {
            try { l(port); } catch (err) { console.error(err); }
          }
        };
        if (error) target.api.withLastError(error, run);
        else run();
      },
      message(m) {
        if (!open) return;
        for (const l of onMessage.listeners.slice()) {
          try { l(m, port); } catch (err) { console.error(err); }
        }
      },
    });
    return port;
  }

  // Chrome's argument checks, as `Error in invocation of <signature>: …`.
  const typeName = (v) => (v === null ? 'null' : Array.isArray(v) ? 'array' : typeof v === 'number' ? (Number.isInteger(v) ? 'integer' : 'number') : typeof v);
  function checkInfo(sig, info, props) {
    if (info === undefined || info === null) return {};
    for (const k of Object.keys(info)) {
      if (!(k in props)) throw new TypeError(`${sig}: Error at parameter 'connectInfo': Unexpected property: '${k}'.`);
      const v = info[k];
      if (v === undefined || v === null) continue;
      const t = typeName(v);
      const want = props[k];
      if (t !== want && !(want === 'number' && t === 'integer')) throw new TypeError(`${sig}: Error at parameter 'connectInfo': Error at property '${k}': Invalid type: expected ${want}, found ${t}.`);
    }
    return info;
  }
  const isInfo = (v) => v === undefined || v === null || (typeof v === 'object' && !Array.isArray(v));

  // The API of extension `id` for one context: `kind` is `content` (a
  // world), `page` or `background`.
  function makeApi(id, kind) {
    const base = `chrome-extension://${id}/`;
    const events = new Map();
    const ev = (name) => {
      const e = new ChromeEvent();
      events.set(name, e);
      // A worker's listeners are what start it again once it has stopped.
      if (kind === 'background') {
        e.addListener = function addListener(f) {
          ChromeEvent.prototype.addListener.call(this, f);
          call('listen', { ext: id, event: name });
        };
      }
      return e;
    };
    let lastError;
    let checked = false;
    const runtime = {};
    Object.defineProperty(runtime, 'lastError', { get() { checked = true; return lastError; }, enumerable: true, configurable: true });
    // A callback runs with `runtime.lastError` set; unread, Chrome logs it.
    const withLastError = (message, fn) => {
      lastError = { message };
      checked = false;
      try { fn(); } finally {
        if (!checked) console.error('Unchecked runtime.lastError: ' + message);
        lastError = undefined;
      }
    };
    // A call's answer, to `cb` (errors in `runtime.lastError`) or as a
    // promise (errors reject; a port closed without a response resolves
    // with nothing).
    const settle = (p, cb, map = (v) => v) => {
      if (typeof cb === 'function') {
        p.then((r) => (r.error || r.closed ? withLastError(r.error || r.closed, () => cb()) : cb(map(r.value))));
        return undefined;
      }
      return p.then((r) => {
        if (r.error) throw new Error(r.error);
        return map(r.value);
      });
    };
    // A response: `has` is false when `sendResponse()` was given nothing.
    const reply = (r) => (r.has === false ? undefined : r.value);
    const ext = { ext: id };
    const at = (args) => Object.assign({}, ext, args);
    // `(message, options?, callback?)`, with an extension id first.
    function messageArgs(a) {
      a = [...a];
      const cb = typeof a[a.length - 1] === 'function' ? a.pop() : undefined;
      let target = id;
      if (a.length >= 3 || (a.length === 2 && (a[0] === null || (typeof a[0] === 'string' && /^[a-p]{32}$/.test(a[0]))))) target = a.shift() || id;
      return { target, message: a[0], cb };
    }

    Object.assign(runtime, {
      id,
      getURL: (path) => base + String(path).replace(/^\/+/, ''),
      getManifest: () => call('manifest', ext),
      sendMessage(...a) {
        const { target, message, cb } = messageArgs(a);
        const p = target === id ? request('runtime.sendMessage', at({ message: json(message) })) : Promise.resolve({ error: 'Could not establish connection. Receiving end does not exist.' });
        return settle(p.then((r) => Object.assign({}, r, { value: reply(r) })), cb);
      },
      connect(...a) {
        const sig = 'Error in invocation of runtime.connect(optional string extensionId, optional object connectInfo)';
        while (a.length && a[a.length - 1] === undefined) a.pop();
        let target, info;
        if (a.length === 1 && typeof a[0] !== 'string') info = a[0];
        else [target, info] = a;
        const ok = a.length <= 2 && (target === undefined || target === null || typeof target === 'string') && isInfo(info);
        if (!ok) throw new TypeError(`${sig}: No matching signature.`);
        info = checkInfo(sig, info, { name: 'string', includeTlsChannelId: 'boolean' });
        if (typeof target === 'string' && !/^[a-p]{32}$/.test(target)) throw new TypeError(`${sig}: Invalid extension id: '${target}'`);
        const name = info.name == null ? '' : info.name;
        const port = call('runtime.connect', at({ name, target: target || id }));
        return makePort(self(), port, name, undefined);
      },
      onMessage: ev('runtime.onMessage'),
      onConnect: ev('runtime.onConnect'),
    });
    const area = (name) => ({
      get(keys, cb) {
        if (typeof keys === 'function') [cb, keys] = [keys, null];
        return settle(now(call('storage.get', at({ area: name, keys: keys === undefined ? null : json(keys) }))), cb);
      },
      set: (items, cb) => settle(now(call('storage.set', at({ area: name, items: json(items) || {} }))), cb),
      remove: (keys, cb) => settle(now(call('storage.remove', at({ area: name, keys: json(keys) }))), cb),
      clear: (cb) => settle(now(call('storage.clear', at({ area: name }))), cb),
      getBytesInUse(keys, cb) {
        if (typeof keys === 'function') [cb, keys] = [keys, null];
        return settle(now(call('storage.getBytesInUse', at({ area: name, keys: keys === undefined ? null : json(keys) }))), cb);
      },
      onChanged: ev(`storage.${name}.onChanged`),
    });
    const storage = { local: area('local'), sync: area('sync'), session: area('session'), onChanged: ev('storage.onChanged') };
    Object.assign(storage.local, { QUOTA_BYTES: 10485760 });
    Object.assign(storage.sync, { QUOTA_BYTES: 102400, QUOTA_BYTES_PER_ITEM: 8192, MAX_ITEMS: 512 });
    const i18n = {
      getMessage: () => '',
      getUILanguage: () => (g.navigator && g.navigator.language) || 'en-US',
      getAcceptLanguages: (cb) => settle(now([(g.navigator && g.navigator.language) || 'en-US']), cb),
    };
    const extension = { inIncognitoContext: false, getURL: runtime.getURL };
    const api = { events, deliver: null, runtime, storage, i18n, extension, withLastError };
    // The context these calls are from (its world or the page itself).
    const self = () => (kind === 'content' ? worlds.get(id) : own);

    if (kind === 'content') {
      const pc = pageChrome() || {};
      api.chrome = { csi: pc.csi, dom: {}, extension, i18n, loadTimes: pc.loadTimes, runtime, storage };
      return api;
    }
    Object.assign(runtime, {
      onInstalled: ev('runtime.onInstalled'),
      onStartup: ev('runtime.onStartup'),
      onSuspend: ev('runtime.onSuspend'),
      OnInstalledReason: { INSTALL: 'install', UPDATE: 'update', CHROME_UPDATE: 'chrome_update', SHARED_MODULE_UPDATE: 'shared_module_update' },
      getPlatformInfo: (cb) => settle(now({ os: 'mac', arch: 'arm64', nacl_arch: 'arm' }), cb),
      openOptionsPage: (cb) => settle(request('runtime.openOptionsPage', ext), cb),
      reload() {},
    });
    const tabId = (t) => (typeof t === 'number' ? t : undefined);
    const tabs = {
      TAB_ID_NONE: -1,
      query: (q, cb) => settle(now(call('tabs.query', at({ query: json(q) || {} }))), cb),
      get(t, cb) {
        const v = call('tabs.get', at({ tabId: t }));
        return settle(Promise.resolve(v ? { value: v } : { error: `No tab with id: ${t}.` }), cb);
      },
      getCurrent: (cb) => settle(now(call('tabs.getCurrent', ext)), cb),
      create: (props, cb) => settle(request('tabs.create', at({ props: json(props) || {} })), cb),
      update(t, props, cb) {
        if (typeof t !== 'number') [t, props, cb] = [undefined, t, props];
        return settle(request('tabs.update', at({ tabId: tabId(t), props: json(props) || {} })), cb);
      },
      remove: (ids, cb) => settle(request('tabs.remove', at({ tabIds: Array.isArray(ids) ? ids : [ids] })), cb, () => undefined),
      reload(t, props, cb) {
        if (typeof t !== 'number') [t, props, cb] = [undefined, t, props];
        if (typeof props === 'function') [props, cb] = [undefined, props];
        return settle(request('tabs.reload', at({ tabId: tabId(t), props: json(props) || {} })), cb, () => undefined);
      },
      connect(...a) {
        const sig = 'Error in invocation of tabs.connect(integer tabId, optional object connectInfo)';
        while (a.length && a[a.length - 1] === undefined) a.pop();
        const [t, info0] = a;
        if (a.length < 1 || a.length > 2 || typeName(t) !== 'integer' || !isInfo(info0)) throw new TypeError(`${sig}: No matching signature.`);
        const info = checkInfo(sig, info0, { name: 'string', frameId: 'integer', documentId: 'string' });
        const name = info.name == null ? '' : info.name;
        const port = call('tabs.connect', at({ tabId: t, name, frameId: info.frameId == null ? undefined : info.frameId, documentId: info.documentId == null ? undefined : info.documentId }));
        return makePort(self(), port, name, undefined);
      },
      sendMessage(t, message, options, cb) {
        if (typeof options === 'function') [options, cb] = [undefined, options];
        const p = request('tabs.sendMessage', at({ tabId: t, message: json(message), frameId: options && options.frameId }));
        return settle(p.then((r) => Object.assign({}, r, { value: reply(r) })), cb);
      },
      onCreated: ev('tabs.onCreated'),
      onUpdated: ev('tabs.onUpdated'),
      onActivated: ev('tabs.onActivated'),
      onRemoved: ev('tabs.onRemoved'),
    };
    // `chrome.windows`: Chrominos's one window.
    const winSig = {
      get: 'windows.get(integer windowId, optional windows.QueryOptions queryOptions, optional function callback)',
      getCurrent: 'windows.getCurrent(optional windows.QueryOptions queryOptions, optional function callback)',
      getLastFocused: 'windows.getLastFocused(optional windows.QueryOptions queryOptions, optional function callback)',
      getAll: 'windows.getAll(optional windows.QueryOptions queryOptions, optional function callback)',
      create: 'windows.create(optional object createData, optional function callback)',
      update: 'windows.update(integer windowId, object updateInfo, optional function callback)',
      remove: 'windows.remove(integer windowId, optional function callback)',
    };
    const winStates = ['normal', 'minimized', 'maximized', 'fullscreen', 'locked-fullscreen'];
    // `(id?, object?, callback?)` as the signature `fn` has: checked, with
    // the callback split off.
    function winArgs(fn, a, withId, objName, props, objRequired) {
      const sig = `Error in invocation of ${winSig[fn]}`;
      a = [...a];
      const cb = typeof a[a.length - 1] === 'function' ? a.pop() : undefined;
      while (a.length && a[a.length - 1] === undefined) a.pop();
      const id = withId ? a.shift() : undefined;
      const obj = a.shift();
      const idOk = !withId || typeName(id) === 'integer';
      const objOk = objName === null ? obj === undefined : (obj === undefined || obj === null) ? !objRequired : typeof obj === 'object' && !Array.isArray(obj);
      if (a.length || !idOk || !objOk) throw new TypeError(`${sig}: No matching signature.`);
      for (const k of Object.keys(obj || {})) {
        const v = obj[k];
        if (!(k in props)) throw new TypeError(`${sig}: Error at parameter '${objName}': Unexpected property: '${k}'.`);
        if (v === undefined || v === null) continue;
        const want = props[k];
        if (Array.isArray(want)) {
          if (!want.includes(v)) throw new TypeError(`${sig}: Error at parameter '${objName}': Error at property '${k}': Value must be one of ${want.join(', ')}.`);
          continue;
        }
        const t = typeName(v);
        if (want !== 'any' && t !== want && !(want === 'number' && t === 'integer')) throw new TypeError(`${sig}: Error at parameter '${objName}': Error at property '${k}': Invalid type: expected ${want}, found ${t}.`);
      }
      return { id, obj: obj || {}, cb };
    }
    const queryProps = { populate: 'boolean', windowTypes: 'array' };
    const bounds = { left: 'integer', top: 'integer', width: 'integer', height: 'integer' };
    const found = (v, error) => Promise.resolve(v ? { value: v } : { error });
    const windows = {
      WINDOW_ID_NONE: -1,
      WINDOW_ID_CURRENT: -2,
      WindowType: { APP: 'app', CUSTOM_TAB: 'custom-tab', DEVTOOLS: 'devtools', NORMAL: 'normal', PANEL: 'panel', POPUP: 'popup' },
      WindowState: { FULLSCREEN: 'fullscreen', LOCKED_FULLSCREEN: 'locked-fullscreen', MAXIMIZED: 'maximized', MINIMIZED: 'minimized', NORMAL: 'normal' },
      CreateType: { NORMAL: 'normal', PANEL: 'panel', POPUP: 'popup' },
      get(...a) {
        const { id: w, obj, cb } = winArgs('get', a, true, 'queryOptions', queryProps);
        return settle(found(call('windows.get', at({ windowId: w, populate: !!obj.populate })), `No window with id: ${w}.`), cb);
      },
      getCurrent(...a) {
        const { obj, cb } = winArgs('getCurrent', a, false, 'queryOptions', queryProps);
        return settle(found(call('windows.getCurrent', at({ populate: !!obj.populate })), 'No current window'), cb);
      },
      getLastFocused(...a) {
        const { obj, cb } = winArgs('getLastFocused', a, false, 'queryOptions', queryProps);
        return settle(found(call('windows.getLastFocused', at({ populate: !!obj.populate })), 'No last-focused window'), cb);
      },
      getAll(...a) {
        const { obj, cb } = winArgs('getAll', a, false, 'queryOptions', queryProps);
        return settle(now(call('windows.getAll', at({ populate: !!obj.populate, windowTypes: obj.windowTypes }))), cb);
      },
      create(...a) {
        const { obj, cb } = winArgs('create', a, false, 'createData', Object.assign({ url: 'any', tabId: 'integer', focused: 'boolean', incognito: 'boolean', type: ['normal', 'panel', 'popup'], state: winStates, setSelfAsOpener: 'boolean' }, bounds));
        return settle(request('windows.create', at({ props: json(obj) })), cb);
      },
      update(...a) {
        const { id: w, obj, cb } = winArgs('update', a, true, 'updateInfo', Object.assign({ focused: 'boolean', drawAttention: 'boolean', state: winStates }, bounds), true);
        return settle(request('windows.update', at({ windowId: w, props: json(obj) })), cb);
      },
      remove(...a) {
        const { id: w, cb } = winArgs('remove', a, true, null, {});
        return settle(request('windows.remove', at({ windowId: w })), cb, () => undefined);
      },
      onCreated: ev('windows.onCreated'),
      onRemoved: ev('windows.onRemoved'),
      onFocusChanged: ev('windows.onFocusChanged'),
      onBoundsChanged: ev('windows.onBoundsChanged'),
    };
    const actionGet = (details, key) => call('action.get', at({ tabId: details && details.tabId }))[key];
    const action = {
      setBadgeText: (d, cb) => settle(now(call('action.setBadgeText', at(json(d)))), cb),
      getBadgeText: (d, cb) => settle(now(actionGet(d, 'text')), cb),
      setBadgeBackgroundColor: (d, cb) => settle(now(call('action.setBadgeBackgroundColor', at(json(d)))), cb),
      getBadgeBackgroundColor: (d, cb) => settle(now(actionGet(d, 'color')), cb),
      setTitle: (d, cb) => settle(now(call('action.setTitle', at(json(d)))), cb),
      getTitle: (d, cb) => settle(now(actionGet(d, 'title')), cb),
      setPopup: (d, cb) => settle(now(call('action.setPopup', at(json(d)))), cb),
      getPopup: (d, cb) => settle(now(actionGet(d, 'popup')), cb),
      enable: (t, cb) => settle(now(undefined), typeof t === 'function' ? t : cb),
      disable: (t, cb) => settle(now(undefined), typeof t === 'function' ? t : cb),
      openPopup: (o, cb) => settle(request('action.openPopup', at(json(o) || {})), typeof o === 'function' ? o : cb, () => undefined),
      onClicked: ev('action.onClicked'),
    };
    const scripting = {
      executeScript: (inj, cb) => settle(request('scripting.executeScript', at({ target: json(inj.target), files: inj.files, func: inj.func ? String(inj.func) : undefined, args: json(inj.args) })), cb),
      insertCSS: (inj, cb) => settle(request('scripting.insertCSS', at({ target: json(inj.target), files: inj.files, css: inj.css })), cb, () => undefined),
      removeCSS: (inj, cb) => settle(request('scripting.removeCSS', at({ target: json(inj.target), files: inj.files, css: inj.css })), cb, () => undefined),
    };
    const manifest = runtime.getManifest() || {};
    const granted = new Set(manifest.permissions || []);
    api.chrome = { runtime, storage, tabs, windows, action, i18n, extension };
    if (granted.has('scripting')) api.chrome.scripting = scripting;
    if (!granted.has('storage')) delete api.chrome.storage;
    if (!manifest.action) delete api.chrome.action;
    if (kind === 'page' && pageChrome()) Object.assign(api.chrome, { loadTimes: pageChrome().loadTimes, csi: pageChrome().csi });
    return api;
  }

  // Runs `source` (from `url`) in `w`'s global scope; errors go to the
  // console and the extension's card.
  function run(w, source, url, ext) {
    try {
      // As a script of the world's (its `const`s stay for the next one);
      // without `realmRun`, as eval code.
      if (w && realmRun) return realmRun(w, source, url);
      return (w || g).eval(`${source}\n//# sourceURL=${url}`);
    } catch (e) {
      console.error(`Uncaught ${String(e)}${e && e.stack ? `\n${e.stack}` : ''}`);
      call('error', { ext, message: `Uncaught ${String(e)}` });
      throw e;
    }
  }

  // Content scripts' worlds here, by extension.
  const worlds = new Map();
  function worldFor(ext) {
    let world = worlds.get(ext);
    if (!world) {
      // With no realm to be had, the scripts run in the page's own world.
      const w = isolatedWorld();
      const api = makeApi(ext, 'content');
      if (w) Object.defineProperty(w, 'chrome', { value: api.chrome, writable: true, configurable: true, enumerable: true });
      world = { w, api, ext };
      worlds.set(ext, world);
      H('ext', 'world', ext);
    }
    return world;
  }
  let own = null;

  // `runtime.onMessage` in a context: the first response wins.
  function deliverMessage(target, m) {
    const listeners = target.api.events.get('runtime.onMessage').listeners.slice();
    let responded = false;
    let keep = false;
    const answer = (o) => {
      if (responded) return;
      responded = true;
      call('respond', Object.assign({ ext: target.ext, port: m.port }, o));
    };
    const sendResponse = (v) => answer(v === undefined ? {} : { value: json(v) });
    for (const l of listeners) {
      let r;
      try {
        r = l(json(m.msg), m.sender, sendResponse);
      } catch (e) {
        console.error(e);
        answer({ error: errorText(e) });
        continue;
      }
      if (r === true) keep = true;
      else if (r && typeof r.then === 'function') {
        keep = true;
        r.then(sendResponse, (e) => answer({ error: errorText(e) }));
      }
    }
    if (!keep) answer({ closed: true, listener: listeners.length > 0 });
  }

  function fire(target, name, args) {
    const e = target.api.events.get(name);
    for (const l of e ? e.listeners.slice() : []) {
      try { l(...args); } catch (err) { console.error(err); call('error', { ext: target.ext, message: `Uncaught ${String(err)}` }); }
    }
    if (name === 'storage.onChanged') fire(target, `storage.${args[1]}.onChanged`, [args[0]]);
  }

  async function exec(target, m) {
    const frameId = g.top === g ? 0 : 1;
    try {
      let result;
      if (m.func) result = (target.w || g).eval(`(${m.func})`)(...(m.args || []));
      else for (const [url, src] of m.files || []) result = run(target.w, src, url, target.ext);
      if (result && typeof result.then === 'function') result = await result;
      call('respond', { ext: target.ext, port: m.port, value: { documentId: '', frameId, result: result === undefined ? null : json(result) } });
    } catch (e) {
      call('respond', { ext: target.ext, port: m.port, value: { documentId: '', frameId, result: null } });
    }
  }

  return {
    // `chrome` for the extension's own page or worker.
    own(info) {
      const api = makeApi(info.id, info.kind);
      own = { w: g, api, ext: info.id };
      return api.chrome;
    },
    mail(m) {
      if (m.t === 'reply') {
        const r = waiting.get(m.req);
        waiting.delete(m.req);
        if (r) r(m);
        return;
      }
      if (m.t === 'inject') {
        for (const s of m.scripts) {
          const world = worldFor(s.ext);
          for (const [url, src] of s.js) {
            try { run(world.w, src, url, s.ext); } catch (e) { /* reported */ }
          }
        }
        return;
      }
      const target = m.world ? worldFor(m.world) : own;
      if (!target) return;
      if (m.t === 'portMessage' || m.t === 'portClosed') {
        const p = ports.get(m.port);
        if (p && m.t === 'portMessage') p.message(m.msg);
        else if (p) p.closed(m.error);
        return;
      }
      if (m.t === 'connect') {
        const listeners = target.api.events.get('runtime.onConnect').listeners.slice();
        call('port.accept', { ext: target.ext, port: m.port, took: listeners.length > 0 });
        if (!listeners.length) return;
        const port = makePort(target, m.port, m.name, m.sender);
        for (const l of listeners) {
          try { l(port); } catch (err) { console.error(err); call('error', { ext: target.ext, message: `Uncaught ${String(err)}` }); }
        }
        return;
      }
      if (m.t === 'message') deliverMessage(target, m);
      else if (m.t === 'event') fire(target, m.name, m.args || []);
      else if (m.t === 'exec') exec(target, m);
      else if (m.t === 'css') {
        const sheets = [...(m.css ? [m.css] : []), ...(m.files || []).map(([, text]) => text)];
        for (const css of sheets) H('ext', 'sheet', css, !!m.remove);
        call('respond', { ext: target.ext, port: m.port, value: null });
      }
    },
  };
})
