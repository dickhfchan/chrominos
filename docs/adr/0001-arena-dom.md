# ADR-0001: Arena-allocated DOM with `NodeId` handles

* Status: accepted
* Date: 2026-12-04

## Context
A DOM is a cyclic graph: parent, child and sibling links. In Rust,
`Rc<RefCell<Node>>` trees leak through cycles unless weak pointers are used
carefully. They pay for runtime borrow checks, and they make the tree hard to
share across threads. Blink uses garbage-collected `Member<>` pointers, which
Rust does not have.

## Decision
We will store all nodes in a `Vec<Node>` owned by `Document` and refer to
them with `NodeId(u32)`. Links (parent, first/last child, siblings) are
`Option<NodeId>`. Detached nodes stay in the arena until the document is
dropped.

## Consequences
* \+ No `unsafe`, no `RefCell`, no cycles to leak; `Document` is `Send + Sync`, so pages can be built on loader threads.
* \+ `NodeId` is `Copy`, so later stages key side tables by it (`StyleMap`, box `node`).
* \+ Cache-friendly traversal.
* − A stale `NodeId` from another document is a logic error the type system does not catch.
* − Removed nodes are not reclaimed until the document is dropped. That is acceptable for static documents; scripting will need a free list or generational ids.
