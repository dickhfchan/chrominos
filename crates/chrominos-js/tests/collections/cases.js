// NodeList, HTMLCollection, HTMLFormControlsCollection and RadioNodeList
// (DOM §4.2.10, HTML §2.6.2; SRS FR-JS-26) for the Chrome oracle
// (scripts/js-oracle.py collections): the interfaces, indexed and named
// properties, liveness, identity, and which members return which kind.

const tag = (v) => Object.prototype.toString.call(v);
const own = (o) => Object.getOwnPropertyNames(o).sort().join();
function err(f) { try { f(); return 'ok'; } catch (e) { return e.name; } }
// A fresh tree in the body, removed after `f`.
function withTree(html, f) {
  const d = document.createElement('div');
  d.id = 'root';
  d.innerHTML = html;
  document.body.append(d);
  try { return f(d); } catch (e) { return 'throws ' + e.name + ': ' + e.message; } finally { d.remove(); }
}
const TREE = '<p id=p1 class="a b">one</p><!--c--><p id=p2 class=a name=pn>two</p>text<span class=b>s</span><form id=f name=fn><input name=x><input name=r type=radio value=1><input name=r type=radio value=2 checked><input type=image name=img><button id=btn>b</button><fieldset><select name=s></select></fieldset><output name=o></output><textarea name=t></textarea><object name=ob></object></form><input form=f name=outside><img name=im1><img id=im2>';

