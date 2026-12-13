# ADR-0046: Bookmarks

* Status: accepted
* Date: 2026-12-12

## Context
Chrome bookmarks a page with the star in the omnibox or ⌘D. The star
fills blue and a bubble opens under it: "Bookmark added", the name
(selected), a Folder drop-down, and Remove and Done. If the page is
already bookmarked, the star or ⌘D shows "Edit bookmark" instead. The
menu's "Bookmarks and lists ›" submenu holds Bookmark this tab…, Bookmark
all tabs…, Show bookmarks bar, Bookmark manager and Import. The Bookmark
manager (`chrome://bookmarks`, ⌥⌘B) is a WebUI page with the folder tree
on the left, the folder's items in a card, search, and ⋮ menus. Chrome
keeps all of this in the profile's `Bookmarks` file, as JSON. Chrominos
had only a star that did nothing.

## Decision
* **Store** (`shell/bookmarks.rs`). Chrome's `BookmarkModel` tree has
  three roots: Bookmarks bar (id 1), Other bookmarks (2) and Mobile
  bookmarks (3). It is saved to the profile as `Bookmarks` in Chrome's
  own format: string ids, GUIDs, and times in microseconds since 1601
  under `roots.bookmark_bar` / `other` / `synced`. A Chrome profile's
  file therefore reads as-is. Writes go through a temp file and a
  rename. Incognito has no file, so its bookmarks live only for the
  session. Every change sends `UserEvent::Bookmarks` so the star
  updates.
* **Star and ⌘D.** The star is filled with the accent colour when the
  active tab's URL is bookmarked. The match is on the exact URL, so a
  page that redirected elsewhere shows an empty star, as in Chrome.
  Pressing it adds the page to the end of the Bookmarks bar and opens the
  bubble (`ui/src/bookmark.rs`). Pressing it on a bookmarked page opens
  the bubble on the existing bookmark. Typing edits the name. The
  drop-down lists every folder, indented by depth. Done, Enter, Esc, a
  click outside or the star keep the name and folder; Remove deletes the
  bookmark. The bookmark stays where it is when its folder is unchanged.
* **Manager** (`chrominos://bookmarks`, ⌥⌘B, menu › Bookmark manager).
  The page is laid out from Chrome's at 1200×800. It talks to the store
  through the `chrominos.send` chain (ADR-0042) with these messages:
  `bookmarks.tree`, `search`, `add`, `addFolder`, `edit`, `remove`,
  `move`, `sortByName`, `openInNewTab` and `copyUrl`. It offers the
  folder tree (collapsed at first, with roots titled "Bookmarks Bar" /
  "Other Bookmarks"), the item list (double-click opens), the ⋮ item
  menus (Edit / Rename, Copy URL, Delete, Open in new tab / Open all),
  the organize menu (Sort by name, Add new bookmark, Add new folder),
  search over names and URLs, and Delete on the selection.
* **Bookmark all tabs** (⇧⌘D, the menu's Bookmark all tabs…). This is
  Chrome's `BookmarkEditorView` for a new folder: a window-modal dialog
  hanging from the toolbar, centred, over a dimmed window. It has:
  * Name, prefilled "New folder" and selected;
  * the folder tree, with the Bookmarks bar chosen;
  * New folder, Cancel and Save.

  New folder adds "New folder" inside the chosen folder and chooses it;
  it is made only on Save. Save (or Enter) makes the folder in the
  chosen one, with a bookmark for each tab in tab order
  (`bookmarks::add_all`); Cancel or Esc makes nothing. Save is disabled
  while the name is blank. The dialog's measures follow Chrome's
  dialogs (448 px wide, 24 px padding, pill buttons). Chrome's dialog
  could not be driven here, so they are not measured against it.

## Consequences
* Bookmarks are interchangeable with Chrome's: copying `Bookmarks`
  between profiles works both ways. Chrome rewrites the `checksum` we
  leave empty.
* Not yet done:
  * Show bookmarks bar (⇧⌘B): done in
    [ADR-0047](0047-bookmarks-bar.md).
  * Import (greyed).
  * Renaming a folder made with New folder in place (Chrome starts
    editing it); folding the dialog's tree; tab groups as subfolders.
  * Drag and drop in the manager.
  * The Reading list.
  * Favicons in the manager. Items show the generic globe, as Chrome
    does before it has fetched them.
