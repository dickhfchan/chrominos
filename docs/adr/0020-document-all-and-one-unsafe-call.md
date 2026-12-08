# ADR-0020: `document.all` and the workspace's one `unsafe` call

Status: accepted (2026-12-07)

## Context
Our crates have been `#![forbid(unsafe_code)]` (ARCHITECTURE "Safety",
ADR-0010: "all `unsafe` stays inside `rquickjs`").

`document.all` (HTML §2.7.2.1) is the one web object that the language
spec gives special treatment: ECMA-262 Annex B.3.6's [[IsHTMLDDA]] slot.
In Chrome, `typeof document.all` is `"undefined"`, it converts to
`false`, and `document.all == null` holds, but `document.all !== undefined`.

Pages depend on both halves:
* Legacy pages sniff Internet Explorer with `if (document.all)`. A truthy
  object would send them down IE-only paths (`attachEvent`,
  `currentStyle`).
* polymer-resin, YouTube's binding sanitizer, passes falsy values through
  with `if (!v && v !== document.all) return v`. With `document.all`
  undefined, `undefined` fails that test and is "sanitized" to a truthy
  placeholder. Every `hidden="[[maybeUndefined]]"` binding then hides its
  element, as YouTube's side-menu icons were.

QuickJS implements the slot (`JS_SetIsHTMLDDA`, used by its test262
harness), but rquickjs 0.15 exposes it only as a raw FFI function.

## Decision
* The workspace lint becomes `unsafe_code = "deny"`.
* Exactly one function, `mark_html_dda` in `chrominos-js/src/quickjs.rs`,
  carries `#[allow(unsafe_code)]`. It calls `JS_SetIsHTMLDDA` on an object
  value of the live context, with a `SAFETY` comment.
* The prelude receives it as `__markHTMLDDA` (removed from the global
  before page scripts run). It builds `document.all` as a callable,
  indexable `Proxy` (HTMLAllCollection: items in tree order, lookup by id
  and by the `name` of the elements that may have one, `item`,
  `namedItem`) and marks it once per document.

## Consequences
* `document.all` behaves as in Chrome on both kinds of page.
* Any further `unsafe` needs its own ADR. Reviewers can find the one
  exception with `grep -rn 'allow(unsafe_code)' crates`.
* If rquickjs gains a safe wrapper, or the JavaScript engine changes
  (ADR-0010's boundary), the exception goes away and the lint returns to
  `forbid`.
