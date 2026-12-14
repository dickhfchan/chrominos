// Select options, tables, fieldsets, datalists and image maps (HTML
// §4.10.7, §4.9, §4.10.15, §4.10.8, §4.8.13; SRS FR-JS-27) for the Chrome
// oracle (scripts/js-oracle.py formtables).

const tag = (v) => Object.prototype.toString.call(v);
const own = (o) => Object.getOwnPropertyNames(o).sort().join();
function err(f) { try { f(); return 'ok'; } catch (e) { return e.name + ': ' + e.message; } }
function withTree(html, f) {
  const d = document.createElement('div');
  d.innerHTML = html;
  document.body.append(d);
  try { return f(d); } catch (e) { return 'throws ' + e.name + ': ' + e.message; } finally { d.remove(); }
}
const ids = (c) => [...c].map((e) => e.id || e.localName).join(' ');
const SEL = '<select id=s><option id=a value=1>One</option><optgroup label=g><option id=b>  Two  words </option><option id=c value=3 disabled>Three</option></optgroup><option id=d value=4 name=dn>Four</option></select>';
const MULTI = '<select id=m multiple><option id=a selected>A</option><option id=b>B</option><option id=c selected>C</option></select>';
const TABLE = '<table id=t><caption id=cap>c</caption><tfoot id=tf><tr id=f1><td>f</td></tr></tfoot><tbody id=b1><tr id=r1><td id=c11>1</td><th id=c12>2</th></tr><tr id=r2><td>3</td></tr></tbody><thead id=th><tr id=h1><th>h</th></tr></thead><tbody id=b2><tr id=r3><td>4</td></tr></tbody></table>';

