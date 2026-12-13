# ADR-0065: DOM collections (NodeList, HTMLCollection)

* Status: accepted
* Date: 2026-12-13

## Context
Chrominos returned plain arrays from these members: `childNodes`,
`children`, `querySelectorAll`, `getElementsByTagName`,
`getElementsByClassName`, `document.forms`/`images`/`links`/…,
`form.elements`, and mutation records' node lists. The arrays had an
`item` (and sometimes a `namedItem`) attached. This was wrong in several
ways:
* **No interfaces.** There were no `NodeList` or `HTMLCollection`
  globals, so `instanceof` checks failed.
* **Nothing was live.** Code that holds `el.children` while adding or
  removing elements saw a stale list.
* **New objects every time.** Each access built a new array
  (`el.children !== el.children`).
* **Array behaviour leaked.** Arrays expose `map`, `filter` and
  `Array.isArray`, and pages that tell these lists from arrays took the
  wrong branch.
* **Quadratic loops.** A loop reading `el.children.length` and
  `el.children[i]` rebuilt the array on every read. A 2,000-element test
  loop ran into the 2 s per-script budget.

## Decision
* **The interfaces.** `NodeList`, `HTMLCollection`,
  `HTMLFormControlsCollection` and `RadioNodeList` are real interfaces,
  with Chrome's prototype members and tags. `NodeList`'s `forEach`,
  `entries`, `keys`, `values` and `@@iterator` are `Array.prototype`'s
  own functions, as Web IDL makes them.
* **One Proxy per collection** implements Web IDL's legacy platform
  object:
  * **Indexed properties:** read-only, enumerable. Writes are rejected,
    which throws in strict code.
  * **Named properties** (HTMLCollection): ids, then the names of HTML
    elements. They are unenumerable, and hidden by anything on the
    prototype chain.
  * The other traps follow Web IDL: `ownKeys`, `defineProperty`,
    `deleteProperty`.
* **Liveness without rebuilding on every read.** A live collection caches
  its members and recomputes them only when one of these changes:
  * the prelude's DOM change counter (`layoutGeneration`, which every
    script mutation bumps);
  * `collectionEpoch`, which moves on after each microtask checkpoint, so
    that changes the embedder makes between tasks are seen.

  A loop that only reads costs one host call per pass, not one per index.
* **Identity.** Collections are cached per node and key: `childNodes`,
  `children`, each tag or class string, `form.elements`, `labels`, and
  the document's lists. The same object comes back while it lives, as in
  Chrome. `querySelectorAll` returns a new static NodeList each time.
* **Form controls.**
  * `form.elements` lists the listed elements whose form owner is the
    form: descendants without `form=`, and elements elsewhere with
    `form=` the form's id. Image buttons are excluded.
  * A name shared by several controls gives a `RadioNodeList`, cached
    per name, whose `value` reads and checks radio buttons.
* **Fixed along the way** (the cases needed them):
  * `labels` on labelable elements;
  * `label.htmlFor`;
  * `checked = true` unchecking the rest of a radio group;
  * SVG elements' `namespaceURI`;
  * `getElementsByTagName('')` returning an empty collection instead of
    throwing.
* **Internal code is unaffected.** The prelude's own code keeps using
  arrays (`list(…)`, `nKids`). The six places that called array methods
  on these getters now read the host's child list directly.

## Consequences
* 78 cases recorded from Chrome 159 match (`tests/collections`), under
  V8 and QuickJS. All 52 comparison pages stay within their budgets.
* The form and table collections followed (FR-JS-27, below).
* Each index read goes through a Proxy trap, roughly 100 ns. That is
  slower than an array read, but far cheaper than the rebuild it
  replaces.

## Addendum (2026-12-13): selects, tables, fieldsets, datalists, maps
* **`select.options`.** An `HTMLOptionsCollection`: an `HTMLCollection`
  with a settable `length`, an indexed setter (`options[i] = opt` / `null`),
  `add`, `remove` and `selectedIndex`. Its named properties are
  enumerable, because it lacks `[LegacyUnenumerableNamedProperties]`;
  `form.elements` gets the same treatment.
* **Indexing a select.** A select indexes like its options (`select[0]`,
  `select[0] = opt`). So `wrap` hands out select elements as Proxies over
  the element. `nid` looks through them, since `#id` is the only private
  field in the prelude.
* **Selection state.**
  * An option's selectedness stays its `selected` attribute, which is what
    layout (`control.rs`) and form submission read. Chrome keeps a
    separate "dirty" selectedness. So `defaultSelected` and serialisation
    differ from Chrome after script selects an option. The suite avoids
    those cases.
  * Setting `selectedIndex = -1`, or a `value` no option has, leaves a
    single select with nothing selected, as in Chrome. This is a per-select
    mark that the next selection clears.
* **`add` and the setters follow Chrome, not the spec's wording:**
  * an element `before` must be a child of the select (otherwise
    `NotFoundError`);
  * a numeric `before` inserts into that option's parent;
  * replacing an option inserts the new one before the next option, so
    replacing inside an optgroup throws.
* **Tables.**
  * `rows` lists rows in this order: thead rows, then the table's own rows
    and tbody rows, then tfoot rows.
  * `insertRow` and `deleteRow` on tables and sections,
    `insertCell` and `deleteCell`, `create*`/`delete*`, and the `caption` /
    `tHead` / `tFoot` setters all use Chrome's exception messages.
* **Fieldsets, datalists, maps.** `fieldset.elements` (listed
  descendants, image buttons included), `datalist.options` and
  `map.areas` are live, cached HTMLCollections.
* **Tests.** 60 cases recorded from Chrome 159 (`tests/formtables`) match,
  under V8 and QuickJS.
