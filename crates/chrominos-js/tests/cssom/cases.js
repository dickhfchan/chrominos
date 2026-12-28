// CSSOM cases for the Chrome oracle (scripts/js-oracle.py cssom): sheets of
// <style> and <link> elements, document.styleSheets, rule lists.

// A connected <style> with `css`, removed again after `f` reads it.
function S(css, f, attrs = {}) {
  const el = document.createElement('style');
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  el.textContent = css;
  document.head.appendChild(el);
  try { return f(el.sheet, el); } finally { el.remove(); }
}
// The cssText of each rule.
const texts = (list) => Array.from(list, (r) => r.cssText);
function err(f) { try { f(); return 'ok'; } catch (e) { return e.name; } }

const CASES = [
  "typeof CSSStyleSheet", "typeof CSSRule", "typeof CSSStyleRule", "typeof CSSMediaRule", "typeof StyleSheetList", "typeof CSSRuleList",
  "CSSRule.STYLE_RULE + ' ' + CSSRule.MEDIA_RULE + ' ' + CSSRule.KEYFRAMES_RULE", "String(document.styleSheets)",
  "document.styleSheets === document.styleSheets", "document.styleSheets.length",
  "document.createElement('style').sheet", "document.createElement('link').sheet",
  "(() => { const l = document.createElement('link'); l.rel = 'stylesheet'; l.href = 'data:text/css,a{}'; document.head.appendChild(l); const s = l.sheet; l.remove(); return s; })()",
  "S('', (s) => String(s))", "S('', (s) => s instanceof CSSStyleSheet && s instanceof StyleSheet)", "S('', (s) => s.type + ' ' + s.href + ' ' + s.title + ' ' + s.disabled)",
  "S('', (s, el) => s.ownerNode === el)", "S('', (s, el) => el.sheet === s)", "S('', (s) => s.ownerRule + ' ' + s.parentStyleSheet)",
  "S('', (s) => s.media.mediaText + '|' + s.media.length, { media: 'screen,  print' })", "S('', (s) => s.title, { title: 'main' })",
  "S('', (s) => document.styleSheets.length > 0 && document.styleSheets[document.styleSheets.length - 1] === s)",
  "S('', (s) => document.styleSheets.item(document.styleSheets.length - 1) === s)",
  "(() => { const el = document.createElement('style'); el.textContent = 'a{}'; document.head.appendChild(el); const s = el.sheet; el.remove(); return [s !== null, el.sheet].join(); })()",
  "S('a { color: red }', (s) => s.cssRules.length)", "S('a { color: red }', (s) => s.cssRules[0].cssText)",
  "S('a{color:red;background:blue}', (s) => s.cssRules[0].cssText)", "S('a, b > c { color: red; }', (s) => s.cssRules[0].selectorText)",
  "S('a { color: red }', (s) => s.cssRules[0].type + ' ' + String(s.cssRules[0]))", "S('a { color: red }', (s) => s.cssRules[0].parentStyleSheet === s)",
  "S('a { color: red }', (s) => s.cssRules[0].style.color)", "S('a { background-color: red }', (s) => s.cssRules[0].style.backgroundColor)",
  "S('a { color: red !important }', (s) => s.cssRules[0].style.getPropertyPriority('color'))", "S('a { margin-top: 5px; color: red }', (s) => s.cssRules[0].style.length)",
  "S('a { color: red }', (s) => s.cssRules[0].style.getPropertyValue('color'))", "S('a { color: red }', (s) => s.cssRules === s.cssRules)",
  "S('a { color: red }', (s) => s.rules.length)", "S('a {} b {} c {}', (s) => texts(s.cssRules).join('|'))",
  "S('/* x */ a { color: red } /* y */', (s) => texts(s.cssRules).join('|'))", "S('a { content: \"}\" } b {}', (s) => s.cssRules.length)",
  "S('@media screen { a { color: red } }', (s) => s.cssRules[0].type + ' ' + s.cssRules[0].media.mediaText + ' ' + s.cssRules[0].cssRules.length)",
  "S('@media screen { a { color: red } }', (s) => s.cssRules[0].cssText)", "S('@media screen { a { color: red } }', (s) => s.cssRules[0].cssRules[0].parentRule === s.cssRules[0])",
  "S('@media screen { a { color: red } }', (s) => s.cssRules[0].conditionText)",
  "S('@keyframes spin { from { opacity: 0 } to { opacity: 1 } }', (s) => s.cssRules[0].type + ' ' + s.cssRules[0].name + ' ' + s.cssRules[0].cssRules.length)",
  "S('@keyframes spin { from { opacity: 0 } to { opacity: 1 } }', (s) => s.cssRules[0].cssRules[1].keyText)",
  "S('@font-face { font-family: X; src: url(x.woff) }', (s) => s.cssRules[0].type)", "S('@supports (display: grid) { a {} }', (s) => s.cssRules[0].type + ' ' + s.cssRules[0].conditionText)",
  "S('@import url(\"x.css\");', (s) => s.cssRules[0].type + ' ' + s.cssRules[0].href)",
  "S('a {}', (s) => s.insertRule('b { color: blue }'))", "S('a {}', (s) => { s.insertRule('b { color: blue }', 1); return texts(s.cssRules).join('|'); })",
  "S('a {}', (s) => { s.insertRule('b { color: blue }'); return s.cssRules[0].selectorText; })", "S('a {}', (s) => err(() => s.insertRule('b {}', 5)))",
  "S('a {}', (s) => err(() => s.insertRule('not a rule')))", "S('a {} b {}', (s) => { s.deleteRule(0); return texts(s.cssRules).join('|'); })",
  "S('a {}', (s) => err(() => s.deleteRule(3)))", "S('a {}', (s) => s.addRule('b', 'color: red'))", "S('a {}', (s) => { s.addRule('b', 'color: red'); return s.cssRules[1].cssText; })",
  "S('a {}', (s) => { s.removeRule(0); return s.cssRules.length; })",
  "S('a { color: red }', (s) => { s.cssRules[0].style.setProperty('color', 'blue'); return s.cssRules[0].cssText; })",
  "S('a { color: red }', (s) => { s.cssRules[0].selectorText = 'b'; return s.cssRules[0].cssText; })",
  "S('a {}', (s, el) => { el.textContent = 'b {} c {}'; return s.cssRules.length; })",
  "S('a {}', (s) => { s.disabled = true; return s.disabled; })",
  "S('a {}', (s) => s.cssRules.item(0) === s.cssRules[0] && s.cssRules.item(5) === null)",
  "typeof document.body.style", "document.body.style instanceof CSSStyleDeclaration", "String(document.body.style)",
  // Two sheets of the same text (their contents shared) keep rules of their own.
  "S('a { color: red } @media print { b {} } c {}', (s) => S('a { color: red } @media print { b {} } c {}', (t) => [s.cssRules[2] === t.cssRules[2], s.cssRules[2] === s.cssRules[2], t.cssRules[0].parentStyleSheet === t, s.cssRules[1].cssRules[0].parentStyleSheet === s].join()))",
  "S('a {} b {} c {}', (s) => S('a {} b {} c {}', (t) => { t.cssRules[1].selectorText = 'x'; t.cssRules[0].style.color = 'red'; return texts(s.cssRules).join('|') + ' / ' + texts(t.cssRules).join('|'); }))",
  "S('a {} b {} c {}', (s) => { const late = s.cssRules[2]; s.deleteRule(0); s.insertRule('z {}', 1); return [texts(s.cssRules).join('|'), s.cssRules[2] === late, s.cssRules.length].join(' '); })",
  "S('a {} b {} c { }', (s) => [s.cssRules.length, Object.keys(s.cssRules).join(), 1 in s.cssRules, 9 in s.cssRules, s.cssRules[9]].join(' '))",
  // Comments between, inside and after rules; in strings; unterminated.
  "S('/* x */ a /* y */ { color: /* z */ red } /* w */ b { margin: 1px /* v */ } /* end', (s) => texts(s.cssRules).join('|'))",
  "S('@media /* m */ print { /* in */ a { color: red } } c { content: \"/* not */\" }', (s) => texts(s.cssRules).join('|'))",
  "S('a{color:red}/*1*/b{color:blue}/*2*//*3*/c{}', (s) => [s.cssRules.length, s.cssRules[1].selectorText, s.cssRules[2].selectorText].join())",
  "S('a {} b {}', (s) => { const out = []; for (const r of s.cssRules) out.push(r.selectorText); return out.join() + ' ' + Array.prototype.indexOf.call(s.cssRules, s.cssRules[1]); })",
  // Cascade layers (CSS Cascade 5 §6.4.3).
  "S('@layer a { p { color: red } b { } }', (s) => { const r = s.cssRules[0]; return [r.type, String(r), r.name, r.cssRules.length, r.cssText, r instanceof CSSGroupingRule, r instanceof CSSConditionRule].join('|'); })",
  "S('@layer { p { color: red } }', (s) => JSON.stringify([s.cssRules[0].name, s.cssRules[0].cssText]))", "S('@layer a.b { }', (s) => s.cssRules[0].name + '|' + s.cssRules[0].cssText)",
  "S('@layer a,  b.c ;', (s) => { const r = s.cssRules[0]; return [r.type, String(r), r.nameList.join('/'), Object.isFrozen(r.nameList), r.cssText, r instanceof CSSGroupingRule, 'cssRules' in r].join('|'); })",
  "S('@layer a { @layer b { p { color: red } } }', (s) => { const r = s.cssRules[0].cssRules[0]; return [r.name, r.parentRule === s.cssRules[0], r.parentStyleSheet === s, s.cssRules[0].cssText].join('|'); })",
  "S('@layer a { }', (s) => { const r = s.cssRules[0]; r.insertRule('p { color: red }'); r.insertRule('b { }', 1); r.deleteRule(0); return r.cssText; })",
  "err(() => new CSSLayerBlockRule())",
  // Inline style (CSSOM §6.7): values read back serialized, names that are
  // not properties are plain.
  "(() => { const div = document.createElement('div'); div.innerHTML = \"<a href='/a' style='color:red;float:left;opacity:.55;'>a</a>\"; const a = div.firstChild; return [a.style.opacity, a.style.cssFloat, a.style.cssText, a.getAttribute('style'), typeof a.style.removeAttribute, 'opacity' in a.style, 'nope' in a.style].join(' | '); })()",
  "(() => { const d = document.createElement('div'); d.style.opacity = '.5'; return d.style.opacity + ' | ' + d.getAttribute('style'); })()",
  "(() => { const d = document.createElement('div'); d.setAttribute('style', 'margin: +1.50px -.5em 0.0px 10px; z-index: +5; line-height: 1.0; content: \".5\"'); return [d.style.margin, d.style.zIndex, d.style.lineHeight, d.style.content].join(' | '); })()",
  "(() => { const d = document.createElement('div'); d.style.width = '010.50px'; d.style.flexGrow = '.250'; d.style.top = '-.5px'; return d.style.cssText; })()",
  "(() => { const d = document.createElement('div'); d.style.setProperty('opacity', '.3', 'important'); return [d.style.opacity, d.style.getPropertyValue('opacity'), d.style.getPropertyPriority('opacity'), d.style.cssText, d.style.removeProperty('opacity'), d.style.cssText, d.hasAttribute('style')].join(' | '); })()",
  "(() => { const d = document.createElement('div'); d.style.foo = 'bar'; return [d.style.foo, d.style.cssText, d.style === d.style, d.style.parentRule].join(' | '); })()",
];


if (typeof module !== 'undefined') module.exports = CASES;
