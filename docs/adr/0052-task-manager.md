# ADR-0052: Task manager

* Status: accepted
* Date: 2026-12-12

## Context
Chrome's ⋮ › More tools › Task manager opens a window of its own. It
lists Chrome's tasks with Memory footprint, CPU, Network and Process
ID. Tasks sharing a process show the process's values once.
* End process stops the selected task. A tab whose renderer is killed
  shows "Aw, Snap!" with `RESULT_CODE_KILLED` and a Reload button.
* The browser process can't be ended.
* Double-clicking a tab's row shows that tab.

Chrominos is shaped differently:
* a window's tabs are threads of one process (`page-N`, ADR-0037);
* each window (⋮ › New window) is a process.

## Decision
* **Window.** A second winit window in the same event loop
  (`task_manager.rs`), drawn on the CPU into its own softbuffer surface.
  The table is `chrominos_ui::TaskManagerView`: columns Task, Memory
  footprint, CPU, Network and Process ID, with process groups shaded
  alternately, the selection, and End process. Values read as Chrome's:
  memory in whole kilobytes ("172,192K"), CPU to one decimal place.
* **Tasks.**
  * "Browser": this process. Memory footprint is
    `rusage_info_v2.ri_phys_footprint`, which is what Chrome shows on
    macOS. CPU is the process's less its tabs'.
  * "Tab: <title>": each tab, with its page thread's CPU, found by
    thread name through `proc_pidinfo(PROC_PIDTHREADINFO)`. Its memory
    is the process's, shown on the group's first row, as Chrome shows a
    shared process.
  * "Browser: other window": every other process running the same
    executable (`proc_listallpids` and `proc_pidpath`), with its
    footprint and CPU.
* **Sampling.** Once a second, driven by a thread that wakes the event
  loop (`UserEvent::TaskManagerTick`) while the window is open. CPU is
  the CPU time used since the last sample over the time passed, as a
  percentage of one core.
* **End process.**
  * On a tab: the page (and its thread) is dropped, and Chrome's "Aw,
    Snap!" page (`RESULT_CODE_KILLED`, Reload) shows at the same URL
    and title.
  * On another window: SIGTERM to its process.
  * Disabled for the Browser row.
* **Double click** on a tab's row selects that tab and brings its window
  forward.
* `chrominos screenshot-ui URL --task-manager` samples twice, a second
  apart, and writes the table.

## Consequences
* Network is not measured yet. It shows "–" where Chrome shows a rate.
* Not yet done:
  * per-tab memory (the tabs share the process's heap);
  * other windows' tabs;
  * sorting by column;
  * the column chooser (right click);
  * Chrome's GPU and utility processes (Chrominos has none).
* The window is the classic table. Chrome's 2025 redesign (sections and
  a search box) is not modelled.
