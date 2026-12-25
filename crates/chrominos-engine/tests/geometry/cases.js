// Geometry cases for the Chrome oracle (scripts/js-oracle.py geometry):
// CSSOM View's getBoundingClientRect, getClientRects, offset*, client*,
// scroll* and elementFromPoint (FR-JS-5), in an 800×600 viewport.

document.body.insertAdjacentHTML('beforeend', `
<style>
  #fx { position: absolute; left: 10px; top: 20px; width: 300px; }
  .b { width: 100px; height: 50px; padding: 5px; border: 2px solid; margin: 3px; }
  #rel { position: relative; left: 7px; top: 9px; height: 12px; }
  #scroller { width: 100px; height: 60px; overflow: hidden; border: 1px solid; padding: 2px; }
  #inner { height: 200px; width: 150px; }
  .hide { display: none; }
  #fixed { position: fixed; right: 0; bottom: 0; width: 40px; height: 30px; }
  #t { border-spacing: 0; border: 3px solid; }
  #t td { padding: 4px; }
  #intd { width: 30px; height: 10px; }
  #pct { position: absolute; left: 0; top: 400px; width: 200px; height: 100px; }
  #pct > div { position: absolute; top: 25%; left: 50%; width: 10%; height: 10%; }
</style>
<div id=fx>
  <div id=a class=b></div>
  <div id=rel><span id=ib style="display:inline-block;width:20px;height:10px"></span></div>
  <div id=scroller><div id=inner></div></div>
  <div id=none class=hide><p id=nonechild></p></div>
  <table id=t><tr><td id=td><div id=intd></div></td></tr></table>
  <img id=img width=40 height=20 style="display:block">
</div>
<div id=fixed></div>
<div id=pct><div id=pctchild></div></div>
`);

const $ = (id) => document.getElementById(id);
// A rectangle as whole pixels (x, y, width, height).
const R = (r) => [r.x, r.y, r.width, r.height].map(Math.round).join(',');
const box = (id) => R($(id).getBoundingClientRect());
const offs = (id) => { const e = $(id); return [e.offsetLeft, e.offsetTop, e.offsetWidth, e.offsetHeight].join(','); };
const cli = (id) => { const e = $(id); return [e.clientLeft, e.clientTop, e.clientWidth, e.clientHeight].join(','); };
const scr = (id) => { const e = $(id); return [e.scrollLeft, e.scrollTop, e.scrollWidth, e.scrollHeight].join(','); };
const parentOf = (id) => { const p = $(id).offsetParent; return p ? p.id || p.nodeName : 'null'; };
const at = (x, y) => { const e = document.elementFromPoint(x, y); return e ? e.id || e.nodeName : 'null'; };