const CASES = [
  // ---- The interfaces.
  "[typeof NodeList, typeof HTMLCollection, typeof HTMLFormControlsCollection, typeof RadioNodeList].join()",
  "own(NodeList.prototype)", "own(HTMLCollection.prototype)", "own(HTMLFormControlsCollection.prototype)", "own(RadioNodeList.prototype)",
  "Object.getPrototypeOf(HTMLFormControlsCollection.prototype) === HTMLCollection.prototype",
  "Object.getPrototypeOf(RadioNodeList.prototype) === NodeList.prototype",
  "Object.getPrototypeOf(NodeList.prototype) === Object.prototype",
  "err(() => new NodeList())", "err(() => new HTMLCollection())",
  "NodeList.prototype[Symbol.iterator] === Array.prototype.values",
  "NodeList.prototype.forEach === Array.prototype.forEach",
  "NodeList.prototype.keys === Array.prototype.keys",
  "HTMLCollection.prototype[Symbol.iterator] === Array.prototype.values",
  "'forEach' in HTMLCollection.prototype",
  "err(() => NodeList.prototype.length)", "err(() => HTMLCollection.prototype.item(0))",
  "(() => { const d = Object.getOwnPropertyDescriptor(NodeList.prototype, 'length'); return [typeof d.get, d.set, d.enumerable, d.configurable].join(); })()",
  "(() => { const d = Object.getOwnPropertyDescriptor(NodeList.prototype, 'item'); return [typeof d.value, d.writable, d.enumerable, d.configurable].join(); })()",
  // ---- Which members return which kind.
  "withTree(TREE, (r) => [tag(r.childNodes), tag(r.children), tag(r.querySelectorAll('p')), tag(r.getElementsByTagName('p')), tag(r.getElementsByClassName('a')), tag(document.getElementsByName('pn'))].join())",
  "[tag(document.forms), tag(document.images), tag(document.links), tag(document.scripts), tag(document.anchors), tag(document.embeds), tag(document.plugins)].join()",
  "withTree(TREE, (r) => [tag(r.querySelector('form').elements), tag(r.querySelector('form').elements.namedItem('r')), tag(r.querySelector('form').elements.r)].join())",
  "withTree(TREE, (r) => tag(r.querySelector('input').labels))",
  "(() => { const o = new MutationObserver(() => {}); const d = document.createElement('div'); o.observe(d, { childList: true }); d.append('x'); const recs = o.takeRecords(); return [tag(recs[0].addedNodes), tag(recs[0].removedNodes), recs[0].addedNodes.length].join(); })()",
  "withTree(TREE, (r) => Array.isArray(r.childNodes) + ',' + Array.isArray(r.children) + ',' + Array.isArray(r.querySelectorAll('p')))",
  // ---- Indexed properties.
  "withTree(TREE, (r) => [r.childNodes.length, r.children.length, r.childNodes[1].nodeType, r.childNodes.item(1).nodeType, r.children[1].id, r.children.item(1).id].join())",
  "withTree(TREE, (r) => [String(r.children[99]), String(r.children.item(99)), String(r.childNodes[99]), String(r.childNodes.item(99)), String(r.children.item(-1)), r.children.item(4294967296) === r.children[0]].join())",
  "withTree(TREE, (r) => ['0' in r.children, '99' in r.children, '-1' in r.children, '01' in r.children, '1.0' in r.children].join())",
  "withTree(TREE, (r) => Object.keys(r.childNodes).join())",
  "withTree(TREE, (r) => Object.keys(r.children).join())",
  "withTree(TREE, (r) => Object.getOwnPropertyNames(r.children).join())",
  "withTree(TREE, (r) => { const d = Object.getOwnPropertyDescriptor(r.children, '0'); return [d.writable, d.enumerable, d.configurable, d.value === r.children[0]].join(); })",
  "withTree(TREE, (r) => { const c = r.children; c[0] = 5; c.foo = 7; return [tag(c[0]), c.foo, c.length].join(); })",
  "withTree(TREE, (r) => { 'use strict'; const c = r.children; return err(() => { c[0] = 5; }); })",
  "withTree(TREE, (r) => { 'use strict'; const c = r.children; return err(() => { c[99] = 5; }); })",
  "withTree(TREE, (r) => { const c = r.children; return [delete c[0], delete c[99], err(() => Object.defineProperty(c, '0', { value: 1 })), Object.isExtensible(c)].join(); })",
  // ---- Named properties (HTMLCollection only).
  "withTree(TREE, (r) => [r.children.p1.id, r.children.namedItem('p2').id, r.children.pn.id, String(r.children.nope), String(r.children.namedItem('')), r.children.namedItem('s') === null].join())",
  "withTree(TREE, (r) => ['p1' in r.children, 'pn' in r.children, 'length' in r.children, 'nope' in r.children, 'p1' in r.childNodes].join())",
  "withTree(TREE, (r) => { const d = Object.getOwnPropertyDescriptor(r.children, 'p1'); return [d.writable, d.enumerable, d.configurable].join(); })",
  "withTree('<b id=length></b><b id=item></b><b id=namedItem></b>', (r) => [r.children.length, typeof r.children.item, typeof r.children.namedItem, r.children.namedItem('length').id].join())",
  "withTree('<b id=x name=y></b><i id=y></i>', (r) => r.children.y.localName)",
  "withTree('<b id=x name=y></b><svg name=z></svg>', (r) => [r.children.y && r.children.y.localName, String(r.children.z)].join())",
  "withTree(TREE, (r) => { const c = r.children; return [delete c.p1, tag(c.p1)].join(); })",
  "withTree(TREE, (r) => String(r.childNodes.p1))",
  // ---- Liveness.
  "withTree(TREE, (r) => { const c = r.children, n = r.childNodes, q = r.querySelectorAll('p'); const a = [c.length, n.length, q.length]; r.append(document.createElement('p')); return a.concat([c.length, n.length, q.length]).join(); })",
  "withTree(TREE, (r) => { const g = r.getElementsByTagName('p'), k = r.getElementsByClassName('a'); const a = [g.length, k.length]; r.querySelector('#p2').className = 'z'; r.querySelector('#p1').remove(); return a.concat([g.length, k.length, g[0].id]).join(); })",
  "withTree(TREE, (r) => { const c = r.children; const first = c[0]; r.prepend(document.createElement('i')); return [c[0].localName, c[1] === first].join(); })",
  "withTree(TREE, (r) => { const c = r.children; r.querySelector('#p1').id = 'renamed'; return [String(c.p1), c.renamed.localName].join(); })",
  "withTree(TREE, (r) => { const n = document.getElementsByName('pn'); const a = n.length; r.querySelector('#p2').setAttribute('name', 'other'); return a + ',' + n.length; })",
  "withTree(TREE, (r) => { const c = r.children; let i = 0; for (const e of c) { if (i++ > 20) break; if (e.localName === 'p') e.remove(); } return c.length; })",
  "withTree('<i></i><i></i><i></i>', (r) => { const c = r.children; while (c.length) c[0].remove(); return r.innerHTML; })",
  "withTree('<i></i><i></i><i></i>', (r) => { const n = r.childNodes; for (let i = n.length - 1; i >= 0; i--) r.removeChild(n[i]); return r.childNodes.length; })",
  // ---- Identity.
  "withTree(TREE, (r) => [r.childNodes === r.childNodes, r.children === r.children, r.getElementsByTagName('p') === r.getElementsByTagName('p'), r.getElementsByTagName('p') === r.getElementsByTagName('P'), r.getElementsByClassName('a') === r.getElementsByClassName('a'), r.querySelectorAll('p') === r.querySelectorAll('p')].join())",
  "[document.forms === document.forms, document.images === document.images, document.links === document.links].join()",
  "withTree(TREE, (r) => { const f = r.querySelector('form'); return [f.elements === f.elements, f.elements.r === f.elements.r].join(); })",
  // ---- Iteration and array-likes.
  "withTree(TREE, (r) => [...r.children].map((e) => e.localName).join())",
  "withTree(TREE, (r) => { const out = []; r.childNodes.forEach((n, i, l) => out.push(i + ':' + n.nodeType + ':' + (l === r.childNodes))); return out.slice(0, 3).join(); })",
  "withTree(TREE, (r) => [...r.childNodes.keys()].length + ',' + [...r.childNodes.entries()][1][1].nodeType + ',' + [...r.childNodes.values()].length)",
  "withTree(TREE, (r) => Array.from(r.getElementsByClassName('b')).map((e) => e.localName).join())",
  "withTree(TREE, (r) => Array.prototype.map.call(r.children, (e) => e.localName).join())",
  "withTree(TREE, (r) => Array.prototype.indexOf.call(r.childNodes, r.querySelector('#p2')))",
  "withTree(TREE, (r) => JSON.stringify(r.querySelectorAll('span')))",
  "withTree(TREE, (r) => String(r.children) + ' ' + String(r.childNodes))",
  // ---- getElementsBy*.
  "withTree(TREE, (r) => [r.getElementsByTagName('P').length, r.getElementsByTagName('*').length, r.getElementsByTagName('').length, r.getElementsByClassName(' a  b ').length, r.getElementsByClassName('').length, r.getElementsByClassName('A').length].join())",
  "withTree(TREE, (r) => r.querySelector('#p1').getElementsByTagName('p').length)",
  // ---- Document collections.
  "withTree(TREE, (r) => [document.forms.length, document.forms.fn === r.querySelector('form'), document.forms.f === r.querySelector('form'), document.images.length, document.images.im1.localName, document.images.namedItem('im2').localName].join())",
  "withTree(TREE, (r) => { const f = document.forms; const a = f.length; r.querySelector('form').remove(); return a + ',' + f.length; })",
  // ---- Form controls.
  "withTree(TREE, (r) => { const e = r.querySelector('form').elements; return [e.length, [...e].map((x) => x.localName + (x.name ? ':' + x.name : '')).join(' ')].join(' | '); })",
  "withTree(TREE, (r) => { const e = r.querySelector('form').elements; return [e.x.localName, e.btn.localName, e.outside.localName, String(e.img), e.r.length, e.r.value, String(e.nope)].join(); })",
  "withTree(TREE, (r) => { const e = r.querySelector('form').elements; e.r.value = '1'; return [e.r.value, e.r[0].checked, e.r[1].checked].join(); })",
  "withTree(TREE, (r) => { const e = r.querySelector('form').elements; e.r.value = 'nope'; return e.r.value; })",
  "withTree(TREE, (r) => { const rl = r.querySelector('form').elements.r; const a = rl.length; const i = document.createElement('input'); i.name = 'r'; i.type = 'radio'; r.querySelector('form').append(i); return a + ',' + rl.length; })",
  "withTree(TREE, (r) => { const e = r.querySelector('form').elements; const a = e.length; r.querySelector('form').append(document.createElement('input')); return a + ',' + e.length; })",
  "withTree(TREE, (r) => Object.getOwnPropertyNames(r.querySelector('form').elements).slice(-8).join())",
  // ---- Labels, namespaces and radio groups the cases above rely on.
  "withTree('<label id=l1 for=c>a</label><label id=l2><input id=c></label><label id=l3>x<input type=hidden id=h></label><label for=h id=l4></label>', (r) => { const c = r.querySelector('#c'); return [c.labels.length, [...c.labels].map((l) => l.id).join('+'), c.labels === c.labels, String(r.querySelector('#h').labels), tag(r.querySelector('label').labels)].join(); })",
  "withTree('<input id=c>', (r) => { const ls = r.querySelector('#c').labels; const a = ls.length; const l = document.createElement('label'); l.htmlFor = 'c'; r.append(l); return a + ',' + ls.length; })",
  "withTree('<svg><rect/></svg><math></math><p></p>', (r) => [r.querySelector('svg').namespaceURI, r.querySelector('p').namespaceURI].join())",
  "withTree('<form><input type=radio name=g id=a checked><input type=radio name=g id=b><input type=radio name=h id=c checked></form><input type=radio name=g id=d checked>', (r) => { r.querySelector('#b').checked = true; return ['a', 'b', 'c', 'd'].map((i) => r.querySelector('#' + i).checked).join(); })",
];
