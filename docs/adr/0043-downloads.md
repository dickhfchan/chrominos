# ADR-0043: Downloads

* Status: accepted
* Date: 2026-12-12

## Context
Until now a navigation to something the engine cannot show (a zip, a PDF
sent as an attachment, `application/octet-stream`) failed with an error
page. Chrome downloads it instead, keeps a list of downloads, and shows it
at `chrome://downloads` (menu: Downloads, ⌥⌘L), with a toolbar button
while and after files download. Chrome is the oracle for which responses
are downloads, what the files are called, and how the page looks.

## Decision
* **Decided at the response's headers**, as Chrome's
  `MimeSniffingThrottle`/`DownloadManager` do: a top-level navigation's
  response is a download when it is `2xx` and either has
  `Content-Disposition: attachment` or a type Chrome does not show (not
  HTML, text other than CSV/calendar/vCard, images, audio, video, PDF,
  JSON, JavaScript, XML, `+xml`/`+json`; an empty type is sniffed and
  shown). `chrominos-net` hands the response over **with its body still
  unread** (`download::divert`): the navigation fails with
  `NetError::Download(id)` and the shell takes the open response
  (`download::take(id)`) and streams it to disk. Frames never download.
* **The tab commits nothing**: it stays on the page it showed, and the
  history entry the navigation added is dropped (`Browser::abandon`).
  (Chrome also keeps forward history, which Chrominos truncated when the
  navigation started.)
* **`<a download>`** (HTML §4.6.5): a click on such a link, by the user or
  by script (`a.click()`), downloads the link whatever its type, named by
  the attribute when it has a value; as in Chrome, the attribute counts
  only for links to the page's own origin, `data:` and `blob:` URLs, and a
  link elsewhere navigates (`PageAction::Download`,
  `Navigation::Download`). The request is the navigation's, with its
  cookies and headers (`download::start`).
* **File names as Chrome's `net::GenerateFileName`**: the
  `Content-Disposition` name (`filename*` before `filename`), else the
  URL's last segment percent-decoded, else `download`; only the last part
  of a path; control characters and `: * ? " < > |` become `_`, as does
  a leading dot; a name without an extension gets its type's. Saved in
  `~/Downloads` (`CHROMINOS_DOWNLOAD_DIR` for tests) as
  `<name>.crdownload` and renamed when complete; a name in use, or being
  downloaded, is numbered `name (1).ext`, `name (2).ext`, ….
* **The download manager** (`chrominos-shell/src/downloads.rs`): a thread
  per download writes the body as it arrives, keeps received bytes and a
  rate (bytes over the last second), and can be cancelled. The list is
  kept in the profile as `Downloads.json` (Chrome keeps it in its History
  database), written when a download starts, ends or is removed — not on
  every chunk — and not at all in Incognito. A download still running when
  the browser quits is listed as failed next time.
* **`chrominos://downloads`**, laid out from Chrome's `chrome://downloads`
  at 1200×800: header with "Download History", the search pill and
  "Clear all"; a 680 px column; day headings ("Today", "Yesterday",
  dates); a card per download, newest first, with the name as a link
  (opens the file), and Copy link, Show in folder and Remove; while
  downloading, Chrome's status line ("98.4 KB/s - 250 KB of 1,000 KB,
  8 secs left"), a progress bar and a ⋮ menu with Cancel. The page asks
  `chrominos.send('downloads.list')` every half second. The shell answers
  `downloads.*` itself: `chrominos-js`'s `webui::set_handler` lets the
  browser answer messages before the built-in ones.
* **Toolbar button**: once something was downloaded in the window, a
  download button before the profile button; while downloads run its ring
  fills with the share received. A click opens `chrominos://downloads`
  (Chrome opens its download bubble). Menu Downloads and ⌥⌘L open the page
  as Chrome opens a singleton page (that page's tab, else an NTP, else a
  new tab).
* **Delete browsing data** gets Chrome's *Download history* row (counter
  "None" / "N items"): it forgets downloads started in the range, not
  their files, and not ones still running.

## Consequences
* Gaps: no download bubble, pause or resume, no "Keep/Discard" for
  dangerous files or Safe Browsing checks, no drag of a file out of the
  page; `blob:` URLs are not fetched yet; a server's `Content-Length` is
  trusted for progress; the downloads page's cards have no shadow because
  the engine does not paint `box-shadow` yet.