const CASES = [
  // ---- Interfaces.
  "[typeof HTMLOptionsCollection, own(HTMLOptionsCollection.prototype), Object.getPrototypeOf(HTMLOptionsCollection.prototype) === HTMLCollection.prototype].join(' | ')",
  "['options', 'selectedOptions', 'selectedIndex', 'length', 'add', 'remove', 'item', 'namedItem', 'type', 'value'].map((k) => k in HTMLSelectElement.prototype).join()",
  "['index', 'text', 'label', 'defaultSelected', 'form'].map((k) => k in HTMLOptionElement.prototype).join()",
  "['caption', 'tHead', 'tFoot', 'tBodies', 'rows', 'createCaption', 'deleteCaption', 'createTHead', 'deleteTHead', 'createTFoot', 'deleteTFoot', 'createTBody', 'insertRow', 'deleteRow'].map((k) => k in HTMLTableElement.prototype).join()",
  "[own(HTMLTableSectionElement.prototype).split(',').filter((k) => /ow/.test(k)).join(' '), own(HTMLTableRowElement.prototype).split(',').filter((k) => /ell|ndex/.test(k)).join(' '), 'cellIndex' in HTMLTableCellElement.prototype].join(' | ')",
  "['elements', 'type', 'form', 'name'].map((k) => k in HTMLFieldSetElement.prototype).join() + ' ' + ('options' in HTMLDataListElement.prototype) + ' ' + ('areas' in HTMLMapElement.prototype)",
  // ---- select.options.
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); return [tag(s.options), s.options === s.options, s.options.length, s.length, ids(s.options), s.options[1].id, s.options.item(3).id, s.options.namedItem('dn').id, s.options.dn.id, s.item(0).id, s.namedItem('d').id].join(); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); return [s.type, s.selectedIndex, s.value, s.options.selectedIndex, ids(s.selectedOptions), tag(s.selectedOptions), s.selectedOptions === s.selectedOptions].join(); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); s.selectedIndex = 3; return [s.selectedIndex, s.value, ids(s.selectedOptions), r.querySelector('#d').selected, r.querySelector('#a').selected].join(); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); s.value = '3'; const a = [s.selectedIndex, s.value]; s.value = 'Two  words'; a.push(s.selectedIndex); s.value = 'zzz'; a.push(s.selectedIndex, JSON.stringify(s.value)); return a.join(); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); s.selectedIndex = -1; const a = [s.selectedIndex, JSON.stringify(s.value), s.selectedOptions.length]; s.selectedIndex = 99; a.push(s.selectedIndex); return a.join(); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); s.options.selectedIndex = 1; return s.value; })",
  "withTree(MULTI, (r) => { const s = r.querySelector('#m'); return [s.type, s.selectedIndex, s.value, ids(s.selectedOptions)].join(); })",
  "withTree(MULTI, (r) => { const s = r.querySelector('#m'); s.selectedIndex = 1; return ids(s.selectedOptions); })",
  "withTree(MULTI, (r) => { const s = r.querySelector('#m'); const so = s.selectedOptions; const a = so.length; r.querySelector('#b').selected = true; return a + ',' + so.length; })",
  "withTree('<select id=s></select>', (r) => { const s = r.querySelector('#s'); return [s.selectedIndex, JSON.stringify(s.value), s.length, String(s.options[0]), String(s.item(0))].join(); })",
  "withTree('<select id=s size=3><option>a</option><option>b</option></select>', (r) => { const s = r.querySelector('#s'); return [s.type, s.selectedIndex, JSON.stringify(s.value)].join(); })",
  // ---- add, remove and length.
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); const o = new Option('Z', 'z'); s.add(o); s.add(new Option('Y', 'y'), 0); s.add(new Option('X', 'x'), s.options[2]); return [...s.options].map((x) => x.value).join(); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); const g = document.createElement('optgroup'); s.add(g, 1); return [s.children[1].localName, s.length].join(); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); return [err(() => s.add(document.createElement('div'))), err(() => s.add(new Option('a'), document.createElement('option')))].join(' | '); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); s.remove(1); const a = ids(s.options); s.remove(99); s.remove(-1); s.options.remove(0); return a + ' / ' + ids(s.options); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); s.length = 2; const a = ids(s.options); s.options.length = 4; return a + ' / ' + s.length + ' ' + s.options[3].outerHTML + ' ' + s.lastElementChild.localName; })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); s.options[1] = new Option('N', 'n'); s.options[6] = new Option('L', 'l'); return [...s.options].map((x) => x.value || '-').join(); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); s.options[0] = null; return ids(s.options); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); s[0] = new Option('Q', 'q'); return s.options[0].value; })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); const c = s.options; s.append(new Option('n')); return [c.length, Object.keys(c).length].join(); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); return [s[0] && s[0].id, String(s[9]), '0' in s].join(); })",
  // ---- Options.
  "withTree(SEL, (r) => [...r.querySelectorAll('option')].map((o) => [o.index, JSON.stringify(o.text), o.label, o.value].join(':')).join(' '))",
  "withTree('<select><option id=o label=L>  text  </option><option id=p label=\"\">t</option></select>', (r) => [r.querySelector('#o').label, r.querySelector('#o').text, r.querySelector('#p').label].join())",
  "withTree(SEL, (r) => { const o = r.querySelector('#b'); o.text = 'new'; o.label = 'lab'; return [o.outerHTML].join(); })",
  "[new Option().outerHTML, new Option('t').outerHTML, new Option('t', 'v', true).outerHTML, new Option('t', 'v', false, true).selected, Option.length, Option.name, Object.getPrototypeOf(new Option()) === HTMLOptionElement.prototype].join(' ')",
  "withTree('<form id=f><select><option id=o>x</option></select></form><option id=lone>y</option>', (r) => [r.querySelector('#o').form.id, String(r.querySelector('#lone').form), r.querySelector('#lone').index].join())",
  "withTree('<datalist id=dl><option id=x value=1><p><option id=y value=2></p></datalist>', (r) => { const o = r.querySelector('#dl').options; return [tag(o), ids(o), o === r.querySelector('#dl').options, r.querySelector('#x').index].join(); })",
  // ---- Tables.
  "withTree(TABLE, (r) => { const t = r.querySelector('#t'); return [t.caption.id, t.tHead.id, t.tFoot.id, ids(t.tBodies), tag(t.tBodies), ids(t.rows), tag(t.rows), t.rows === t.rows].join(); })",
  "withTree(TABLE, (r) => [...r.querySelectorAll('tr')].map((tr) => tr.id + ':' + tr.rowIndex + ':' + tr.sectionRowIndex).join(' '))",
  "withTree(TABLE, (r) => { const tr = r.querySelector('#r1'); return [tag(tr.cells), ids(tr.cells), tr.cells === tr.cells, r.querySelector('#c12').cellIndex, document.createElement('td').cellIndex, document.createElement('tr').rowIndex, document.createElement('tr').sectionRowIndex].join(); })",
  "withTree(TABLE, (r) => { const b = r.querySelector('#b1'); return [tag(b.rows), ids(b.rows), ids(r.querySelector('#th').rows)].join(); })",
  "withTree(TABLE, (r) => { const t = r.querySelector('#t'); const rows = t.rows; const n = rows.length; const tr = t.insertRow(); return [n, rows.length, tr.parentNode.id, tr.rowIndex, ids(t.rows)].join(); })",
  "withTree(TABLE, (r) => { const t = r.querySelector('#t'); const tr = t.insertRow(1); tr.id = 'new'; return [tr.parentNode.id, ids(t.rows)].join(); })",
  "withTree(TABLE, (r) => { const t = r.querySelector('#t'); const tr = t.insertRow(0); tr.id = 'z'; t.insertRow(t.rows.length).id = 'end'; return [tr.parentNode.id, ids(t.rows)].join(); })",
  "withTree(TABLE, (r) => { const t = r.querySelector('#t'); return [err(() => t.insertRow(99)), err(() => t.insertRow(-2)), err(() => t.deleteRow(99))].join(' | '); })",
  "withTree(TABLE, (r) => { const t = r.querySelector('#t'); t.deleteRow(1); const a = ids(t.rows); t.deleteRow(-1); return a + ' / ' + ids(t.rows); })",
  "withTree('<table id=t></table>', (r) => { const t = r.querySelector('#t'); t.deleteRow(-1); const tr = t.insertRow(); return [tr.parentNode.localName, t.innerHTML].join(' '); })",
  "withTree('<table id=t><tr id=x><td>1</td></tr></table>', (r) => { const t = r.querySelector('#t'); const tr = t.insertRow(); return [tr.parentNode.localName, ids(t.rows), t.tBodies.length].join(); })",
  "withTree('<table id=t></table>', (r) => { const t = r.querySelector('#t'); const c = t.createCaption(); const h = t.createTHead(); const f = t.createTFoot(); const b = t.createTBody(); const b2 = t.createTBody(); return [c === t.createCaption(), h === t.createTHead(), f === t.createTFoot(), t.innerHTML].join(' '); })",
  "withTree(TABLE, (r) => { const t = r.querySelector('#t'); t.createTBody().id = 'nb'; t.createTHead(); return [...t.children].map((e) => e.id || e.localName).join(' '); })",
  "withTree(TABLE, (r) => { const t = r.querySelector('#t'); t.deleteCaption(); t.deleteTHead(); t.deleteTFoot(); return [String(t.caption), String(t.tHead), String(t.tFoot), ids(t.rows)].join(); })",
  "withTree(TABLE, (r) => { const t = r.querySelector('#t'); const c = document.createElement('caption'); c.id = 'c2'; t.caption = c; const h = document.createElement('thead'); h.id = 'h2'; t.tHead = h; return [t.firstElementChild.id, t.querySelectorAll('caption').length, t.tHead.id, err(() => { t.tHead = document.createElement('tbody'); })].join(); })",
  "withTree(TABLE, (r) => { const tr = r.querySelector('#r1'); const c = tr.insertCell(); c.id = 'n1'; const d = tr.insertCell(0); d.id = 'n0'; return [c.localName, ids(tr.cells), err(() => tr.insertCell(9))].join(); })",
  "withTree(TABLE, (r) => { const tr = r.querySelector('#r1'); tr.deleteCell(0); const a = ids(tr.cells); tr.deleteCell(-1); return a + ' / ' + ids(tr.cells) + ' / ' + err(() => tr.deleteCell(5)); })",
  "withTree(TABLE, (r) => { const b = r.querySelector('#b1'); const tr = b.insertRow(1); tr.id = 'bn'; b.deleteRow(0); return [ids(b.rows), err(() => b.insertRow(9)), err(() => b.deleteRow(9))].join(' | '); })",
  "withTree('<table id=t><tbody><tr><td><table><tr id=inner><td>x</td></tr></table></td></tr></tbody></table>', (r) => [r.querySelector('#t').rows.length, r.querySelector('#inner').rowIndex].join())",
  "withTree('<table id=t><tr id=a></tr><tbody><tr id=b></tr></tbody><tfoot><tr id=c></tr></tfoot><tr id=d></tr></table>', (r) => ids(r.querySelector('#t').rows))",
  // ---- Fieldsets and maps.
  "withTree('<form id=f><fieldset id=fs name=n><legend>l</legend><input id=i1><input type=image id=img><fieldset id=in><button id=b></button></fieldset><object id=o></object><output id=out></output><select id=s></select><textarea id=ta></textarea><img id=im><label id=lb></label></fieldset></form>', (r) => { const fs = r.querySelector('#fs'); return [tag(fs.elements), ids(fs.elements), fs.elements === fs.elements, fs.type, fs.form.id, fs.name, fs.elements.namedItem('b').id].join(); })",
  "withTree('<fieldset id=fs><input id=a></fieldset>', (r) => { const e = r.querySelector('#fs').elements; const n = e.length; r.querySelector('#fs').append(document.createElement('select')); return n + ',' + e.length; })",
  "withTree('<map id=m name=mm><area id=a1><p><area id=a2></p></map>', (r) => { const m = r.querySelector('#m'); return [tag(m.areas), ids(m.areas), m.areas === m.areas, m.name].join(); })",
  // ---- add / indexed setters with `before` a direct child of the select.
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); s.add(new Option('Z', 'z')); s.add(new Option('Y', 'y'), 0); s.add(new Option('X', 'x'), r.querySelector('#d')); s.add(new Option('W', 'w'), 3); s.add(new Option('V', 'v'), 99); s.add(new Option('U', 'u'), null); return [...s.options].map((x) => x.value).join(); })",
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); s.options[3] = new Option('N', 'n'); s.options[6] = new Option('L', 'l'); return [...s.options].map((x) => x.value || '-').join() + ' ' + s.children.length; })",
  "withTree('<select id=s><option id=a>a</option><option id=b>b</option><option id=c>c</option></select>', (r) => { const s = r.querySelector('#s'); s[1] = new Option('Q', 'q'); s[0] = null; return [...s.options].map((x) => x.id || x.value).join(); })",
  "withTree('<select id=s><option id=a>a</option></select>', (r) => { const s = r.querySelector('#s'); return err(() => { s.options[0] = document.createElement('p'); }); })",
  // ---- Selectedness apart from the `selected` attribute.
  "withTree(SEL, (r) => { const s = r.querySelector('#s'); r.querySelector('#d').selected = true; return [s.selectedIndex, r.querySelector('#d').defaultSelected, r.querySelector('#d').hasAttribute('selected'), s.outerHTML.includes('selected')].join(); })",
  "withTree('<select id=s><option id=a>a</option><option id=b selected>b</option></select>', (r) => { const s = r.querySelector('#s'); s.selectedIndex = 0; return [s.value, r.querySelector('#b').defaultSelected, r.querySelector('#b').selected, s.querySelector(':checked').id, s.querySelectorAll('option:checked').length].join(); })",
  "withTree('<select id=s><option id=a>a</option><option id=b>b</option></select>', (r) => { const s = r.querySelector('#s'); s.selectedIndex = 1; r.querySelector('#a').setAttribute('selected', ''); return [s.selectedIndex, r.querySelector('#a').selected].join(); })",
  "withTree('<select id=s><option id=a>a</option><option id=b>b</option></select>', (r) => { const s = r.querySelector('#s'); r.querySelector('#b').setAttribute('selected', ''); const a = s.selectedIndex; r.querySelector('#b').removeAttribute('selected'); return a + ',' + s.selectedIndex; })",
  "withTree('<form id=f><select id=s><option>a</option><option selected>b</option><option>c</option></select></form>', (r) => { const s = r.querySelector('#s'); s.selectedIndex = 2; const a = s.value; r.querySelector('#f').reset(); return a + ',' + s.value; })",
  "withTree('<select id=s><option id=a>a</option><option id=b>b</option></select>', (r) => { const s = r.querySelector('#s'); r.querySelector('#a').selected = false; return [s.selectedIndex, r.querySelector('#a').selected].join(); })",
  "withTree('<select id=m multiple><option id=a selected>a</option><option id=b>b</option></select>', (r) => { const s = r.querySelector('#m'); r.querySelector('#a').selected = false; r.querySelector('#b').selected = true; return [ids(s.selectedOptions), r.querySelector('#a').defaultSelected, s.querySelectorAll(':checked').length].join(); })",
  "(() => { const o = new Option('t', 'v', false, true); return [o.selected, o.defaultSelected, o.outerHTML].join(); })()",
  "withTree('<form id=f><select name=s id=s><option>a</option><option>b</option></select></form>', (r) => { r.querySelector('#s').selectedIndex = 1; return [...new FormData(r.querySelector('#f'))].join(); })",
];
