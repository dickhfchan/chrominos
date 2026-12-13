# ADR-0060: Extensions (Manifest V3, unpacked)

* Status: accepted
* Date: 2026-12-12

## Context
Chrome runs extensions: a folder with a `manifest.json`, loaded unpacked
from `chrome://extensions` in developer mode. Manifest V3 gives an
extension these parts:
* a background service worker;
* content scripts that run in web pages;
* an action (a toolbar button with a badge and a popup);
* an options page;
* the `chrome.*` APIs (`runtime`, `storage`, `tabs`, `action`,
  `scripting`, …).

Chrominos had none of these. The oracle is Chrome 159. Branded Chrome
ignores `--load-extension`, but with `--enable-unsafe-extension-debugging`
and `--remote-debugging-pipe` the CDP method `Extensions.loadUnpacked`
loads a folder into a scratch profile. Test extensions were loaded that
way, and the following were read from that Chrome:
* the ids;
* the manifest errors;
* what messages, storage and the runtime API give;
* the profile's `Secure Preferences` entries.

## Decision
* **Ids.** An unpacked extension's id is the first 128 bits of the
  SHA-256 of its folder's absolute path (symlinks resolved), each hex
  digit mapped to `a`–`p` (`extensions::id_for_path`, with `ring`).
  Chrome gave the same id for the same folder.
* **Manifest** (`chrominos-js/src/extensions.rs`, `load`). The manifest
  is read the way Chrome reads it:
  * comments are allowed; trailing commas are not;
  * `manifest_version` must be 3 or more, and 2 is refused with Chrome's
    "unsupported manifest version" message;
  * a version is 1–4 parts, each at most 65536;
  * `name`, `version`, `description`, `icons`, `permissions`,
    `host_permissions`, `content_scripts`, `background.service_worker`,
    `action`, `options_page` / `options_ui.page` and
    `web_accessible_resources` are read.

  Every error is worded as Chrome words it. For example:
  * "Could not load javascript 'x.js' for script."
  * "Invalid value for 'content_scripts[0].matches[0]': Invalid host
    wildcard."
  * "Could not load background script ''." (Chrome names no file.)
  * Bad JSON: "Manifest is not valid JSON.  " followed by the JSON
    reader's message. Chrome's reader is serde_json_lenient; where
    serde_json says "a value", the innermost open container is named
    instead.

  Unknown permissions load, with Chrome's "Permission '…' is unknown or
  URL pattern is malformed." warning.
* **Match patterns** follow Chrome's `URLPattern`:
  * `*` as a scheme means http and https;
  * `*.host` matches the host and its subdomains;
  * no port means any port;
  * the path glob is matched against the path and query;
  * content scripts take http, https, file and ftp; host permissions
    also take ws and wss.
* **Registry.** `extensions::install`, `uninstall`, `set_enabled` and
  `installed` keep a process-wide list. Pages, workers and the browser
  all read it. The browser keeps the list in the profile (ADR-0062).
* **`chrome-extension://<id>/<path>`** is served from the extension's
  folder. `chrominos_net::set_extension_resolver` is the hook: net is
  below the JS crate, and the JS crate sets the resolver when the first
  extension is installed. A path cannot leave the folder (`..` is
  refused).
* **Contexts and calls** (`extension_api.rs`). Every script context that
  can call `chrome.*` is recorded by its mail id (ADR-0011):
  * an extension page (its URL's host is an enabled extension);
  * a background worker;
  * a page with content scripts (it lists the extensions with a world
    there).

  The loader thread's tab (`set_thread_tab`) becomes the context's tab.
  Script calls `H('ext', name, json)`:
  * Synchronous answers (`storage.*`, `tabs.query`, `action.*`,
    `getManifest`) return at once; the script side still answers them
    through promises or callbacks, as Chrome does.
  * Other answers come later as `Mail::Extension`. The prelude's
    `__extMail()` hook takes them from a host-side queue: it has no
    arguments, so a page that calls it cannot slip in its own message.
* **Messages.**
  * `runtime.sendMessage` goes to the extension's other contexts: its
    worker and its pages, not its content scripts.
  * `tabs.sendMessage` goes to the extension's worlds in that tab.

  Chrome's rules are kept:
  * The first response wins.
  * A listener keeps the channel open by returning `true` or a promise.
  * A thrown error rejects with its message.
  * If listeners ran but none responded, the promise resolves with
    `undefined`, and a callback gets `lastError` "The message port closed
    before a response was received.".
  * If nothing listened or nothing received, the call fails with "Could
    not establish connection. Receiving end does not exist.".

  Messages travel as JSON, as in Chrome. `sender` has Chrome's keys
  (`documentId`, `documentLifecycle`, `frameId`, `id`, `origin`, `tab`,
  `url`), and its `tab` has Chrome's `tabs.Tab` keys.
* **Storage.** The areas are `local`, `sync` and `session`.
  * `local` and `sync` are written through to the profile's `Local
    Extension Settings/<id>.json` and `Sync Extension Settings/<id>.json`:
    Chrome's folder names, but a JSON file where Chrome keeps LevelDB.
  * `session` lives in memory.
  * `get` takes `null`, a key, a list of keys, or an object of defaults.
  * `onChanged` gets `{key: {oldValue, newValue}}` and the area name, in
    every context of the extension, worlds included.
* **Background service worker.** One long-lived dedicated worker per
  extension, run by `WorkerHandle` (ADR-0011) on a thread of its own,
  which sleeps until mail arrives or a timer is due. `runtime.onInstalled`
  fires with `install` when the extension is loaded, and with `update`
  when it is reloaded. Chrome would stop an idle worker after 30 s;
  Chrominos keeps it running.
* **Tabs.** The browser reports its tabs (`update_tabs`), and the
  changes since the last report become `tabs.onCreated`, `onUpdated`,
  `onActivated` and `onRemoved`. `query` and `get` are answered from
  that report. `url`, `title` and `favIconUrl` are shown only with the
  `tabs` permission or a matching host permission. `create`, `update`,
  `remove` and `reload` are passed to the browser (`set_browser`), which
  answers when it has done them.
* **Action.** `setBadgeText`, `setBadgeBackgroundColor`, `setTitle` and
  `setPopup`, each for all tabs or one tab, plus their getters.
  `action_state` gives the browser what to draw. `onClicked` fires when
  the button has no popup.
* **Scripting.** `executeScript` takes `files`, or `func` with `args`. It
  runs in the extension's world in the tab (made if it has none there),
  its frames too with `allFrames`. The result is one `{documentId,
  frameId, result}` per frame, with a promise's value awaited.
  `insertCSS` and `removeCSS` add a sheet to, or remove it from, the
  document's injected sheets (ADR-0061).
* **Errors.** Uncaught errors in an extension's worker, pages, content
  scripts and listeners are kept per extension for its card.

## Consequences
* Extensions run with no change to the engine's per-page model. A
  worker or page that belongs to an extension is an ordinary context
  with a `chrome` global.
* `runtime.connect` and ports, `i18n` messages (`_locales`), `alarms`,
  `contextMenus`, `declarativeNetRequest`, `webRequest`, `commands`,
  `externally_connectable` and the side panel are not implemented.
* `web_accessible_resources` is parsed but not enforced: a page can
  fetch any file of an enabled extension.
* The worker never stops, so a long-lived extension holds a thread and
  its memory. Chrome would stop an idle worker and wake it for an event.
