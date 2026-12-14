# ADR-0049: Print

* Status: accepted
* Date: 2026-12-12

## Context
Chrome prints through its print preview (⌘P, ⋮ › Print…, `window.print()`).
The preview is the WebUI page `chrome://print`, shown over the tab:
* On the left, the pages as they will print.
* On the right: Destination ("Save as PDF" or a printer), Pages (All or
  Custom), Layout, and More settings (Paper size, Margins, Scale,
  Headers and footers).
* Cancel and Save (or Print).

Headless Chrome serves the same printing as `Page.printToPDF`.

Chrominos had none of this:
* `@media print` was parsed but never matched.
* The engine could only lay a document out for its window.
* Nothing could write a PDF.

## Decision
* **Print media.** `MediaEnvironment.print` makes `print` match and
  `screen` fail. `Page::print_layout(width, height)` does the following:
  * lays the document out with it, at the printable size;
  * returns a `PrintLayout`: the display list, the height, the title and
    URL, and the spans pagination needs;
  * lays the document out for the screen again.

  The style and layout caches are dropped on the way in and on the way
  out.
* **Economy painting.** Chrome prints without "Background graphics" by
  default (`print-color-adjust: economy`), and Chrominos paints the same
  way while printing. `chrominos_paint::set_print_economy` is a
  thread-local on the page's thread, set around the print repaint:
  * Background colours paint white.
  * Background images are not painted.
  * Text is passed through Blink's `TextColorForWhiteBackground`: a
    colour within 255 of white is darkened, white to #ababab.
* **Pagination** (`shell/print.rs`, `breaks`). Pages are cut as Chrome
  cuts them:
  * **Between lines.** Each text fragment's line box (its line-height
    around the baseline, half-leading on each side) and each replaced
    element is unbreakable. Anything taller than a page is cut.
  * **Orphans and widows.** Each block's lines form a paragraph that
    keeps 2 lines on each side of a break, the initial value of
    `orphans` and `widows`. When both can't hold, orphans win: Chrome
    breaks a three-line paragraph two and one.
  * **Truncated margins.** The next page starts at the first box or line
    after the break; the margin between is dropped (CSS Fragmentation 3
    §5.2).
* **Geometry.** Paper sizes are those of Chrome's PDF destination: A3,
  A4, A5, Legal, Letter and Tabloid. The default is the system's paper
  (`NSPrintInfo`), else A4.
  * **Dialog margins.** "Default" is 1 cm in whole dots at 300 dpi
    (118 dots, `PrintSettings::SetPrinterPrintableArea`); "None" is 0.
  * **`Page.printToPDF`.** As Chrome does, inches become whole points:
    the paper is rounded up and the margins down. Measured with
    `@media print and (min-width)`: A4 is 596 pt wide, and 0.3 in
    margins on 8 in paper leave 534 pt.
  * **Headers and footers.** 8 pt serif, 32 px in from the sides. The
    date ("12/12/26, 4:44 PM") and the title sit on a baseline 30 px
    down, the title centred 60 px right of the middle. The URL and
    "n/N" sit 23 px up from the bottom.
* **PDF.** One RGB image per page at 192 dpi, Flate-compressed with the
  workspace's `miniz_oxide`, and the title in `/Info`.
* **The dialog.** `chrominos://print` is laid out as Chrome's: a #dadce0
  preview area and a 384 px sidebar, with rows at Chrome's y positions.
  * **Opening.** `Browser::print` takes the tab's page aside
    (`Tab.printing`) and shows the preview page in its place. The tab's
    URL and title stay the document's, as in Chrome.
  * **Talking to the document.** The preview's `chrominos.send('print.*')`
    reaches the document's thread through a `PageHandle`, a cloneable job
    sender. `print::begin` records it before the preview loads, because
    the preview's script asks for pages at once.
  * **Closing.** Cancel, Esc or a navigation puts the page back as it
    was, scroll included.
  * **Save** shows the system save panel, named after the title, in the
    download folder.
  * **Print** sends the PDF to a CUPS printer (`lpstat -e`, `lp -d`).
* **Entry points.** ⌘P, ⋮ › Print…, and `window.print()`
  (`Navigation::Print` → `PageAction::Print`), plus `Page.printToPDF`
  over DevTools (`Backend::print_to_pdf`).

## Consequences
* PDFs carry pictures of pages: text can't be selected or searched, and
  links aren't live. A vector backend for the display list would fix
  this.
* Not yet supported:
  * the "Background graphics" option and `print-color-adjust: exact`;
  * `@page` rules (size, margins);
  * forced breaks and `break-inside: avoid`;
  * `orphans` and `widows` other than 2;
  * repeated table headers;
  * printing iframes;
  * `print()` during load or from a frame;
  * pages per sheet, two-sided printing and colour options.
* The preview draws every page at 1.25× as a PNG data URL, which is slow
  for very long documents.
* The native save panel is macOS only.
