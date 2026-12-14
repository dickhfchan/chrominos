# ADR-0062: Extensions in the browser: the extensions page, toolbar and popup

* Status: accepted
* Date: 2026-12-12

## Context
ADR-0060 and ADR-0061 run extensions inside the script crate: manifests,
content scripts, the background worker and `chrome.*`. A user still needs
the browser's side of them, as Chrome gives it:
* `chrome://extensions`, with Developer mode, "Load unpacked", and a card
  for each extension (on/off, Remove, reload, errors);
* the ⋮ menu's Extensions › Manage Extensions;
* the toolbar's puzzle button, whose menu lists the extensions with pin
  toggles, and the pinned extensions' buttons with their badges;
* the action popup: the extension's `default_popup` page in a bubble
  under its button;
* installed extensions kept in the profile, so they come back at the next
  start.

The oracle is a scratch Chrome 159 (headed, 1000 × 700 and 1200 × 800,
captured with `screencapture -l` of its window), with test extensions
loaded over `Extensions.loadUnpacked` (TESTING.md). Its profile files were
read after a graceful close. Chrome's own UI cannot be clicked from
outside, so the puzzle menu was not captured; its layout follows
Chromium's `ExtensionsMenuView`.

## Decision
* **Profile** (`chrominos-shell/src/extensions.rs`). Chrome's keys:
  * `Secure Preferences` › `extensions.settings.<id>`: `path`,
    `location` 4 (unpacked), `disable_reasons` (`[]` on, `[1]` turned
    off by the user), `first_install_time` / `last_update_time` (µs since
    1601, as strings), `granted_permissions` / `active_permissions`
    (`api`, `explicit_host`, `scriptable_host`), `from_webstore` false.
    Other keys in the file are kept. Chrome signs this file with
    `protection.macs`; Chrominos does not, and Chrome would reset an
    entry it cannot verify.
  * `Preferences` › `extensions.pinned_extensions` (toolbar order) and
    `extensions.ui.developer_mode`. "Pin new extensions to Toolbar" is
    kept under `extensions.ui.pin_new_to_toolbar` (ours); on by default,
    as Chrome pins a newly loaded unpacked extension.
  * At start the entries are loaded oldest first. A folder that no
    longer loads becomes a "Failed to load extension" dialog. Enabled
    extensions' workers start (no `onInstalled`, as at Chrome's start).
  * Incognito has no profile folder and runs no extensions.
  * `--load-extension=a,b` (Chromium's flag) loads folders for one run
    only, not written to the profile.
* **`chrominos://extensions`** (`webui/extensions.html`, through
  `chrominos.send('extensions.*')` at the head of the WebUI chain):
  * Chrome's layout: the title, the search field and Developer mode;
    with Developer mode, the "Load unpacked" / "Pack extension" (greyed) /
    "Update" row; the left list; "All Extensions" with "Pin new
    extensions to Toolbar"; 400 px cards with icon, name, version,
    description, and in Developer mode the id, "Inspect views service
    worker" and the reload button; Remove (with Chrome's
    "Remove “name”?" dialog), the on/off toggle, and Errors when scripts
    threw. Turned-off extensions' icons are grey.
  * "Load unpacked" wakes the main thread (`UserEvent::LoadUnpacked`),
    which runs AppKit's folder chooser (`dialogs::choose_folder`), since
    the chooser runs on the main thread only.
  * Loading a folder already installed reloads it (`onInstalled` with
    `update`), as Chrome does. Removing one deletes its storage.
  * The page polls once a second, as the other WebUI pages do.
  * Details opens the options page, if there is one (Chrome's details
    subpage is not built).
* **⋮ menu**: Extensions opens Chrome's submenu, with "Manage
  Extensions" (the page) and "Visit Chrome Web Store" (greyed: there is
  no Web Store).
* **Toolbar** (`chrominos-ui/src/extensions.rs`). Shown once an extension
  is on, as in Chrome. Measured at 1000 px:
  * pinned buttons on a 36 px pitch, then the puzzle button, then a
    2 × 16 px separator in the frame colour, 11 px before the profile
    button; the omnibox ends 14 px before the first button;
  * icons at 16 px;
  * the badge at the icon's bottom right: 13.5 px high, at least 16 px
    wide, radius 3, bold 9.5 px text. With no colour set it is drawn
    `#f2f2f2` with dark text, the colour Chrome draws for the default
    `[0, 0, 0, 0]`; otherwise the colour, with black or white text,
    whichever reads;
  * an extension without an icon gets Chrome's grey tile with its
    initial;
  * the tooltip is `default_title`.
  * The puzzle menu (a 320 px panel under the button) lists the
    extensions by name with a pin each, then "Manage extensions".
    Clicking a row runs the extension's action.
* **Action**: a click on a button opens its popup, or sends
  `action.onClicked` to the worker when there is none.
* **Popup**:
  * The page loads on a thread of its own with no tab (as Chrome's
    popup is not in a tab), and then lives in a `PageHost` like a tab's
    page.
  * Size: Blink's auto-resize, from 25 × 25 to 800 × 600. The page is
    laid out 25 px wide; its document width is the popup's width, its
    content height the height. A popup that sets its body's width gets
    that width (272 × 117 for the test popup, the same as Chrome's), and
    one that does not wraps to its longest word, as Chrome's do.
  * Each repaint fits it again and draws it to a bitmap on the page's
    thread (`UserEvent::PopupFrame`). The UI draws the bitmap in a bubble
    under the button, right edges aligned (under the puzzle button for
    an unpinned extension). While it is open, the button gets a grey
    circle and the extensions area an outline, as in Chrome.
  * Pointer input over it goes to its page, and keys go to its focused
    field. Escape, a click outside, or the button again closes it; its
    page ends with it.
  * A link in it opens a new tab.
  * `chrome.action.openPopup()` opens it as a click would (Chrome 127+);
    the window check in TESTING uses it, since nothing outside can click
    Chrome's or Chrominos's button.
* **Tabs for `chrome.tabs`**: every refresh reports the window's tabs to
  `extension_api::update_tabs`, which turns differences into events.
  Loader threads set the tab the page's scripts belong to
  (`set_thread_tab`). `create`, `update`, `remove` and `reload` come to
  the main thread as `UserEvent::ExtensionTabs`. `create` answers with
  Chrome's `pendingUrl` and `status: "loading"`.

## Consequences
* One window: `windowId` is always 1, and there is no `chrome.windows`.
* The popup is redrawn whole on each change, which is fine at its size.
  It does not scroll; content past 600 px is cut off.
* "Inspect views" is not a link: DevTools for the worker and popup are
  not wired.
* No keyboard shortcuts page, packing or updating from a store; "Update"
  reloads every unpacked extension, as Chrome's button does for them.
* The `Secure Preferences` MACs are not written, so the file is Chrome's
  shape but not a profile Chrome would trust as is.
