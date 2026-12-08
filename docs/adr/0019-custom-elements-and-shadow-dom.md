# ADR-0019: Custom elements and shadow DOM

* Status: accepted
* Date: 2026-12-07

## Context
YouTube, like most sites built from web components, defines its UI as
custom elements with shadow trees. Its polyfill bundle
(`webcomponents-sd.js`) stopped on `customElements` being undefined, after
`NodeFilter` (FR-JS-16) and `document.implementation.createHTMLDocument`.
Chrominos had no templates, custom elements, shadow roots, slots or scoped
styles. `attachShadow` existed, but only as a stub, so pages could feature-test it.

Blink keeps shadow roots as `TreeScope`s hanging off their hosts. It
assigns slots and builds the flat tree for style and layout. It runs custom
element reactions from a reaction stack and cascades each tree's styles in
its own scope (CSS Scoping 1, CSS Cascade 5 "context").

## Decision
* **DOM:**
  * A shadow root is an element node with the reserved name `#shadow-root`
    and no parent, the same way fragments are `#document-fragment` nodes.
    `Document` maps hosts to roots and roots to hosts.
  * A `<template>`'s contents live in its own fragment, which the
    `Document` keeps per template.
  * Script-made documents (`createHTMLDocument`) are `#document` element
    nodes with their own `<html>`.
  * `Document` exposes:
    * `assigned_slot`/`assigned_nodes`, named slot assignment (DOM §4.2.2.3);
    * `flat_children`, the flat tree: a host renders its shadow tree, and
      a slot renders its assigned nodes or else its fallback;
    * `shadow_including_descendants`.
* **Parser:**
  * Template contents go into the template's fragment. Inside a template,
    content parses as in body, wherever the template is.
  * `</template>` with `shadowrootmode` attaches a declarative shadow root
    to its parent, except when parsing fragments, as for `innerHTML`.
* **Script:** all in `prelude.js` on a few host operations.
  * `CustomElementRegistry`:
    * `define` checks names and constructors as Chrome does;
    * also `get`, `getName`, `whenDefined`, `upgrade`;
    * customized built-ins (`extends`/`is`).
  * The `HTMLElement` constructor serves `new` and upgrades. An upgrade
    goes through a construction stack: `super()` returns the element being
    upgraded.
  * Reactions:
    * the constructor, then `attributeChangedCallback` for observed
      attributes, then `connectedCallback`;
    * `disconnectedCallback` on removal and on moves;
    * they run when the DOM call that caused them returns. This is
      Chrome's reaction stack collapsed to one level.
  * Elements created by the parser or `innerHTML` upgrade when they are
    defined. Clones and `importNode` upgrade at once; template contents
    never do.
  * Also: `ElementInternals` (custom states, form methods as no-ops),
    `ShadowRoot`, `HTMLSlotElement` (`assignedNodes({flatten})`,
    `assignedElements`), `assignedSlot`, `slotchange` (in a microtask), and
    `getRootNode({composed})`.
  * Constructed `CSSStyleSheet`s (`replace`/`replaceSync`) and
    `adoptedStyleSheets` for documents and shadow roots. Their text goes to
    the style engine and is resent when a sheet changes.
* **Events:**
  * The path enters slots and crosses from a shadow root to its host,
    unless the event isn't composed and started in that tree.
  * `target` is retargeted for each listener (DOM §4.8).
  * A host is "at target" for events from inside it.
  * `composedPath()` hides closed trees the listener isn't in.
* **Selectors:**
  * `:host`, `:host()`, `:host-context()`, `::slotted()` and `:defined`.
  * The adapter gives elements at the top of a shadow tree the host as a
    *featureless* parent, which matches only `:host` forms and `*`, and has
    nothing above it.
* **Cascade:** each tree is a scope.
  * A scope holds the UA rules plus the tree's `<style>`s and adopted
    sheets. Trees with the same sheets share one scope, so stamped
    components index their rules once. Parsed sheets are cached by text.
  * An element gets:
    * its own tree's rules;
    * its shadow tree's `:host` rules, matched against the featureless host;
    * the `::slotted()` rules of its slot's tree.
  * The outer context wins for normal declarations, the inner one for
    `!important`.
  * Style inheritance and box building walk the flat tree.
  * The UA sheet makes `slot` `display: contents`.

## Consequences
* Document stylesheets don't reach into shadow trees, and shadow styles
  don't leak out, as in Chrome.
* Pages built on native web components (Lit, Stencil, Polymer 3 with
  native shadow DOM) can now run and render. The polyfill no longer forces
  ShadyDOM, since `attachShadow` and `getRootNode` exist.
* Limits:
  * `<link rel=stylesheet>` inside shadow trees is not loaded;
  * manual slot assignment (`assign()`) does nothing;
  * `::part()` matches nothing;
  * focus delegation is not implemented;
  * reactions run synchronously after the DOM call, not at the end of the
    outer one, which affects nested reactions.
* Hit testing and `elementFromPoint` return nodes inside shadow trees
  without retargeting.

## Addendum (2026-12-07): polyfills that replace the tree accessors
YouTube forces ShadyDOM (`ShadyDOM = {force: true, noPatch: true}`) even
though native shadow DOM exists. ShadyDOM keeps a *logical* tree of its own
and redefines `childNodes`, `firstChild`, `parentNode` and the like on the
nodes it manages. It copies the native accessors from the prototypes Chrome
defines them on (`Node.prototype`, `Element.prototype`, `HTMLElement.prototype`)
into `__shady_native_*`, and calls those copies to change the real tree.

Two consequences shaped the prelude:
* **Members live on Chrome's interfaces.** A member on the wrong prototype
  is not copied and is missing for ShadyDOM. One such case was
  `Element.prototype.hasAttributes`: without it, Polymer recorded no
  `id`'d nodes and `this.$` was empty. SRS FR-JS-18 lists what moved.
* **Built-ins read the tree through the host, never through a node's own
  properties.** `insert`, `removeChild`, `contains`, `getRootNode`,
  `isConnected`, siblings, the `ParentNode` mixin and event-path building
  use internal helpers (`nParent`, `nKids`, `nType`, `nRoot`). Before this
  change, `appendChild` asked the fragment for `childNodes`. That returned
  ShadyDOM's empty logical list, so inserting a template fragment into a
  ShadyDOM root (`attachShadow({shadyUpgradeFragment})`) moved nothing.
  Chrome's built-ins never consult page-overridable properties either.

The converse also matters: **no member may sit on a more general interface
than Chrome's.** polymer-resin, YouTube's binding sanitizer, decides
whether a property binding on a custom element needs sanitizing by
checking whether the property name exists on a plain
`HTMLUnknownElement`. With `text`, `href`, `src` and `value` reflected on
`HTMLElement` "for simplicity", every `yt-formatted-string` `text`
binding was replaced by resin's placeholder `zClosurez` and rendered
empty. The `components` oracle now compares a plain element's members
with Chrome's.

The same rule holds for attributes. The prelude's built-ins (`hidden`,
reflected attributes, form and slot code) change attributes through
internal helpers (`aGet`, `aSet`, `aRemove`, `aToggle`), and
`Element.prototype.setAttribute` and its siblings are thin wrappers over
them. Polymer and ShadyDOM patch `setAttribute` on elements, so a built-in
that called it ran page code, as Chrome's built-ins never do.

One binding still failed after this: resin lets a falsy value through only
when it is `!== document.all`. That needs `document.all` to exist with its
special falsiness, which is ADR-0020.
