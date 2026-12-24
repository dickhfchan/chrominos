// Installs Intl lazily (SRS FR-JS-12): `Intl` and the locale-sensitive
// methods of Number, BigInt, String and Date are accessors that load
// intl.js on first use, which then replaces them with the real values.
// Runs before the prelude, which removes `__host` from the global object.
(function (g) {
  'use strict';
  const H = g.__host;
  const lazy = [
    [g, 'Intl'], [Number.prototype, 'toLocaleString'], [BigInt.prototype, 'toLocaleString'], [String.prototype, 'localeCompare'],
    [Date.prototype, 'toLocaleString'], [Date.prototype, 'toLocaleDateString'], [Date.prototype, 'toLocaleTimeString'],
  ];
  const useLazy = typeof g.__lazyProperty === 'function';
  let loaded = false;
  const made = []; // [prototype, name, function], from intl.js
  function load() {
    if (loaded) return;
    loaded = true;
    g.__intlHost = H;
    if (useLazy) g.__intlDefer = made;
    try {
      (0, eval)(H('intlSource'));
    } finally {
      delete g.__intlHost;
      delete g.__intlDefer;
    }
  }
  // With V8 the methods are data properties made when first read (the
  // real ones are functions, not accessors): intl.js hands them over
  // instead of defining them, since a property cannot be redefined while
  // it is being made.
  const lazyProperty = g.__lazyProperty;
  for (const [o, k] of lazy) {
    if (useLazy && o !== g) {
      lazyProperty(o, k, false, () => {
        load();
        const m = made.find((e) => e[0] === o && e[1] === k);
        return m && m[2];
      });
      continue;
    }
    Object.defineProperty(o, k, {
      configurable: true,
      enumerable: false,
      get() { load(); return o[k]; },
      set(v) { load(); Object.defineProperty(o, k, { value: v, writable: true, configurable: true, enumerable: false }); },
    });
  }
})(globalThis);
