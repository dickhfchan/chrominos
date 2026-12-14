# ADR-0044: Browsing history

* Status: accepted
* Date: 2026-12-12

## Context
Chrome records each page a tab shows and lists the visits at
`chrome://history` (menu History › History, ⌘Y), where they can be
searched, opened and removed; Delete browsing data's first row deletes
them. Chrominos kept no history. Chrome is the oracle for what is
recorded, how the list groups it and how the page looks.

## Decision
* **What is recorded**: a visit (URL, title, time) each time a tab
  commits a page that loaded: typed, followed, back/forward, reloads,
  the final URL after redirects. Not failed loads (error pages), not
  downloads (ADR-0043), and only schemes Chrome's `CanAddURL` accepts:
  `http`, `https`, `file`, `ftp` — not `chrominos:`, `about:`, `data:`.
  A title the page sets after load (script) updates its latest visit, as
  Chrome updates history's title.
* **Kept** in the profile as `History.json` (Chrome: an SQLite database),
  written on each visit; visits older than 90 days are dropped when the
  window starts (Chrome's expiry). Incognito keeps none.
* **`chrominos://history`** in Chrome's layout at 1200×800 (measured from
  Chrome with Journeys left in place, the sign-in promo dismissed): the
  header with "History" and the search pill at x 268; a 256 px side bar
  with "Chrominos history" selected and "Delete browsing data ↗"; the
  "By date" tab with its underline at y 100–104; a card per day
  ("Today - Saturday, December 12, 2026") at x 280–1176 with 36 px rows:
  checkbox, time, icon, title (a link) and domain, ⋮ with "More from this
  site" and "Remove from history". As in Chrome's list each URL shows once
  a day, at its latest visit, and removing it removes all that day's
  visits to it. Selecting rows turns the header into Chrome's selection
  bar ("N selected", Open, Delete); Delete asks "Remove selected items?";
  Open opens them in background tabs. Search matches titles and URLs;
  empty states "Your browsing history appears here" and "No search results
  found". Days are the page's local days (it passes its time zone).
* **Left out**, as Google services: "Tabs from other devices", the sync
  promo, and "By group" (Journeys, which groups by machine learning).
* **Menu**: History opens a submenu with History ⌘Y, as Chrome's does;
  menu and ⌘Y open the page as a singleton page (ADR-0043).
* **Delete browsing data** gets *Browsing history* as its first row,
  counter "None" / "N items" (the entries the page would show for the
  range).

## Consequences
* Gaps: no "Recently closed" tabs in the History submenu (and no ⇧⌘T);
  no site icons (a globe for all; favicons are not kept); the omnibox does
  not suggest from history; no per-visit times inside a day; the file is
  rewritten whole on each visit (fine for months of browsing, not for
  Chrome's scale); cards have no shadow (no `box-shadow` in the engine).
