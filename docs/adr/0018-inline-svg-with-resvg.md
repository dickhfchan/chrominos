# ADR-0018: Inline SVG as a replaced box rendered by resvg

* Status: accepted
* Date: 2026-12-07

## Context
Pages draw their icons with inline `<svg>`: Google's results page has
dozens, such as `<svg viewBox="0 -960 960 960" width="24" height="24"><path
d="…"/></svg>` coloured by `fill: currentColor`. Chrominos parsed SVG as
unknown HTML elements: `viewBox` was lower-cased, `<path/>` didn't close, and
nothing was drawn (SRS FR-LAYOUT-15).

Blink lays out SVG with its own tree (`LayoutSVGRoot` and descendants) and
paints paths, gradients, clipping, masks, markers, patterns, filters and
text. Writing that from scratch is a large project. `resvg` is a
maintained Rust SVG renderer, tested against the resvg test suite, and it
rasterises with tiny-skia, the library Chrominos already paints with
(ADR-0002). Its 0.50 release depends on the same tiny-skia version, 0.12.

## Decision
* **Parsing:** the tree builder implements SVG foreign content
  (HTML §13.2.6.5) for what pages use. Inside `<svg>`:
  * tag and attribute names get the spec's case adjustments;
  * self-closing tags close;
  * end tags close the matching SVG element;
  * the breakout HTML tags return to HTML;
  * `<foreignObject>` holds HTML.

  The DOM keeps foreign names' case (`Document::create_foreign_element`)
  and has no namespaces. An element counts as SVG through its nearest
  `svg`/`foreignObject` ancestor.
* **Style:** `fill`, `stroke` and `stroke-width` are inherited CSS
  properties. `currentcolor` stays in the computed value and resolves
  against the element's `color` when used. SVG presentation attributes and
  the outer `<svg>`'s `width`/`height` are presentational hints.
* **Layout:** an outer `<svg>` is a replaced box. Its natural size comes
  from `width`/`height`, or from one of them and the `viewBox` ratio.
  With only a `viewBox`, it has a ratio and no natural size, so `auto`
  fills the containing block's width, as Blink does. Its children get no
  boxes.
* **Rendering:** after layout the engine writes each outer `<svg>`
  subtree out as a standalone SVG document (`chrominos-engine/src/svg.rs`):
  * the viewport is the content box;
  * each element's computed `fill`, `stroke`, `stroke-width` and `color`
    go into its `style`;
  * `display: none` subtrees are left out;
  * elements referenced from outside the subtree (`<use href="#icon">`
    sprites, `url(#gradient)`) are copied into a `<defs>`. They keep only
    their own attributes, so they inherit from the `<use>`.

  `chrominos_gfx::Bitmap::from_svg` renders the document with resvg at
  the content box's pixel size. Paint draws the bitmap like an image, into
  the pixel-snapped content box, as Blink does for replaced content.
  Unchanged documents keep their bitmap.

resvg is used without its default features: no system fonts, no text, no
raster images inside SVG.

## Consequences
* Icons, shapes, paths, gradients, transforms, opacity, clip paths, masks
  and `<use>` render as browsers render them. The comparison page
  `103-inline-svg` matches Chrome exactly.
* Only `fill`, `stroke` and `stroke-width` follow the CSS cascade. Other
  SVG properties set by author CSS (`stroke-linecap`, `opacity` on SVG
  children, `stop-color`) reach resvg only as attributes or as `<style>`
  inside the SVG.
* Text in SVG and `<image>` inside SVG aren't drawn. Enabling resvg's
  `text` feature would need the engine's fonts passed to it.
* Bitmaps are rendered at 1 CSS px per pixel, so HiDPI windows scale them
  up. Script changes to SVG attributes re-render on the next layout.
* Hit testing treats the `<svg>` as one box. Events target the `<svg>`
  element, not the shape under the pointer.
* Replacing resvg with a native SVG layout tree later means changing
  only the engine's `svg.rs` and the `from_svg` entry point.
