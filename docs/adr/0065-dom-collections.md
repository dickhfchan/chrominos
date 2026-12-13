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
* **Selection state** (revised the same day, below): options now have a
  selectedness of their own, kept on the `Document`.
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

## Addendum (2026-12-13): option selectedness apart from `selected`
* **The model.** `Document` keeps, for options whose state differs from
  their attribute's, a (selected, dirty) pair, as Chrome does.
  * The option script selects becomes dirty. Options it deselects do not.
  * The `selected` attribute moves an option that is not dirty: the host's
    `setAttr` and `removeAttr` call `option_attribute_changed`. In a single
    select, selecting it deselects the rest.
  * `Document::selected_options` applies the selectedness-setting rule: the
    last selected option of a single select, else a drop-down's first
    enabled option, unless script left the select with none.
  * Deselecting a drop-down's only selected option re-selects the first,
    as in Chrome.
  * `form.reset()` fires `reset` and forgets script's choices in its
    selects.
* **Readers.** Layout's drop-down label, form submission (all selected
  options of a multiple select), CSS `:checked`, the prelude's validity
  and `FormData`, and the script API all read this state. The style
  fingerprint includes the pair, so restyling follows it.
* **`defaultSelected`** is the attribute, and serialisation no longer
  changes when script selects an option.
* **Tests.** 9 more cases recorded from Chrome (69 in `tests/formtables`),
  plus `a_select_submits_the_option_script_selected` in the engine.
* **Not done.** `:has()` is not supported by the selector engine (nor
  `:lang`, `:dir` or `:nth-of-type`), so the suite checks `:checked`
  without it. Inputs' `checked` and `value` are still their attributes,
  and `reset()` does not restore them.