const CASES = [
  // Members and their interfaces.
  "typeof Element.prototype.getBoundingClientRect", "'offsetWidth' in HTMLElement.prototype", "'offsetWidth' in Element.prototype",
  "'clientWidth' in Element.prototype", "'scrollTop' in Element.prototype", "typeof document.elementFromPoint",
  "typeof Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetTop').get",
  "$('a').getBoundingClientRect() instanceof DOMRect",
  // Boxes.
  "box('fx')", "box('a')", "box('rel')", "box('ib')", "box('scroller')", "box('inner')", "box('td')", "box('intd')", "box('t')",
  "box('img')", "box('fixed')", "box('pctchild')", "box('none')", "box('nonechild')",
  "$('a').getClientRects().length", "$('none').getClientRects().length", "R($('a').getClientRects()[0])",
  // (The body's own box is left out: the runner's empty <pre> collapses
  // its margins through, which the engine places differently, SRS
  // FR-LAYOUT-3.)
  "R(document.documentElement.getBoundingClientRect())",
  // offset*.
  "parentOf('a')", "parentOf('fx')", "parentOf('ib')", "parentOf('intd')", "parentOf('td')", "parentOf('fixed')", "parentOf('none')",
  "parentOf('pctchild')", "document.body.offsetParent", "document.documentElement.offsetParent",
  "offs('fx')", "offs('a')", "offs('rel')", "offs('ib')", "offs('inner')", "offs('intd')", "offs('td')", "offs('fixed')", "offs('pctchild')",
  "offs('none')", "[document.body.offsetLeft, document.body.offsetTop].join(',')",
  // client* and scroll*.
  "cli('a')", "cli('scroller')", "cli('t')", "cli('ib')", "cli('none')", "scr('a')", "scr('scroller')", "scr('inner')",
  "[document.documentElement.clientWidth, document.documentElement.clientHeight].join(',')",
  "[scrollX, scrollY, pageXOffset, pageYOffset].join(',')",
  // Hit testing.
  "at(30, 40)", "at(25, 120)", "at(780, 590)", "at(5, 5)", "at(-1, 5)", "at(900, 5)", "at(125, 435)",
  // Scrolling by script: clamped to the range, moving the client boxes
  // inside but no offset*; only scroll containers scroll.
  "(() => { const s = $('scroller'); s.scrollTop = 30; const r = [s.scrollTop, box('inner'), offs('inner'), at(20, 110)].join('|'); s.scrollTop = 0; return r; })()",
  "(() => { const s = $('scroller'); s.scrollTop = 1000; s.scrollLeft = 1000; const r = scr('scroller'); s.scrollTop = s.scrollLeft = 0; return r; })()",
  "(() => { const s = $('scroller'); s.scrollTop = -5; return scr('scroller'); })()",
  "(() => { const s = $('scroller'); s.scrollTo({ top: 10 }); s.scrollBy(3, 5); const r = scr('scroller'); s.scrollTo(0, 0); return r; })()",
  "(() => { const s = $('scroller'); s.scroll(7, 8); const r = scr('scroller') + '|' + box('inner'); s.scrollTo(0, 0); return r; })()",
  "(() => { $('a').scrollTop = 10; return $('a').scrollTop; })()",
  // Layout follows changes to the document.
  "(() => { const e = $('a'); e.style.width = '120px'; const w = e.offsetWidth; e.style.width = ''; return w + ',' + e.offsetWidth; })()",
  "(() => { const d = document.createElement('div'); d.style.cssText = 'width:33px;height:44px'; $('fx').appendChild(d); const r = R(d.getBoundingClientRect()); d.remove(); return r + '|' + d.offsetWidth; })()",
  "(() => { const s = document.createElement('style'); s.textContent = '#a { height: 80px }'; document.head.appendChild(s); const h = $('a').offsetHeight; s.remove(); return h + ',' + $('a').offsetHeight; })()",
  "(() => { $('a').classList.add('hide'); const w = $('a').offsetWidth; $('a').classList.remove('hide'); return w; })()",
  // Reverse flex directions keep each item's margins on their own sides
  // (CSS Flexbox 1 §5.1: only the main-start and main-end edges swap).
  "(() => { const h = document.createElement('div'); h.style.cssText = 'position:absolute;left:0;top:0;width:652px;display:flex;flex-direction:row-reverse'; h.innerHTML = '<div style=\"width:100px;height:10px;margin-left:20px;margin-right:5px\"></div><div style=\"width:100px;height:10px;margin-right:30px\"></div><div style=\"flex:1;height:10px;margin-left:7px\"></div>'; document.body.appendChild(h); const r = [...h.children].map(c => { const b = c.getBoundingClientRect(); return b.x + ',' + b.width; }).join('|'); h.remove(); return r; })()",
  "(() => { const h = document.createElement('div'); h.style.cssText = 'position:absolute;left:0;top:0;width:200px;height:300px;display:flex;flex-direction:column-reverse'; h.innerHTML = '<div style=\"height:50px;margin-top:20px;margin-bottom:5px\"></div><div style=\"height:50px;margin-bottom:30px\"></div><div style=\"height:20px;margin-top:auto\"></div>'; document.body.appendChild(h); const r = [...h.children].map(c => { const b = c.getBoundingClientRect(); return b.y + ',' + b.height; }).join('|'); h.remove(); return r; })()",
  "(() => { const h = document.createElement('div'); h.style.cssText = 'position:absolute;left:0;top:0;width:300px;display:flex;flex-direction:row-reverse'; h.innerHTML = '<div style=\"width:50px;height:10px;margin-left:auto\"></div><div style=\"width:50px;height:10px\"></div>'; document.body.appendChild(h); const r = [...h.children].map(c => c.getBoundingClientRect().x).join('|'); h.remove(); return r; })()",
  "(() => { const h = document.createElement('div'); h.style.cssText = 'position:absolute;left:0;top:0;width:120px;height:100px;display:flex;flex-wrap:wrap-reverse;align-content:flex-start'; h.innerHTML = '<div style=\"width:100px;height:20px;margin-top:4px;margin-bottom:9px\"></div><div style=\"width:100px;height:20px;margin-top:3px\"></div>'; document.body.appendChild(h); const r = [...h.children].map(c => c.getBoundingClientRect().y).join('|'); h.remove(); return r; })()",
  // A block inside an inline element takes percentage heights from the
  // nearest block container, not from the inline (CSS 2 §10.5).
  "(() => { const h = document.createElement('div'); h.style.cssText = 'position:absolute;left:0;top:0;width:300px;height:200px'; h.innerHTML = '<span><div data-m style=\"height:100%\">x</div></span>'; document.body.appendChild(h); const r = [...h.querySelectorAll('[data-m]')].map((e) => Math.round(e.getBoundingClientRect().height)).join(','); h.remove(); return r; })()",
  "(() => { const h = document.createElement('div'); h.style.cssText = 'position:absolute;left:0;top:0;width:300px;height:200px'; h.innerHTML = '<span><b><div data-m style=\"height:50%;min-height:10%\">x</div></b></span>'; document.body.appendChild(h); const r = [...h.querySelectorAll('[data-m]')].map((e) => Math.round(e.getBoundingClientRect().height)).join(','); h.remove(); return r; })()",
  "(() => { const h = document.createElement('div'); h.style.cssText = 'position:absolute;left:0;top:0;width:300px;height:200px'; h.innerHTML = '<div style=\"float:left;height:100%;width:100px\"><span><div data-m style=\"height:100%\"><div data-m style=\"height:50%\"></div></div></span></div>'; document.body.appendChild(h); const r = [...h.querySelectorAll('[data-m]')].map((e) => Math.round(e.getBoundingClientRect().height)).join(','); h.remove(); return r; })()",
  "(() => { const h = document.createElement('div'); h.style.cssText = 'position:absolute;left:0;top:0;width:300px;height:200px'; h.innerHTML = '<span style=\"display:inline-block\"><div data-m style=\"height:100%\">x</div></span>'; document.body.appendChild(h); const r = [...h.querySelectorAll('[data-m]')].map((e) => Math.round(e.getBoundingClientRect().height)).join(','); h.remove(); return r; })()",
  "(() => { const h = document.createElement('div'); h.style.cssText = 'position:absolute;left:0;top:0;width:300px;height:200px'; h.innerHTML = 'text <div data-m style=\"height:25%\"></div> more <span><div data-m style=\"max-height:10%;height:150px\"></div></span>'; document.body.appendChild(h); const r = [...h.querySelectorAll('[data-m]')].map((e) => Math.round(e.getBoundingClientRect().height)).join(','); h.remove(); return r; })()",
  "(() => { const h = document.createElement('div'); h.style.cssText = 'position:absolute;left:0;top:0;width:300px;height:200px'; h.innerHTML = '<div><span><div data-m style=\"height:100%\">x</div></span></div>'; document.body.appendChild(h); const r = [...h.querySelectorAll('[data-m]')].map((e) => Math.round(e.getBoundingClientRect().height)).join(','); h.remove(); return r; })()",
];
