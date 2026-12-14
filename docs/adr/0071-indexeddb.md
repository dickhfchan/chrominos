# ADR-0071: IndexedDB as an ordered host store under a prelude API

* Status: accepted
* Date: 2026-12-13

## Context
Pages expect `indexedDB` (IndexedDB 3) wherever Chrome has it: in windows
and in workers. Chrominos had none, and Facebook's home page logged
`ReferenceError: indexedDB is not defined` from its view-state snapshots and
Messenger's search history, besides the libraries (Firebase, Workbox,
localForage, Dexie) that sites build their offline data on. ADR-0014 listed
IndexedDB among the large missing APIs.

IndexedDB is an ordered key-value store with transactions: object stores
keyed by keys of five types (number, date, string, binary, array) in a
fixed order, indexes over key paths into the stored values (unique,
multiEntry), cursors in both directions, requests answered asynchronously,
transactions that commit by themselves once idle and abort on errors with
everything they wrote undone, versions upgraded in a transaction of their
own while other connections are told to close.

## Decision
We will split IndexedDB in two:

* **A host store per origin** (`crate::idb`): for each database, a JSON
  metadata record (version, object stores, key paths, key generators,
  indexes) and named tables of ordered records (`BTreeMap<String, String>`),
  with range reads (either direction, with a limit), counts, range deletes
  that return what they removed, and table drop and rename. The store is
  shared by an origin's pages and workers in the process.
* **The API in the prelude**: `IDBFactory`, `IDBOpenDBRequest`,
  `IDBDatabase`, `IDBTransaction`, `IDBObjectStore`, `IDBIndex`,
  `IDBCursor(WithValue)`, `IDBKeyRange`, `IDBRequest`,
  `IDBVersionChangeEvent` and `DOMStringList`, with key validation, key
  paths, key generators, transaction scheduling and lifetimes, events and
  errors as Chrome has them.

The two meet in an **order-preserving key encoding**: a key is a string
whose byte order is IndexedDB's key order (§2.3 "compare two keys"). A type
tag (`1` number, `2` date, `3` string, `4` binary, `5` array) comes first;
numbers and dates are the 16 hex digits of their IEEE bits made
order-preserving (sign bit flipped, or all bits for negatives); strings
are their UTF-16 code units, binaries their bytes, arrays their encoded
members, each closed by `!`, which sorts below every tag and digit, so a
prefix sorts first. The encodings are prefix-free, so an index entry is the
index key's encoding followed by the primary key's: an index is a table
too, unique-key directions skip past `~`, and every range, cursor step and
uniqueness check is one ordered lookup in the host.

Values are structured-serialized as `postMessage` serializes them (HTML
§2.7), so dates, maps, sets, typed arrays, blobs and cycles survive.

Transactions run in the prelude: a request executes in a task of its own,
its event is dispatched with the transaction active, and the transaction
stays active until the next task (Chrome runs microtasks after each
listener, Chrominos after the task, so promise continuations still see it
active). Writes go through an **undo log** (each put or delete records what
it replaced); abort replays it backwards and restores the metadata
snapshot, key generators included, as Chrome does. Readwrite transactions
with overlapping scopes run in creation order; readonly ones run beside
them.

**Persistence**: the browser keeps each origin's databases in a file of
the profile (`IndexedDB/<origin>.json`, with the origin inside), loaded when
a page of the origin first uses IndexedDB and rewritten a second after a
change and at exit. Delete browsing data's "cookies and other site data"
counts and deletes them by change time. Without a profile (headless renders,
comparisons, tests) each page and its workers have their own store in
memory, so runs do not depend on each other. Only `http(s)` origins are
kept; an opaque origin gets `SecurityError`, as in Chrome.

## Consequences
* Facebook's snapshot and Messenger code find `indexedDB`; libraries built
  on it run.
* `tests/idb` checks 232 observable results against Chrome (many of them
  lists of keys or records), in a page and a worker; `idb_persist` checks
  the profile file.
* String keys compare by UTF-16 code unit, which Chrome and the spec agree
  on (U+1F600 sorts before U+FFFF).

Limits:
* No isolation between processes: two Chrominos processes on one profile
  each hold their own copy, and the last to write wins.
* A change rewrites the origin's whole file: fine for the kilobytes to
  megabytes sites keep, slow for hundreds of megabytes.
* Blobs are stored inline in the record, not as files beside it.
* Not implemented: `getAllRecords()`, `IDBObjectStore.prototype.getAll`'s
  options-dictionary form, the `close` event for connections the browser
  closes, and quota (`QuotaExceededError` is never raised).
