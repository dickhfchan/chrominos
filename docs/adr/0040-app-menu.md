# ADR-0040: The app menu in Chrome's layout, with greyed-out commands

* Status: accepted
* Date: 2026-12-12

## Context
The ⋮ menu (FR-UI-12) listed only what Chrominos could do: New tab, New
window, the zoom row, Reload, Save page, Close tab and Quit. Chrome's
menu (macOS, 2025 layout) has three tiles, a "Your Chrome" section, a
"Tools and actions" section with the zoom row, submenus (Find and edit;
Cast, save, and share; More tools; Help) and Help and Settings at the
foot. Developer tools, the next feature (ADR-0041), lives under More
tools, so the menu needs Chrome's structure first.

## Decision
* `chrominos-ui::menu` models the menu as data: tiles, two lists of
  `Row`s (command, label, icon, shortcut or ›), the zoom row, the footer,
  and a submenu table (`Submenu` → rows and separators).
* Every row Chrome shows is drawn, in Chrome's order and sizes (322 DIP
  wide, 32 DIP rows, 42 DIP section headers, colours sampled from
  Chrome). Commands Chrominos cannot perform yet are greyed out (38%
  alpha, as Material draws disabled items) and ignore clicks:
  `MenuCommand::enabled` is the single list of what works. A feature
  turns its row on when it lands.
* Google-only rows are left out, as in Chromium builds: the signed-in
  profile row, "Open Gemini in Chrome" and "Search this tab with Google
  Lens". "Your Chrome" reads "Your Chrominos".
* Reload, Close tab and Quit left the menu, as Chrome's has none of
  them; their shortcuts stay.
* Resting on a › row opens its submenu, resting on another row of the
  menu closes it, a click on a › row opens it too, and Esc closes the
  submenu before the menu (as Chrome). Submenus open on the right of the
  menu when they fit, else on the left; Help's opens upwards.
* Incognito starts a new process (one window per process, as New
  window) with the cookie store, localStorage file and disk cache off,
  so nothing it does is written to disk. Copy link copies the tab's URL.
* `chrominos screenshot-ui --menu [--submenu more-tools]` renders the
  menu offscreen for comparison with a Chrome capture.

## Consequences
* The menu has Chrome's shape now; later features only flip
  `enabled` and wire a handler in the shell.
* Headless Chrome does not draw its menu, so the comparison is against a
  window capture, not `scripts/compare-ui.sh`.
* Gaps: no keyboard navigation inside the menu; the Incognito window has
  Chrominos's normal colours (Chrome's is dark); icons are drawn from
  primitives and differ from Chrome's Material Symbols in detail; menus
  taller than the window are not scrolled.
