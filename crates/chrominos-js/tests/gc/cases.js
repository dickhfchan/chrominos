// Wrapper lifetime for the Chrome oracle (scripts/js-oracle.py gc, run with
// V8's --expose-gc, from gc/flags.txt): what script stored on a node
// survives a collection while script can reach the node or any node of its
// tree, and a removed tree nothing reaches is collected (ADR-0075).

// Resolves with f() after a task and a full collection; WeakRef targets
// are kept until the job that made them ends.
const later = (f) => new Promise((r) => setTimeout(() => { gc(); gc(); r(f()); }, 0));
const later2 = (f) => later(() => null).then(() => later(f));

const CASES = [
  "typeof gc",
  // A detached tree reached through one of its nodes keeps every wrapper.
  "(() => { let p = document.createElement('div'); p.mark = 'p'; const c = p.appendChild(document.createElement('span')); p = null; return later(() => c.parentNode.mark); })()",
  "(() => { const box = document.body.appendChild(document.createElement('div')); box.innerHTML = '<p><b>x</b><i></i></p>'; let p = box.firstChild; p.mark = 'p'; p.firstChild.mark = 'b'; const i = p.lastChild; box.remove(); p = null; return later(() => [i.parentNode.mark, i.previousSibling.mark, i.parentNode.parentNode === box].join()); })()",
  // Removed then put back: the same wrapper, with what was stored on it.
  "(() => { const d = document.createElement('div'); d.id = 'g1'; d.mark = 'kept'; document.body.appendChild(d); d.remove(); return later(() => { document.body.appendChild(d); return document.getElementById('g1') === d && document.getElementById('g1').mark; }); })()",
  // A connected node keeps its wrapper with no script reference.
  "(() => { { const d = document.createElement('div'); d.id = 'g2'; d.mark = 'connected'; d.addEventListener('ping', () => { d.pinged = true; }); document.body.appendChild(d); } return later(() => { const d = document.getElementById('g2'); d.dispatchEvent(new Event('ping')); return d.mark + ' ' + d.pinged; }); })()",
  // So do nodes in a connected host's shadow tree and a connected template's contents.
  "(() => { { const h = document.body.appendChild(document.createElement('div')); h.id = 'g3'; const s = h.attachShadow({ mode: 'open' }); s.innerHTML = '<p></p>'; s.firstChild.mark = 'shadow'; } return later(() => document.getElementById('g3').shadowRoot.firstChild.mark); })()",
  "(() => { { const t = document.body.appendChild(document.createElement('template')); t.id = 'g4'; t.innerHTML = '<p></p>'; t.content.firstChild.mark = 'content'; } return later(() => document.getElementById('g4').content.firstChild.mark); })()",
  // A shadow tree of a detached host, reached from inside, keeps the host.
  "(() => { let h = document.createElement('div'); h.mark = 'host'; const s = h.attachShadow({ mode: 'open' }); const p = s.appendChild(document.createElement('p')); h = null; return later(() => p.getRootNode().host.mark); })()",
  // Nodes moved into a fragment, then into the document, stay reachable.
  "(() => { const f = document.createDocumentFragment(); { const a = document.createElement('a'); a.id = 'g5'; a.mark = 'frag'; f.appendChild(a); } return later(() => { document.body.appendChild(f); return document.getElementById('g5').mark; }); })()",
  // Removed content nothing reaches is collected.
  "(() => { const box = document.body.appendChild(document.createElement('div')); box.innerHTML = '<p><b></b></p>'; const w = new WeakRef(box.firstChild.firstChild); box.textContent = ''; return later2(() => w.deref() === undefined); })()",
  "(() => { const box = document.body.appendChild(document.createElement('div')); const w = new WeakRef(box.appendChild(document.createElement('p'))); box.removeChild(box.firstChild); return later2(() => w.deref() === undefined); })()",
  "(() => { const w = new WeakRef(document.createElement('div')); return later2(() => w.deref() === undefined); })()",
  // ...but not while it is still connected.
  "(() => { const box = document.body.appendChild(document.createElement('div')); const w = new WeakRef(box.appendChild(document.createElement('p'))); return later2(() => w.deref() === box.firstChild); })()",
  // A collection a page holds does not keep the nodes removed from it.
  "(() => { const box = document.body.appendChild(document.createElement('div')); const kids = box.childNodes; const w = new WeakRef(box.appendChild(document.createElement('p'))); kids.length; kids[0]; box.textContent = ''; return later2(() => [w.deref() === undefined, kids.length].join()); })()",
  "(() => { const box = document.body.appendChild(document.createElement('div')); const all = box.getElementsByTagName('p'); const w = new WeakRef(box.appendChild(document.createElement('p'))); all.length; all[0]; box.textContent = ''; return later2(() => [w.deref() === undefined, all.length].join()); })()",
  // Observing a node does not keep it alive.
  "(() => { const io = new IntersectionObserver(() => {}); const ro = new ResizeObserver(() => {}); const box = document.body.appendChild(document.createElement('div')); const p = box.appendChild(document.createElement('p')); io.observe(p); ro.observe(p); const w = new WeakRef(p); box.removeChild(p); return later2(() => w.deref() === undefined); })()",
  "(() => { const mo = new MutationObserver(() => {}); const box = document.body.appendChild(document.createElement('div')); const p = box.appendChild(document.createElement('p')); mo.observe(p, { attributes: true }); const w = new WeakRef(p); box.removeChild(p); return later2(() => w.deref() === undefined); })()",
  // ...and an observed node that stays connected is still reported.
  "(() => { const seen = []; const mo = new MutationObserver((rs) => seen.push(rs.length)); { const d = document.body.appendChild(document.createElement('div')); d.id = 'g6'; mo.observe(d, { attributes: true }); } return later(() => { document.getElementById('g6').title = 'x'; return Promise.resolve().then(() => seen.join()); }); })()",
  // Identity holds across collections for reachable nodes.
  "(() => { const box = document.body.appendChild(document.createElement('div')); box.innerHTML = '<p></p>'; const first = box.firstChild; return later(() => box.firstChild === first && box.childNodes[0] === first); })()",
];

if (typeof module !== 'undefined') module.exports = CASES;
