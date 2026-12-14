// Named access on the Window object (HTML §7.2.2.3, SRS FR-JS-25) for the
// Chrome oracle (scripts/js-oracle.py named): elements with an id, and
// embed/form/img/object elements with a name, are window properties and
// globals; two or more give an HTMLCollection; iframes give their window;
// child windows by index (window[0]); Location as an interface.
// The runner page has <pre id=out>.

// Adds `html` to the body, evaluates `f`, removes what was added.
function withHtml(html, f) {
  const d = document.createElement('div');
  d.innerHTML = html;
  document.body.append(d);
  try { return f(); } catch (e) { return 'throws ' + e.name; } finally { d.remove(); }
}
const tag = (v) => v == null ? String(v) : Object.prototype.toString.call(v);

const CASES = [
  // The runner's own element.
  "tag(window.out)", "out === document.getElementById('out')", "'out' in window", "typeof out",
  "Object.prototype.hasOwnProperty.call(window, 'out')",
  "Object.getOwnPropertyDescriptor(window, 'out') === undefined",
  "Object.getOwnPropertyNames(window).includes('out')",
  "Object.keys(window).includes('out')",
  // On the named properties object, between Window.prototype and EventTarget.prototype.
  "tag(Object.getPrototypeOf(Window.prototype))",
  "Object.prototype.hasOwnProperty.call(Object.getPrototypeOf(Window.prototype), 'out')",
  "(() => { const d = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Window.prototype), 'out'); return d && [d.writable, d.enumerable, d.configurable, d.value === out].join(); })()",
  "Object.getOwnPropertyNames(Object.getPrototypeOf(Window.prototype)).join()",
  "err(() => Object.defineProperty(Object.getPrototypeOf(Window.prototype), 'x', { value: 1 }))",
  "err(() => Object.setPrototypeOf(Object.getPrototypeOf(Window.prototype), null))",
  "(() => { const p = Object.getPrototypeOf(Window.prototype); return delete p.out; })()",
  "Object.isExtensible(Object.getPrototypeOf(Window.prototype))",
  // Added and removed elements.
  "withHtml('<span id=nx1>a</span>', () => tag(window.nx1))",
  "withHtml('<span id=nx2>a</span>', () => nx2.textContent)",
  "withHtml('<span id=nx3>a</span>', () => 0) + ',' + typeof window.nx3",
  "typeof nx4",
  "err(() => nx5)",
  // Two or more: an HTMLCollection in tree order, live.
  "withHtml('<b id=dup>1</b><i id=dup>2</i>', () => tag(dup) + ',' + dup.length + ',' + dup[0].tagName + ',' + dup[1].tagName)",
  "withHtml('<b id=dup2>1</b>', () => { const s = dup2; const i = document.createElement('i'); i.id = 'dup2'; document.body.append(i); const r = tag(window.dup2) + ',' + window.dup2.length; i.remove(); return r + ',' + tag(window.dup2); })",
  "withHtml('<b id=dup3>1</b><i id=dup3>2</i>', () => { const c = dup3; c[1].remove(); return c.length; })",
  "withHtml('<b id=dup4>1</b><i id=dup4>2</i>', () => tag(dup4.namedItem('dup4')) + ',' + dup4.item(1).tagName)",
  // Names: only embed, form, img and object (and frames).
  "withHtml('<img name=nimg>', () => tag(window.nimg))",
  "withHtml('<form name=nform></form>', () => tag(window.nform))",
  "withHtml('<object name=nobj></object>', () => tag(window.nobj))",
  "withHtml('<embed name=nemb>', () => tag(window.nemb))",
  "withHtml('<div name=ndiv></div>', () => tag(window.ndiv))",
  "withHtml('<input name=ninput>', () => tag(window.ninput))",
  "withHtml('<a name=nanchor></a>', () => tag(window.nanchor))",
  "withHtml('<meta name=nmeta>', () => tag(window.nmeta))",
  "withHtml('<img name=both id=both>', () => tag(window.both))",
  "withHtml('<img name=mix><span id=mix></span>', () => tag(window.mix) + ',' + window.mix.length)",
  "withHtml('<img name=\"\">', () => '' in window)",
  "withHtml('<span id=\"\"></span>', () => '' in window)",
  // Real window properties win; ids never shadow them.
  "withHtml('<span id=location></span>', () => tag(window.location))",
  "withHtml('<span id=document></span>', () => tag(window.document))",
  "withHtml('<span id=alert></span>', () => typeof alert)",
  "withHtml('<span id=name></span>', () => typeof window.name)",
  "withHtml('<span id=toString></span>', () => typeof window.toString)",
  "withHtml('<span id=addEventListener></span>', () => typeof window.addEventListener)",
  "withHtml('<span id=hasOwnProperty></span>', () => typeof window.hasOwnProperty)",
  "withHtml('<span id=Array></span>', () => typeof Array)",
  // Assignment makes an own property that then shadows; deleting it shows the element again.
  "withHtml('<span id=asg></span>', () => { window.asg = 5; const a = window.asg; delete window.asg; return a + ',' + tag(window.asg); })",
  "withHtml('<span id=nonstr></span>', () => [window[1], window[Symbol.iterator]].map(String).join())",
  // Frames: a named iframe is its window; an iframe's id too.
  "withHtml('<iframe name=fr1></iframe>', () => window.fr1 === document.querySelector('iframe').contentWindow)",
  "withHtml('<iframe id=fr2></iframe>', () => tag(window.fr2))",
  "withHtml('<iframe name=fr3></iframe><span id=fr3></span>', () => window.fr3 === frames[0])",
  // Elements outside the document, in templates or in shadow trees do not count.
  "(() => { const s = document.createElement('span'); s.id = 'detached'; return typeof window.detached; })()",
  "withHtml('<template><span id=intpl></span></template>', () => typeof window.intpl)",
  "withHtml('<div></div>', () => { const h = document.body.lastChild.firstChild.attachShadow({ mode: 'open' }); h.innerHTML = '<span id=inshadow></span>'; return typeof window.inshadow; })",
  // var and function declarations at the top level.
  "withHtml('<span id=declared></span>', () => (0, eval)('var declared; typeof declared'))",
  "withHtml('<span id=fn1></span>', () => (0, eval)('typeof fn1'))",
  // Changing the id.
  "withHtml('<span id=chg1></span>', () => { const s = chg1; s.id = 'chg2'; return typeof window.chg1 + ',' + (window.chg2 === s); })",
  "withHtml('<img name=chg3>', () => { const s = chg3; s.name = 'chg4'; return typeof window.chg3 + ',' + (window.chg4 === s); })",
  "Object.getOwnPropertyNames(Object.getPrototypeOf(Window.prototype)).includes('out')",
  // Child windows by index; Location as an interface.
  "withHtml('<iframe></iframe><iframe></iframe>', () => [window.length, frames[0] === document.querySelectorAll('iframe')[0].contentWindow, window[1] === document.querySelectorAll('iframe')[1].contentWindow, typeof window[2], '1' in window].join())",
  "typeof window[0]",
  "tag(location)", "typeof Location", "Object.getPrototypeOf(location) === Location.prototype", "err(() => new Location())",
  "Object.getOwnPropertyNames(Location.prototype).sort().join()",
  // Strict code assigning to an undeclared name throws; sloppy code makes
  // a global; a named element does not count as declared, so the strict
  // store throws even when one is visible, and sloppy shadows it.
  "(0, eval)('\\'use strict\\'; try { undeclaredStrict = 1; \\'ok\\' } catch (e) { e.name + \\': \\' + e.message }')",
  "typeof undeclaredStrict",
  "(0, eval)('undeclaredSloppy = 2; [undeclaredSloppy, Object.getOwnPropertyDescriptor(window, \\'undeclaredSloppy\\').enumerable].join()')",
  "withHtml('<span id=strictnamed></span>', () => (0, eval)('\\'use strict\\'; try { strictnamed = 3; [strictnamed, tag(Object.getOwnPropertyDescriptor(window, \\'strictnamed\\'))].join() } catch (e) { e.name }'))",
  "withHtml('<span id=sloppynamed></span>', () => (0, eval)('sloppynamed = 4; [sloppynamed, Object.prototype.hasOwnProperty.call(window, \\'sloppynamed\\')].join()'))",
  "(function () { 'use strict'; try { window.viaWindow = 5; return String(window.viaWindow); } catch (e) { return e.name; } })()",
];

function err(f) { try { f(); return 'ok'; } catch (e) { return e.name; } }
