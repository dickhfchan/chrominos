# ADR-0012: `Intl` in JavaScript with English data, loaded on first use

* Status: accepted
* Date: 2026-12-06

## Context
QuickJS ships without ECMA-402. Pages call `toLocaleString`,
`Intl.NumberFormat` and `Intl.DateTimeFormat` widely (prices, dates,
relative times), and libraries test for `Intl` before using it; without it
they throw or show raw numbers. Chrome's implementation is ICU with the full
CLDR data set (tens of megabytes). Chrominos verifies against Chrome running
with `--lang=en-US` (ADR-0005), so English output is what the oracle checks.

The options were: bind ICU4C (a large C++ dependency and build), use ICU4X
crates with their data (several megabytes of compiled data and a wide API to
bridge into QuickJS), or write `Intl` in JavaScript with English tables.

## Decision
We will implement `Intl` in JavaScript (`crates/chrominos-js/src/intl.js`)
with CLDR English data as Chrome 158 shows it: every format is checked by
`tests/intl.rs` against outputs recorded from Chrome
(`scripts/js-oracle.py intl`). Other locales resolve to `en-US`, as Chrome does
for a locale it has no data for, and `supportedLocalesOf` reports only
English.

Time-zone offsets, DST flags and canonical names come from the system tz
database through host operations backed by `jiff` (pure Rust, no data
bundled); zone display names come from a metazone table in `intl.js`. ICU's
legacy canonical ids (`Asia/Calcutta`, `Europe/Kiev`) are mapped explicitly.

`intl.js` is about 90 kB and costs ~6 ms to evaluate, which would add 70% to
the boot of every script context (frames, workers). A stub (`intl-stub.js`)
installs non-enumerable accessors for `Intl` and the locale-sensitive
methods; the first access evaluates `intl.js`, which replaces them with plain
properties. A page's own assignment to one of them before that is kept.

## Consequences
* Numbers, dates, lists, plurals and segmentation format as in Chrome for
  English; the oracle test catches drift when Chrome or CLDR changes.
* Non-English locales format in English. Adding a locale means adding its
  tables and recording its cases; ICU4X remains an option if many are needed.
* The collator is a simplified UCA, adequate for English sorting but not
  for every script.
* Zones whose rules changed recently can differ from Chrome, whose tzdb is
  bundled and may be newer or older than the system's.
* `Object.getOwnPropertyDescriptor(window, 'Intl')` shows an accessor until
  first use, unlike Chrome's data property.
