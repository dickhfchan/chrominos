# ADR-0051: Name window and window-modal prompts

* Status: accepted
* Date: 2026-12-12

## Context
Chrome's ⋮ › More tools › Name window… asks "Name this window" in a
window-modal dialog with one field, Cancel and OK. A non-empty name is
the browser's `user_title`. It replaces the tab's title as the window's
title (what the Window menu, Mission Control and ⌘` show). A blank name
restores the tab's title.

## Decision
* `chrominos_ui::Prompt` is a one-field window-modal dialog. It has a
  title, a field and Cancel / OK, centred and hanging from the toolbar
  over a dimmed window, like "Bookmark all tabs" (ADR-0046). It takes
  every click and key while open:
  * Enter is OK and Esc is Cancel;
  * ⌘A selects the field and ⌘V pastes one line.
  * `PromptKind` says what OK does; "Name this window" is the first.
* The shell keeps the name for the window (`App.window_name`). The
  window title is `"<name> - Chrominos"`, else `"<tab title> -
  Chrominos"`. The field opens with the current name, selected.
* Modal dialogs take keys first in `App::key`, before any shortcut.

## Consequences
* The name is not kept across restarts. Chrome keeps it with the
  session.
* Chrome's dialog could not be captured to measure against, so its
  measures follow Chrome's dialog metrics (448 px, 24 px padding).
