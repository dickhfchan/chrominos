// DOM traversal cases for the Chrome oracle (scripts/js-oracle.py
// traversal): node constants, compareDocumentPosition, NodeFilter,
// TreeWalker, NodeIterator, importNode/adoptNode and the observer
// interfaces' shapes (SRS FR-JS-16). Web components polyfills, such as
// YouTube's, need these.

function err(f) { try { f(); return 'ok'; } catch (e) { return e.name; } }
// <div id=r><p id=a>x<b id=b>y</b></p><!--c--><i id=i>z</i></div>
function tree() {
  const r = document.createElement('div');
  r.id = 'r';
  r.innerHTML = '<p id="a">x<b id="b">y</b></p><!--c--><i id="i">z</i>';
  return r;
}
const name = (n) => (n ? (n.id || n.nodeName) : 'null');
function walk(what, filter, step = 'nextNode') {
  const w = document.createTreeWalker(tree(), what, filter);
  const out = [];
  for (let n = w[step](); n; n = w[step]()) out.push(name(n));
  return out.join();
}
function iterate(what, filter) {
  const it = document.createNodeIterator(tree(), what, filter);
  const out = [];
  for (let n = it.nextNode(); n; n = it.nextNode()) out.push(name(n));
  const back = [];
  for (let n = it.previousNode(); n; n = it.previousNode()) back.push(name(n));
  return out.join() + ' | ' + back.join();
}

const CASES = [
  // ---- Node constants.
  "[Node.ELEMENT_NODE, Node.TEXT_NODE, Node.COMMENT_NODE, Node.DOCUMENT_NODE, Node.DOCUMENT_FRAGMENT_NODE].join()",
  "document.body.ELEMENT_NODE",
  "[Node.DOCUMENT_POSITION_PRECEDING, Node.DOCUMENT_POSITION_FOLLOWING, Node.DOCUMENT_POSITION_CONTAINS, Node.DOCUMENT_POSITION_CONTAINED_BY].join()",
  // ---- compareDocumentPosition.
  "(() => { const r = tree(); const a = r.querySelector('#a'), b = r.querySelector('#b'), i = r.querySelector('#i'); return [a.compareDocumentPosition(b), b.compareDocumentPosition(a), a.compareDocumentPosition(i), i.compareDocumentPosition(b), r.compareDocumentPosition(r)].join(); })()",
  "(() => { const x = document.createElement('x'), y = document.createElement('y'); const v = x.compareDocumentPosition(y); return (v & 1) + ',' + (v & 32) + ',' + ((v & 6) !== 0); })()",
  // ---- isEqualNode.
  "tree().isEqualNode(tree())",
  "(() => { const a = tree(), b = tree(); b.querySelector('#b').textContent = 'q'; return a.isEqualNode(b); })()",
  // ---- NodeFilter.
  "[NodeFilter.FILTER_ACCEPT, NodeFilter.FILTER_REJECT, NodeFilter.FILTER_SKIP, NodeFilter.SHOW_ALL, NodeFilter.SHOW_ELEMENT, NodeFilter.SHOW_TEXT, NodeFilter.SHOW_COMMENT].join()",
  // ---- TreeWalker.
  "walk(NodeFilter.SHOW_ALL)",
  "walk(NodeFilter.SHOW_ELEMENT)",
  "walk(NodeFilter.SHOW_TEXT)",
  "walk(NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_COMMENT)",
  "walk(NodeFilter.SHOW_ALL, (n) => n.id === 'a' ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT)",
  "walk(NodeFilter.SHOW_ALL, (n) => n.id === 'a' ? NodeFilter.FILTER_SKIP : NodeFilter.FILTER_ACCEPT)",
  "walk(NodeFilter.SHOW_ELEMENT, { acceptNode: (n) => n.id === 'b' ? 1 : 3 })",
  "(() => { const w = document.createTreeWalker(tree(), NodeFilter.SHOW_ELEMENT); w.currentNode = w.root.querySelector('#i'); const out = []; for (let n = w.previousNode(); n; n = w.previousNode()) out.push(name(n)); return out.join(); })()",
  "(() => { const w = document.createTreeWalker(tree()); return [name(w.firstChild()), name(w.nextSibling()), name(w.nextSibling()), name(w.nextSibling()), name(w.previousSibling()), name(w.lastChild()), name(w.parentNode()), name(w.parentNode())].join(); })()",
  "(() => { const w = document.createTreeWalker(tree(), NodeFilter.SHOW_TEXT); return [name(w.lastChild()), name(w.firstChild()), w.whatToShow, w.filter, name(w.root)].join(); })()",
  "err(() => document.createTreeWalker(null))",
  "(() => { const w = document.createTreeWalker(tree(), NodeFilter.SHOW_ALL, () => { w.nextNode(); return 1; }); return err(() => w.nextNode()); })()",
  // ---- NodeIterator.
  "iterate(NodeFilter.SHOW_ALL)",
  "iterate(NodeFilter.SHOW_ELEMENT)",
  "iterate(NodeFilter.SHOW_ALL, (n) => n.id === 'a' ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT)",
  "(() => { const it = document.createNodeIterator(tree()); return [name(it.referenceNode), it.pointerBeforeReferenceNode, it.whatToShow].join(); })()",
  // ---- importNode / adoptNode.
  "(() => { const r = tree(); const c = document.importNode(r, true); return [c !== r, c.innerHTML === r.innerHTML, document.importNode(r).childNodes.length].join(); })()",
  "(() => { const r = tree(); const a = r.querySelector('#a'); const x = document.adoptNode(a); return [x === a, a.parentNode, r.childNodes.length].join(); })()",
  "err(() => document.importNode(document))",
  "err(() => document.adoptNode(document))",
  // ---- Observer interfaces.
  "[typeof ResizeObserver, typeof IntersectionObserver, typeof ResizeObserverEntry, typeof IntersectionObserverEntry, typeof TreeWalker, typeof NodeIterator].join()",
  "err(() => new ResizeObserver())",
  "err(() => new IntersectionObserver(1))",
  "err(() => new ResizeObserver(() => {}).observe(1))",
  "(() => { const o = new IntersectionObserver(() => {}, { threshold: [0.5, 0] }); return [o.thresholds.join(), o.root, typeof o.takeRecords].join('|'); })()",
];
