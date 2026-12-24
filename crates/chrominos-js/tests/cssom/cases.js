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
  // Feature detection through a declaration's property names (CSSOM §6.7):
  // camel-cased, webkit-cased and dashed attributes are there; other names
  // are ordinary JS properties.
  "['transform', 'transition', 'clipPath', 'cssFloat', 'float', 'WebkitTransform', 'webkitTransform', '-webkit-transform', 'border-top-color', 'MozTransform', 'msTransform', 'oTransform', 'fooBar', '--x', 'undefined'].map((p) => p in document.createElement('div').style).join()",
  "['transform', 'transitionDuration', 'MozTransform', 'fooBar'].map((p) => p in getComputedStyle(document.body)).join()",
  "(() => { const s = document.createElement('div').style; return [typeof s.transform, typeof s.fooBar, typeof s.MozTransform, typeof s.webkitTransform]; })()",
  "(() => { const d = document.createElement('div'); d.style[undefined] = 'x'; d.style.fooBar = 'y'; return [d.getAttribute('style'), d.style.fooBar, d.style.cssText]; })()",
  "(() => { const d = document.createElement('div'); d.style.color = 'red'; return [d.style[0], d.style.length, '0' in d.style, '1' in d.style]; })()",
  "(() => { const d = document.createElement('div'); return d.style === d.style; })()",
  "S('a { color: red }', (s) => ['color' in s.cssRules[0].style, 'fooBar' in s.cssRules[0].style, typeof s.cssRules[0].style.fooBar].join())",
  // A carousel's vendor-prefix lookup, then the transition it animates
  // with: the computed names must be real properties.
  `(() => {
    const probe = document.createElement('div').style, cache = {};
    const getStyle = (n) => {
      if (!cache[n]) {
        let f = n.toLowerCase().replace(/-(.)/g, (_, c) => c.toUpperCase());
        if (f in probe) cache[n] = f;
        else { f = f.charAt(0).toUpperCase() + f.slice(1); for (const p of ['o', 'ms', 'moz', 'webkit']) if (p + f in probe) cache[n] = p + f; }
      }
      return cache[n];
    };
    const ol = document.createElement('ol');
    ol.style[getStyle('transition')] = 'transform 0.46s ease-out';
    ol.style[getStyle('transform')] = 'translateX(-1380px)';
    return [getStyle('transition'), getStyle('transform'), ol.getAttribute('style')];
  })()`,
];

if (typeof module !== 'undefined') module.exports = CASES;
