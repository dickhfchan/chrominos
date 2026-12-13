# ADR-0063: Named access on the Window object

* Status: accepted
* Date: 2026-12-13

## Context
In Chrome, `<pre id=out>` makes `out` (and `window.out`) the element:
HTML §7.2.2.3 makes an element's `id`, and the `name` of `embed`, `form`,
`img` and `object` elements, a supported property name of `Window`. Older
pages, tutorials and demos use it, and the WebGPU work hit it on its own
test page. Web IDL §3.7.4 puts these properties on the *named properties
object* (`WindowProperties`), between `Window.prototype` and
`EventTarget.prototype`. Its visibility rule hides a name that `window`
or any of its prototypes already has, so ids never shadow `location`,
`alert`, `toString` or declared globals.

Chrominos had the `WindowProperties` object in the chain (ADR-0014) but it
was an ordinary empty object. `frames[0]` and `window[0]` were missing
(both `undefined`), and `location` was a plain object (`[object Object]`).

## Decision
* **A Proxy in the `WindowProperties` slot.** Its target is the old empty
  object. `get`, `has` and `getOwnPropertyDescriptor` run the visibility
  rule:
  * not an own property of the global;
  * not an own property of `Window.prototype` or anything above it.

  They then ask the host. `defineProperty` fails and `deleteProperty`
  fails for a visible name, as in Chrome. `ownKeys` lists nothing, as
  Chrome's does.
* **One host walk, `named`.** It returns, in tree order, the document's
  elements with that id (or name, for the four tags) and the iframes with
  that name. A lookup that misses, which is every undeclared global, costs
  one walk and no allocation in script.
* **What a lookup returns:**
  * a named iframe gives its `contentWindow`;
  * one element gives itself;
  * two or more give a live collection tagged `HTMLCollection`, with
    `length`, indices, `item` and `namedItem`.
* **Child windows by index.** Spec-wise, `window[0]` is the WindowProxy's
  own indexed property. `window` is not a proxy here, so the named
  properties object serves array indices too, as the `iframe`/`frame`
  elements' windows in tree order. Values match Chrome. The one
  difference: `hasOwnProperty.call(window, '0')` is false.
* **`Location` is an interface.** `location` gets `Location.prototype`
  (tagged `Location`), and `Location` is a global that throws when
  constructed. Its members stay the instance's own, as in Chrome.
* **V8 only.** QuickJS reads a global through `[[Get]]` on the prototype
  chain without `[[HasProperty]]` first. A proxy there would make every
  undeclared name `undefined` instead of a `ReferenceError`. So under
  `CHROMINOS_JS_ENGINE=quickjs` the object stays plain and named access is
  off.

## Consequences
* 65 cases recorded from Chrome 159 match (`tests/named`). They cover:
  * the runner's own `<pre id=out>`;
  * descriptors and the object's traps;
  * repeated names, live collections, and which tags' names count;
  * built-ins winning, assignment shadowing, and declarations;
  * iframes by name and by index;
  * templates, shadow trees and detached elements not counting;
  * id and name changes;
  * `Location`.
* There is still no general `HTMLCollection` interface. Other collections
  are arrays, as before (SRS §6 backlog, DOM interface objects).
* A same-origin blank iframe's window shares `Window.prototype` with the
  page. Unqualified names inside it therefore see the parent document's
  elements, not its own.

## Update (2026-12-13): an interceptor, not a Proxy
The Proxy kept V8 from throwing a `ReferenceError` when strict code
assigned to an undeclared name. V8 sends any store that reaches a proxy in
the prototype chain to the proxy's `[[Set]]`. The proxy then defined the
name on the global, so V8 never saw an unresolvable reference. Inside the
`set` trap, that store looks exactly like `window.x = …`, so no trap could
tell them apart.

The named properties object is now made natively, as Blink makes it:
* `__newNamedProperties(prototype, lookup)` in `v8.rs` builds an object
  from a template with named and indexed property interceptors (get,
  query, descriptor, delete, define) and an immutable prototype.
* The interceptors call the prelude's same `lookup` (the visibility rule
  and the host walk).
* An interceptor that declines lets V8 go on up the chain. A strict store
  to an unknown name therefore fails as it should, even when an element
  of that name is visible, as in Chrome.
* `defineProperty` throws a `TypeError`, deleting a visible name returns
  false, `setPrototypeOf` throws, and `Symbol.toStringTag` is
  `WindowProperties`. All of this is as before.

`tests/named` gains 6 cases recorded from Chrome 159 (71 in all): strict
and sloppy stores to undeclared names, with and without a visible
element, and a strict `window.x = …`.

