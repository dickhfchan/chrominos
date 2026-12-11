# ADR-0038: CSS animations on the page thread

* Status: accepted
* Date: 2026-12-11

## Context
`@keyframes` rules were dropped by the stylesheet parser and the
`animation-*` properties were unknown, so nothing animated: YouTube's
loading spinner (four `rotate` keyframe animations) stood still, as did
fades and other loading indicators.

Chrome's animation model (`blink/core/animation`) keeps, per element, the
animations its computed `animation-name` list names. A style pass starts
new names, keeps the start time of names that stay, and cancels the rest
(CSS Animations 1 §3.1). Each frame it samples every animation's keyframe
effect and applies the values on top of the element's computed style.
Animations of `transform` and `opacity` alone run on the compositor
thread.

## Decision
* **Parsing** (`chrominos-css`): `CssRule::Keyframes` holds the name and
  the keyframe blocks (offsets 0–1, non-`!important` declarations).
  `Stylesheet::keyframes` lists them as `font_faces` does, through
  `@media`. The eight longhands parse into lists; the `animation`
  shorthand assigns each keyword to the first longhand that takes it, and
  a name is what is left.
* **Computed style** (`chrominos-style`): eight non-inherited list
  fields. `keyframe_style(base, parent, declarations, …)` applies a
  keyframe's declarations to an element's computed style, with the same
  `apply`, `var()` resolution and `inherit`/`initial` handling as the
  cascade, so keyframe values are computed exactly as the property would
  be.
* **Running** (`chrominos-engine::animations`): after each style pass
  `Animations::sync` walks the layout's fragments for elements with
  animation names, keeps the start of the names that stay, and computes
  each animation's keyframes per animated property (the element's own
  value fills a missing 0% or 100%). `apply(now)` samples each animation
  (delay, iteration count, direction, fill mode, play state, the
  keyframe's easing) and writes `transform` and `opacity` into the
  fragments' styles (copy-on-write `Arc`); elements whose animations end
  get their own values back. `Page::script_wake` includes the next
  animation frame, so the page thread (ADR-0037) wakes every 16 ms while
  one runs, and `poll_scripts` ticks, repaints and commits.

Only `transform` and `opacity` are animated: they are what loading
indicators, spinners and fades use, they need no new layout (paint reads
them from the fragment's style), and they are what Chrome runs on its
compositor. They run on the page thread here, not the compositor thread:
a long page task delays a frame of the spinner, as it would in Chrome for
an animation of any other property.

## Consequences
* YouTube's spinner, sampled at six moments with its own CSS, matches
  Chrome to 0.08% of pixels; the `123-css-animations` test page (easing,
  steps, direction, fill, delays, padded transform lists) to 0.01%.
* A running animation repaints the whole display list every frame.
  Cheap for a spinner over a mostly static page; a page with a big
  display list pays for it. Moving `transform`/`opacity` animations to
  the compositor thread (ADR-0036) as their own layers is the next step
  if it shows.
* Not yet: other animated properties (would need layout per frame for
  geometry), `animationstart`/`animationiteration`/`animationend` events,
  animated values in `getComputedStyle`, `Element.getAnimations()` and the
  Web Animations API, animations on pseudo-elements.
