# ADR-0041: Developer tools: Chrome's DevTools over the DevTools Protocol

* Status: accepted
* Date: 2026-12-12

## Context
The app menu's More tools → Developer tools (ADR-0040) needs an
inspector: a console, the element tree with styles and box model, and
later network and sources. Building our own panels would take months and
still not be Chrome's. Chrome's DevTools is a web app that talks to the
browser only through the Chrome DevTools Protocol (CDP), and Chrome
serves CDP for remote debugging (`--remote-debugging-port`): any browser
that speaks it is inspected by Chrome's real DevTools.

## Decision
* **Server.** A new crate, `chrominos-devtools`, serves Chrome's endpoints
  on `127.0.0.1`: `GET /json/version`, `GET /json` (`/json/list`) and a
  WebSocket per page at `/devtools/page/<id>` (RFC 6455 framing written
  here; SHA-1 from `ring`). Target ids are tab ids written as Chrome writes
  target ids (32 hex digits) and survive navigations. The browser supplies
  a `Backend`: the tabs, a way to run a job on a tab's page thread
  (ADR-0037), and navigations.
* **Where each domain is served.**
  * *Runtime, Log, the console* — by an agent in the page's script context
    (`prelude.js`), as Chrome's injected script once did: messages arrive
    as a `UserInput::DevTools`, replies and events leave through a host op
    and `InputOutcome::devtools`. It builds `RemoteObject`s and previews,
    keeps objects by id and group, answers `getProperties`,
    `callFunctionOn`, `releaseObject(Group)`, and replays the last 1000
    console messages to each client at `Runtime.enable`. Console calls carry
    their values; other log lines (network errors, uncaught script errors)
    are `Log.entryAdded`.
  * *Console input* (`Runtime.evaluate`) runs as a global script through a
    new engine call, `ScriptEngine::eval_keep` (V8 and QuickJS), which keeps
    the completion value or the thrown value on the global object for the
    agent to describe; `let`/`const` stay declared for later input, and in
    REPL mode a redeclaration becomes an assignment, as Chrome's console
    allows. The command-line API (`$0`–`$4`, `$`, `$$`, `$_`, `keys`,
    `values`) is on the global object only while such input runs. Eager
    evaluation (`throwOnSideEffect`) is declined as Chrome declines input with
    side effects.
  * *DOM, CSS, Overlay, Page, Target* — in Rust on the page's thread:
    `DOM.Node`s (node id = arena index + 1; whitespace-only text left out,
    a lone text child sent with its parent, as Chrome's agent does), outer
    HTML, box models and computed styles (the `getComputedStyle()` resolver),
    the highlight drawn over the page, and "select an element" mode (the
    pointer highlights, a press picks it as `Overlay.inspectNodeRequested`
    and never reaches the page).
  * Methods that only switch something on or set something Chrominos does
    not have are accepted with `{}`, so the front-end carries on; anything
    else fails with Chrome's `-32601 'X' wasn't found`.
* **Opening it: docked.** Developer tools (⌥⌘I, ⌥⌘J) starts the server on
  port 9222 (or a free one) and docks Chrome's own front-end
  (`devtools://devtools/bundled/devtools_app.html?ws=…`) to the right of
  the page, as Chrome docks it by default: a third of the window at first,
  the divider draggable, the page's viewport narrowed to what is left.
  Chrominos cannot run that front-end itself yet, and Chrome refuses
  `devtools://` URLs from its command line, so a headless Chrome (a
  temporary profile of its own, never the user's; stopped with the window)
  opens one page per tab with DevTools, navigated there over CDP, sized to
  the pane in whole CSS px (`Emulation.setDeviceMetricsOverride`; a frame
  resampled by even one pixel blurs, so the screencast is never asked to
  fit a size) and started at the
  window's device scale (`--force-device-scale-factor`: Emulation's scale
  does not reach the screencast). Its pictures come back by
  `Page.startScreencast` (PNG, at device pixels, so text stays sharp) and
  the pane shows the latest at the CSS size the frame reports, never
  stretched, so dragging the divider shows the last picture unscaled until
  the next arrives. Checked by capturing the front-end directly
  (`Page.captureScreenshot`) and the Chrominos window at the same moment:
  the pane's pixels are identical. Headless and windowed Chrome draw the
  same text (measured on the same page at 2×). The shell that starts Chrome stops it once Chrominos is
  gone, however it ended, and stale profiles are removed; the pointer, wheel and keys
  over the pane go back as `Input.dispatchMouseEvent`/`dispatchKeyEvent`
  (⌘A/C/X/Z as editing commands, ⌘V as `Input.insertText` from the
  clipboard). Only the active tab's front-end draws; each tab keeps its own.
  The front-end hides its ✕ when Chrome itself has not docked it, and its
  `can_dock=true` lays out room for the page inside the pane, so once it
  has loaded, a script shows the button (`DockController.closeButton`) and
  hands its `closeWindow` message to a binding, which closes the pane.
  `chrominos --remote-debugging-port N` and `--auto-open-devtools-for-tabs`
  work as Chrome's flags do; with the server running, chrome://inspect in
  any Chrome lists Chrominos's tabs.

## Consequences
* Chrome's Elements and Console panels work against Chrominos, and the
  scripts that probe Chrome over CDP can probe Chrominos the same way.
* Verified against Chrome on one page by running the same calls on both
  (`dt_probe.py` in TESTING §5): RemoteObjects, previews, the DOM tree,
  computed styles and outer HTML match; box quads differ by layout's
  rounding (Chrome snaps to 1/64 px).
* Gaps: no DOM mutation events (the tree is as it was when expanded);
  matched CSS rules (the Styles pane shows only `element.style`); editing
  from the panels; Network, Sources/Debugger, Performance and Memory; the
  screencast; frames' documents; inline scripts' line numbers count from
  the script, not the document. Docked: the pane shows the cursor as an
  arrow (the front-end's cursor shapes are not passed on), copying from it
  goes to the headless Chrome's clipboard, there is no undock or
  dock-to-bottom, and the headless Chrome costs a few hundred MB while open.
