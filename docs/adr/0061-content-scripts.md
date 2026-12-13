# ADR-0061: Content scripts in isolated worlds

* Status: accepted
* Date: 2026-12-12

## Context
Chrome runs an extension's content scripts in an *isolated world*:
* a JavaScript global of the extension's own, with its own built-ins
  and its own wrappers for the page's DOM;
* the page's DOM is shared.

So the page cannot see the scripts' variables, the scripts cannot see
the page's, and both see the same document. Measured in Chrome 159 with
a test extension:
* `document_start` runs before anything is parsed into `<html>`, with
  `readyState` "loading".
* `document_end` runs after `DOMContentLoaded`'s listeners.
* `document_idle` runs after that and, on a simple page, before `load`.
* Listeners that the page and the content scripts add to the same node
  fire in the order they were added.
* Top-level declarations, `const` included, carry over from one content
  script to the next in the same world.
* `window.x = 1` in the world is invisible to the page, and so is an
  expando on a DOM node.
* The `css` sheets apply before the page's own: the page's rule wins at
  equal specificity, `!important` wins over it, and the sheet is not in
  `document.styleSheets`.
* A world's `chrome` has `csi`, `dom`, `extension`, `i18n`, `loadTimes`,
  `runtime` and `storage`, and no `tabs`.

A page's scripts run in one engine context, on its own thread.
Chrominos already makes extra realms (`__newRealm`) for blank frames'
windows.

## Decision
* **One world per extension per document.** The world is a fresh realm
  (V8 context, same isolate; a QuickJS realm). Its global gets:
  * this page's platform globals, as they were when the prelude ended
    and before any page script ran (`platformGlobals`). The realm keeps
    its own built-ins;
  * `window`, `self` and `frames` naming the world's global;
  * `document`, `location`, `top` and `parent` naming the page's;
  * `addEventListener`, `removeEventListener` and `dispatchEvent`
    acting on the page's window;
  * `chrome`, made by `extension.js` for that extension.

  The DOM wrappers and event listener lists are the prelude's, shared
  with the page, so listeners fire in the order they were added, as in
  Chrome.
* **Scripts run as scripts of the world.** V8's `__realmRun(global,
  source, name)` compiles and runs a classic script in the realm's
  context, so top-level `let` and `const` carry over between files, as
  in Chrome. QuickJS has no such entry point: there the files run as
  eval code in the realm, and their `let`/`const` stay per file.
* **When.** `boot` asks `extension_api::injections(url, framed)` for the
  entries whose `matches` and `exclude_matches` take the document's URL
  (frames only with `all_frames`). If an entry has `document_start`
  scripts, the parser view holds back everything inside `<html>`, so
  those scripts see no `<head>` or `<body>`, as in Chrome. `document_end`
  runs after `__fire('DOMContentLoaded')`, then `document_idle`, then
  `load`. A page with no scripts of its own still gets a script context
  when it has content scripts.
* **Stylesheets.** `Document.injected_sheets` holds the text of
  extensions' sheets. The cascade puts them before the document's author
  sheets, and they are not in `document.styleSheets`.
  `scripting.insertCSS` and `removeCSS` change the list at run time and
  mark style stale.
* **No forged injections.** `__extMail()` takes injections and messages
  from the host's queue. A page that calls it can only make real ones run
  early.

## Consequences
* The page's DOM wrappers and the world's are the same objects, unlike
  Chrome's: an expando set on a node by one side is seen by the other,
  and so are changes the page makes to DOM prototypes. Globals
  (`window.x`) are separate.
* Event handler properties (`window.onload = …`) set from a world set
  the page's handler.
* Past the engine's realm limit (64 per page in V8), a world falls back
  to the page's own global and is not isolated.
* Errors in content scripts appear in the page's console and on the
  extension's card, as in Chrome.
