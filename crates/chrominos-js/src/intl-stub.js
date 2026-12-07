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
  let loaded = false;
  function load() {
    if (loaded) return;
    loaded = true;
    g.__intlHost = H;
    try {
      (0, eval)(H('intlSource'));
    } finally {
      delete g.__intlHost;
    }
  }
  for (const [o, k] of lazy) {
    Object.defineProperty(o, k, {
      configurable: true,
      enumerable: false,
      get() { load(); return o[k]; },
      set(v) { load(); Object.defineProperty(o, k, { value: v, writable: true, configurable: true, enumerable: false }); },
    });
  }
})(globalThis);
