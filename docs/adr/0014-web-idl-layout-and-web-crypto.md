# ADR-0014: Interfaces laid out as Web IDL places them; Web Crypto with ring

* Status: accepted
* Date: 2026-12-06

## Context
Chrominos's bindings began as plain objects: an event's `type`, `target` and
`bubbles` were properties of each instance, `crypto` was an object literal,
and a worker's `setTimeout` was a property of the global object itself.
Pages mostly do not notice, but libraries and integrity checks do: they read
`Object.getOwnPropertyNames(Event.prototype)`, call a getter on the wrong
object and expect `TypeError`, compare `Object.getPrototypeOf(self)` with
`DedicatedWorkerGlobalScope.prototype`, or call `crypto.subtle.digest`.
`scripts/api-diff.py` listed these as missing names in windows and in workers
(Google's reCAPTCHA runs much of its code in a worker and in frames, and
failed without a visible error).

Web IDL defines the layout: attributes are accessors on the interface
prototype, operations are prototype methods, both enumerable;
`[LegacyUnforgeable]` members such as `isTrusted` are the instance's own; a
`[Global]` interface keeps its own members on the global object while
inherited interfaces (`WorkerGlobalScope` and its mixins) keep theirs on
their prototypes.

## Decision
* Interfaces in `prelude.js` follow Web IDL's layout. An object's state sits
  behind a private symbol (`EV` for events, `RECT` for `DOMRect`, a `WeakMap`
  for `CryptoKey` material), and the prototype accessors read it; called on
  another object they throw `TypeError: Illegal invocation`. `idl(C)` makes a
  class's members enumerable and gives it its `Symbol.toStringTag`.
* Event dispatch follows DOM §2.9 (capture, target, bubble; `eventPhase`,
  `composedPath`, listener options), since the new state made the phases
  observable.
* A worker's global object gets the prototype chain Chrome has, and the
  shared members move onto `WorkerGlobalScope.prototype`. QuickJS's own
  `"global"` tag on the global object is removed (worker) or replaced by
  `Window` (window).
* Web Crypto's algorithm normalisation, key handling, usages and errors are
  in JavaScript; the byte operations are host operations in `crypto.rs`:
  SHA digests, HMAC and AES-GCM with `ring` (already in the build for TLS),
  and AES-CBC and AES-CTR, which `ring` lacks, as modes over the RustCrypto
  `aes` block cipher, checked against NIST SP 800-38A vectors. Algorithms
  not implemented reject with `NotSupportedError` naming the algorithm.
* Each behaviour is checked against Chrome by the `platform` oracle suite,
  which may return promises and ask a worker.

## Consequences
* What prototype-inspecting code sees matches Chrome for the covered
  interfaces; `api-diff` reports about 320 fewer missing names.
* Internal code can no longer assign event fields (`ev.target = …` would
  throw in strict code); it writes the state (`ev[EV].trusted = true`).
* `chrominos-js` depends on `ring` and `aes` directly.
* Amendment (2026-12-06): `Navigator` follows the same layout (its members
  on `Navigator.prototype`, `navigator` with no own properties), as do the
  interfaces added for what Google's pages look for (`Permissions`,
  `NetworkInformation`, `BatteryManager`, `StorageManager`, `Screen`,
  `PerformanceObserver`, Trusted Types, a live `NodeList` for
  `getElementsByName`). Instances carry their state behind a private
  symbol and the constructors throw `Illegal constructor`, as in Chrome.
* Not covered: the window's own prototype chain (`Window.prototype`), RSA,
  EC, Ed25519/X25519, AES-KW, PBKDF2, HKDF, other IV and tag sizes,
  and the large missing APIs (WebAssembly, streams, IndexedDB, WebSocket).
