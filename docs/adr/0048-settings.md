# ADR-0048: Settings

* Status: accepted
* Date: 2026-12-12

## Context
Chrome's Settings (`chrome://settings`, ⌘,, menu › Settings) is a page
per section: `/appearance`, `/search`, `/onStartup`, `/downloads`,
`/privacy`, `/reset` and `/help`. Each section is a card of rows with
drop-downs, toggles, radios and dialogs. All of it is kept in the
profile's `Preferences` file. `chrominos://settings` held only Delete
browsing data (ADR-0042). Several things a setting would control did not
exist yet:
* The omnibox could not search: words gave a "Not a URL" page.
* Downloads always went to `~/Downloads`.
* A start always opened the New Tab page.
* ⌘0 always went to 100%.

## Decision
* **`shell/prefs.rs`** keeps `Preferences`. It is JSON, with dotted keys
  as nested objects, written through a temp file and a rename. Keys
  Chrominos does not know are kept. Where Chrome has a key for a setting,
  the key is Chrome's:

  | Setting | Key |
  |---|---|
  | Bookmarks bar: always show | `bookmark_bar.show_on_all_tabs` |
  | Default page zoom | `partition.default_zoom_level.x` (log₁.₂ of the factor) |
  | Search engine | `default_search_provider_data.template_url_data` |
  | On startup: 5 New Tab page, 1 continue, 4 pages | `session.restore_on_startup` |
  | Startup pages | `session.startup_urls` |
  | Download location | `download.default_directory` |
  | Ask where to save each file | `download.prompt_for_download` |

  Two names are ours:
  * "Always hide" is `bookmark_bar.show_on_new_tab_page`. Chrome's key
    for it was not confirmed.
  * The open tabs for "Continue where you left off" are kept in
    `Session.json`. Chrome keeps its own `Sessions` folder, which is
    binary.

  The bar setting moves here from `bookmarks.rs` (ADR-0047). Incognito
  has no file, so its settings start from the defaults.
* **The page** has the sections that control something here:
  * Privacy and security: Delete browsing data, as before.
  * Appearance: Bookmarks bar ("Always show", "Only show on New Tab
    page", "Always hide") and Page zoom (Chrome's 25%–500% list).
  * Search engine: Chrome's choice dialog, with the engines Chrome lists
    on this machine (Google, 百度, Brave, Microsoft Bing, 네이버).
  * On startup: the three radios, with startup pages that can be added,
    removed, or set to the current tabs.
  * Downloads: Location with Change, and "Ask where to save each file
    before downloading".
  * Reset settings, with a confirm dialog.
  * About Chrominos, with the version.

  Sections with nothing behind them are left out of the nav: You and
  Google, Autofill, Performance, AI, Default browser, Languages,
  Accessibility, System and Extensions. `/` shows every section, as
  Chrome's root does. The nav uses `pushState`, so Back steps through
  sections. "Search settings" filters rows across sections ("No search
  results found" when nothing matches). Drop-downs, toggles and radios
  are drawn with plain elements in Chrome's measurements, so the page
  does not depend on the engine's form controls. Messages are
  `settings.get` and `settings.set*` / `reset` / `useCurrentPages` /
  `chooseDownloadDir`. `prefs::webui` now heads the `chrominos.send`
  chain.
* **The settings take effect:**
  * **Search.** The omnibox classifies what is typed, as Chrome's
    `AutocompleteInput` does in its simple cases:
    * URLs, `host.tld`, `host:port` and `localhost` are visited;
    * words, phrases and `?text` are searched with the chosen engine's
      template, terms form-encoded.
  * **Zoom.** The window starts at the default zoom, ⌘0 returns to it,
    and pages at the old default follow a new one.
  * **Startup.** When no URLs are given, the startup choice decides what
    opens. The session list follows every change of the open tabs,
    except New Tab pages.
  * **Downloads.**
    * They go to the chosen folder. `CHROMINOS_DOWNLOAD_DIR` still wins,
      for tests.
    * "Change" opens AppKit's `NSOpenPanel` (`shell/dialogs.rs`). The
      page asks from its own thread, the main thread shows the panel,
      and the page polls `settings.get` for the new folder.
    * With "Ask where" on, every download, navigation or `<a download>`,
      opens `NSSavePanel` on the main thread first, and cancelling drops
      it. Link downloads now come back to the main thread
      (`UserEvent::Download`) for this.
  * **Menu.** Settings, Help › About Chrominos and ⌘, open the page.

## Consequences
* A Chrome profile's `Preferences` keeps meaning the same here for these
  settings, and ours stays readable by Chrome.
* Not yet done:
  * the per-site zoom list and font sizes;
  * search engine management and site search, and engines by country;
  * omnibox suggestions;
  * "Show downloads when they're done", which needs a downloads bubble;
  * the card shadows, because the engine has no `box-shadow`;
  * the remaining sections.
* The native panels are macOS only. Elsewhere the folder cannot be
  changed from the page, and the save panel falls back to the default
  folder.
