# ADR-0042: The browser's own pages (WebUI) and Delete browsing data

* Status: accepted
* Date: 2026-12-12

## Context
Most of the app menu's remaining commands (Delete browsing data, History,
Downloads, Bookmarks, Settings) open pages in Chrome, not native windows:
`chrome://settings`, `chrome://history`, … are web pages (WebUI) that
reach the browser through `chrome.send`, which only `chrome://` documents
get. Chrome is the oracle for how they look and behave.

## Decision
* **`chrominos://` pages.** The browser serves its own pages from HTML in
  the binary (`crates/chrominos-shell/src/webui/`), rendered by
  Chrominos's own engine like any page: `chrominos://settings/…` now,
  alongside `chrominos://newtab/`. An unknown host is an
  `ERR_INVALID_URL` error page.
* **`chrominos.send(name, args)`**, Chrominos's `chrome.send`: a
  synchronous call answered by `chrominos-js`'s `webui` module (JSON in and
  out; `null` for an unknown message). The script context gets the
  `chrominos` global only when the browser created the document from a
  `chrominos:` URL, and only in a top-level document; the decision is made
  when the context is created, so a web page changing its URL
  (`history.replaceState`) cannot gain it. Web pages cannot navigate to
  `chrominos://` (refused as Chrome refuses `chrome://`: "Not allowed to
  load local resource"); frames cannot load it (the network layer has no
  such scheme).
* **Delete browsing data** (menu, ⇧⌘⌫) opens
  `chrominos://settings/clearBrowserData` as Chrome opens Settings pages
  (`ShowSingletonTabOverwritingNTP`: the Settings tab if open, else the
  active tab if it is the New Tab page, else a new tab): the Privacy and
  security page with Chrome's dialog over it, laid out from Chrome's at
  1200×800 (512 px dialog at y 90, 30 px time chips, 52 px rows, 36 px
  pill buttons, 60 % black backdrop). Time ranges as Chrome's: Last 15
  min, Last hour (the default), Last 24 hours, Last 7 days, and under More
  Last 4 weeks and All time. Rows for what Chrominos keeps:
  * *Cookies and other site data*: cookies **created** in the range
    (Chrome's rule), and the `localStorage` of origins **changed** in it.
    Cookies now record their creation time (kept on replacement, RFC 6265
    §5.3), stored in the cookie file's format 2 (format 1 still reads, its
    cookies counted as old); each origin's `localStorage` records when it
    last changed. Counter: "None" or "From N sites" (sites as the last two
    labels of the host, without the public suffix list).
  * *Cached images and files*: cached files (responses and compiled
    scripts) **written** in the range, and the memory cache whole (it keeps
    no times). Counter: the bytes in the range ("Less than 1 MB", "N MB").
  * *Download history* (added with downloads, ADR-0043): downloads
    started in the range are forgotten, their files kept. Counter: "None"
    or "N items".
  * *Browsing history* (added with history, ADR-0044), first as in
    Chrome: visits in the range. Counter: "None" or "N items".
  Rows Chrome has for data Chrominos does not keep yet (passwords, autofill, site settings) are left out until those exist; "Manage other Google data" is Google's and left out.

## Consequences
* History, Downloads, Bookmarks and Settings follow as `chrominos://`
  pages with their own `chrominos.send` messages (ADR-0043, -0044, -0046,
  -0048).
* Gaps: pages already open keep their copy of `localStorage` until they
  load again (Chrome clears live pages too); the Settings page's other
  sections and search are not there yet (Settings in the menu stays
  greyed); counters are exact where Chrome sometimes says "Less than";
  the `<dialog>` is a styled `div`.
