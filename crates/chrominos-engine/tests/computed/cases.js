// getComputedStyle cases for the Chrome oracle (scripts/js-oracle.py
// computed): resolved values from the cascade and layout (CSSOM §9,
// FR-JS-5), in an 800×600 viewport.

document.body.insertAdjacentHTML('beforeend', `
<style>
  #box { position: absolute; left: 10px; top: 20px; width: 300px; height: 300px; color: rgb(10, 20, 30); font-size: 20px; }
  .card { width: 50%; padding: 5%; margin: 1em; border: 3px solid red; background-color: rgba(0, 0, 255, 0.5); }
  .bb { box-sizing: border-box; width: 100px; height: 40px; padding: 10px; border: 2px dashed; }
  .auto { width: 100px; margin: 0 auto; height: 10px; }
  .rel { position: relative; left: 5px; bottom: 10%; height: 20px; }
  .abs { position: absolute; right: 7px; top: 3px; width: 20px; height: 10px; }
  .hidden { display: none; width: 40%; margin-left: 2em; }
  .flex { display: flex; flex-direction: column; justify-content: space-between; align-items: center; }
  .fx { flex: 2 1 30px; order: 3; }
  .text { line-height: 1.5; font-weight: bold; font-style: italic; text-align: center; text-transform: uppercase; white-space: nowrap; text-decoration: underline; }
  .misc { opacity: 0.25; visibility: hidden; z-index: 4; position: relative; overflow: hidden; float: left; pointer-events: none; }
  .fixed { position: fixed; bottom: 0; right: 0; width: 30px; height: 30px; }
  .tf { transform: translate(10px, 5px) scale(2); }
  .nb { border-width: 5px; }
</style>
<div id=box>
  <div id=card class=card><span id=span>text</span></div>
  <div id=bb class=bb></div>
  <div id=auto class=auto></div>
  <div id=rel class=rel><div id=abs class=abs></div></div>
  <div id=hidden class=hidden><p id=hiddenchild></p></div>
  <div id=flex class=flex><div id=fx class=fx></div></div>
  <div id=text class=text>words</div>
  <div id=misc class=misc></div>
  <div id=tf class=tf style="width:10px;height:10px"></div>
  <div id=nb class=nb></div>
  <div id=inl style="color: red; width: 5px">inline</div>
</div>
<div id=fixed class=fixed></div>
`);

const $ = (id) => document.getElementById(id);
const cs = (id, p) => getComputedStyle($(id)).getPropertyValue(p);
const many = (id, ps) => ps.map((p) => cs(id, p)).join('|');

const CASES = [
  // The interface.
  "typeof getComputedStyle", "getComputedStyle($('box')) instanceof CSSStyleDeclaration",
  "(() => { try { getComputedStyle(null); return 'ok'; } catch (e) { return e.name; } })()",
  "(() => { try { getComputedStyle($('box')).color = 'red'; return 'ok'; } catch (e) { return e.name; } })()",
  "(() => { try { getComputedStyle($('box')).setProperty('color', 'red'); return 'ok'; } catch (e) { return e.name; } })()",
  "getComputedStyle($('box')).length > 50", "getComputedStyle($('box')).cssText", "getComputedStyle($('box')).getPropertyPriority('color')",
  "getComputedStyle($('card')).backgroundColor", "getComputedStyle($('misc')).cssFloat", "getComputedStyle($('misc'))['z-index']",
  "getComputedStyle($('box')).getPropertyValue('COLOR')", "getComputedStyle($('box')).getPropertyValue('no-such-thing')",
  // Display and positioning.
  "many('box', ['display', 'position', 'left', 'top', 'right', 'bottom', 'width'])",
  "many('span', ['display', 'width', 'height', 'position', 'top'])",
  "many('rel', ['top', 'bottom', 'left', 'right'])",
  "many('abs', ['top', 'right', 'bottom', 'left'])",
  "many('fixed', ['top', 'right', 'bottom', 'left'])",
  "many('hidden', ['display', 'width', 'margin-left', 'height'])", "many('hiddenchild', ['display', 'width', 'margin-top'])",
  "cs('flex', 'display')", "cs('text', 'display')", "cs('auto', 'display')",
  // Box values.
  "many('card', ['width', 'height', 'padding-top', 'padding-left', 'margin-top', 'margin-left', 'margin-right'])",
  "many('card', ['border-top-width', 'border-top-style', 'border-top-color', 'border-left-color'])",
  "many('bb', ['width', 'height', 'box-sizing', 'border-bottom-style', 'border-bottom-color'])",
  "many('auto', ['margin-left', 'margin-right', 'width'])",
  "many('nb', ['border-top-width', 'border-top-style'])",
  "many('box', ['min-width', 'max-width', 'min-height', 'max-height'])",
  // Inheritance and colours.
  "many('card', ['color', 'font-size'])", "cs('span', 'color')", "cs('inl', 'color')", "cs('inl', 'width')",
  "cs('card', 'background-color')", "cs('box', 'background-color')",
  // Text.
  "many('text', ['line-height', 'font-weight', 'font-style', 'text-align', 'text-transform', 'white-space', 'text-decoration-line'])",
  "many('box', ['line-height', 'font-weight', 'font-style', 'text-align', 'vertical-align'])",
  // Flexbox.
  "many('flex', ['flex-direction', 'flex-wrap', 'justify-content', 'align-items', 'align-content'])",
  "many('fx', ['flex-grow', 'flex-shrink', 'flex-basis', 'order', 'align-self'])",
  // Visual.
  "many('misc', ['opacity', 'visibility', 'z-index', 'overflow', 'overflow-x', 'float', 'pointer-events'])",
  "many('box', ['opacity', 'visibility', 'z-index', 'overflow', 'float', 'transform'])",
  "cs('tf', 'transform')",
  "(() => { const d = document.createElement('div'); d.style.cssText = 'position:absolute;clip:rect(1px, auto, 2em, 3px)'; $('box').append(d); const r = [cs('box', 'clip'), getComputedStyle(d).clip]; d.remove(); return r.join('|'); })()",
  // Liveness: the declaration follows later changes.
  "(() => { const s = getComputedStyle($('auto')); $('auto').style.width = '60px'; const w = s.width; $('auto').style.width = ''; return w + ',' + s.width; })()",
  "(() => { const s = getComputedStyle($('auto')); $('auto').classList.add('hidden'); const d = s.display; $('auto').classList.remove('hidden'); return d + ',' + s.display; })()",
  // Not in the document.
  "(() => { const d = document.createElement('div'); d.style.color = 'red'; const s = getComputedStyle(d); return [s.color, s.display, s.width].join('|'); })()",
  // Shadow trees (CSS Scoping 1): scoped styles, :host, ::slotted,
  // inheritance through the flat tree, :defined, adopted sheets.
  "(() => { const h = document.createElement('div'); h.id = 'sh'; h.style.color = 'rgb(0, 128, 0)'; h.innerHTML = '<span id=lt class=lt>light</span><b slot=s id=lb>b</b><i id=un>u</i>'; const r = h.attachShadow({ mode: 'open' }); r.innerHTML = '<style>:host { padding-left: 7px; } :host(#sh) { padding-top: 3px; } p { margin-left: 11px; } ::slotted(span) { font-weight: 700; } ::slotted(*) { text-decoration: underline; } slot[name=s]::slotted(b) { font-style: italic; } .lt { color: red; }</style><p id=sp>s<slot></slot></p><slot name=s></slot>'; document.body.append(h); const p = r.getElementById ? r.getElementById('sp') : r.querySelector('#sp'); const lt = h.querySelector('#lt'), lb = h.querySelector('#lb'), un = h.querySelector('#un'); const out = [getComputedStyle(h).paddingLeft, getComputedStyle(h).paddingTop, getComputedStyle(p).marginLeft, getComputedStyle(p).color, getComputedStyle(lt).fontWeight, getComputedStyle(lt).color, getComputedStyle(lt).textDecorationLine, getComputedStyle(lb).fontStyle, getComputedStyle(r.querySelector('slot')).display, lt.getBoundingClientRect().width > 0, un.getBoundingClientRect().width]; h.remove(); return out.join('|'); })()",
  "(() => { const st = document.createElement('style'); st.textContent = '#sh2 { padding-left: 5px !important; padding-right: 4px } p { margin-right: 13px }'; document.head.append(st); const h = document.createElement('div'); h.id = 'sh2'; const r = h.attachShadow({ mode: 'open' }); r.innerHTML = '<style>:host { padding-left: 9px !important; padding-right: 8px } </style><p id=q>q</p>'; document.body.append(h); const out = [getComputedStyle(h).paddingLeft, getComputedStyle(h).paddingRight, getComputedStyle(r.querySelector('p')).marginRight]; h.remove(); st.remove(); return out.join('|'); })()",
  "(() => { const h = document.createElement('div'); const r = h.attachShadow({ mode: 'open' }); const s = new CSSStyleSheet(); s.replaceSync('p { color: rgb(1, 2, 3) }'); r.adoptedStyleSheets = [s]; r.innerHTML = '<p>x</p>'; document.body.append(h); const a = getComputedStyle(r.firstChild).color; s.replaceSync('p { color: rgb(4, 5, 6) }'); const b = getComputedStyle(r.firstChild).color; h.remove(); return a + '|' + b; })()",
  "(() => { const st = document.createElement('style'); st.textContent = 'x-und:not(:defined) { display: none } x-und:defined { display: inline-block }'; document.head.append(st); const e = document.createElement('x-und'); document.body.append(e); const a = getComputedStyle(e).display; customElements.define('x-und', class extends HTMLElement {}); const b = getComputedStyle(e).display; e.remove(); st.remove(); return a + '|' + b; })()",
  // A closed popover is display: none (UA sheet); shown, it matches :popover-open.
  "(() => { const p = document.createElement('div'); p.setAttribute('popover', ''); p.style.display = 'block'; const q = document.createElement('span'); q.popover = 'manual'; document.body.append(p, q); const a = [getComputedStyle(p).display, getComputedStyle(q).display]; q.showPopover(); a.push(getComputedStyle(q).display === 'none', q.matches(':popover-open')); q.hidePopover(); a.push(getComputedStyle(q).display); p.remove(); q.remove(); return a.join(); })()",
  // ---- Custom property names are case-sensitive and keep their case through
  // var() (CSS Variables §2): Facebook's Reels cards use --x-flexBasis.
  "(() => { const st = document.createElement('style'); st.textContent = '.cv-row { display: flex; width: 500px } .cv-cell { flex-shrink: 0; flex-basis: var(--x-flexBasis) } .cv-pad { height: 0; width: 100%; padding-top: var(--x-paddingTop) }'; document.head.append(st); const row = document.createElement('div'); row.className = 'cv-row'; row.innerHTML = '<div class=cv-cell style=\"--x-flexBasis: 110px\"><div class=cv-pad style=\"--x-paddingTop: 150%\"></div></div>'; document.body.append(row); const c = row.firstChild, d = c.firstChild; const r = [getComputedStyle(c).flexBasis, c.getBoundingClientRect().width, Math.round(d.getBoundingClientRect().height), getComputedStyle(d).paddingTop]; row.remove(); st.remove(); return r.join(); })()",
  "(() => { const e = document.createElement('div'); e.style.setProperty('--Mixed', '7px'); e.style.setProperty('--mixed', '9px'); e.style.width = 'var(--Mixed)'; e.style.height = 'var(--mixed)'; e.style.position = 'absolute'; document.body.append(e); const b = e.getBoundingClientRect(); const r = [b.width, b.height, getComputedStyle(e).getPropertyValue('--Mixed'), getComputedStyle(e).getPropertyValue('--mixed'), e.style.length]; e.remove(); return r.join(); })()",
  "(() => { const st = document.createElement('style'); st.textContent = '.cv2 { --gapSize: 12px; margin-left: var(--gapSize); margin-right: var(--gapsize, 3px) }'; document.head.append(st); const e = document.createElement('div'); e.className = 'cv2'; document.body.append(e); const c = getComputedStyle(e); const r = [c.marginLeft, c.marginRight]; e.remove(); st.remove(); return r.join(); })()",
  "(() => { const e = document.createElement('div'); e.style.setProperty('--A', '1'); e.style.color = 'red'; const st = document.createElement('style'); st.textContent = '.it { --B: 2; margin-top: 0 }'; document.head.append(st); const r = [[...e.style].join('/'), [...st.sheet.cssRules[0].style].join('/'), typeof e.style[Symbol.iterator], e.style[0]]; st.remove(); return r.join(' '); })()",
  // box-shadow (CSS Backgrounds 3 §6.1): the computed value, and what is not one.
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = 'none'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = '0 1px 2px rgba(0,0,0,.2)'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = '2px 3px'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = 'inset 1px 2px 3px 4px red'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = 'red 1px 2px inset'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = '1em 0.5em 0 -2px #0a0'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = '0 0 0 1px rgb(1 2 3 / 50%), inset 0 -1px 0 blue'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = '1px 2px 3px 4px 5px'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = '1px'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = '1px 2px -3px'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = 'inset inset 1px 2px'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = 'red blue 1px 2px'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = '0 0, 1px 1px 1px'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = '1px 2px red 3px'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = 'none, 1px 1px'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'font-size: 20px; color: rgb(9, 8, 7)'; e.style.boxShadow = '0 0 calc(1px + 2px) currentcolor'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = '-webkit-box-shadow: 1px 2px 3px red; color: blue'; document.body.append(e); const r = getComputedStyle(e).boxShadow; e.remove(); return r; })()",
  "(() => { const st = document.createElement('style'); st.textContent = '.bsx { box-shadow: 2px 2px; color: rgb(0, 128, 0) } .bsy { box-shadow: inherit }'; document.head.append(st); const e = document.createElement('div'); e.className = 'bsx'; e.innerHTML = '<p></p><p class=bsy style=\"color:red\"></p>'; document.body.append(e); const r = [e, e.children[0], e.children[1]].map((x) => getComputedStyle(x).boxShadow).join('|'); e.remove(); st.remove(); return r; })()",
  // Element.checkVisibility (CSSOM View §6).
  "(() => { const d = document.createElement('div'); d.innerHTML = `<p>a</p><p style='display:none'><b>b</b></p><p style='display:contents'><b>c</b></p><p style='visibility:hidden'><b>d</b><b style='visibility:visible'>e</b></p><p style='opacity:0'><b>f</b></p><p style='content-visibility:hidden'><b>g</b></p><p style='width:0;height:0'></p>`; document.body.append(d); const all = [...d.querySelectorAll('*'), document.createElement('i')]; const run = (o) => all.map((e) => +e.checkVisibility(o)).join(''); const r = [run(), run(null), run({ checkOpacity: true }), run({ opacityProperty: true }), run({ checkVisibilityCSS: true }), run({ visibilityProperty: true }), run({ contentVisibilityAuto: true })].join(' '); d.remove(); return r; })()",
  "(() => { const h = document.createElement('div'); h.innerHTML = '<b>x</b><i slot=s>y</i>'; h.attachShadow({ mode: 'open' }).innerHTML = '<p style=\\'display:none\\'><slot name=s></slot></p><slot></slot><u>z</u>'; document.body.append(h); const r = [h.children[0], h.children[1], h.shadowRoot.querySelector('u'), h.shadowRoot.querySelector('p')].map((e) => +e.checkVisibility()).join(''); h.remove(); return r; })()",
  // CSS.supports() and @supports (CSS Conditional 3 §6, §8.1).
  "[CSS.supports.length, typeof CSS.supports, (() => { try { CSS.supports(); return 'ok'; } catch (e) { return e.name; } })()].join('|')",
  "['display: flex', '(display: flex)', 'display: nope', '(display: flex) and (top: 0)', '(display: nope) or (top: 0)', 'not (display: nope)', '(top: 0) and (left: 0) or (right: 0)', 'not (top: 0) and (left: 0)', '((display: nope) or (color: red)) and (top: 0)', '(color: red !important)', '(--x: anything)', '(width: var(--w))', '(no-such: 1)', '(display flex)', 'unknown(x)', '', '  (display:flex)  '].map((c) => +CSS.supports(c)).join('')",
  "['selector(a > b)', 'selector(a, b)', 'selector(a >)', 'selector(:has(> img))', 'selector(:is(a, b))', 'font-format(woff2)', 'font-format(svg)', 'font-tech(variations)', 'font-tech(incremental-patch)'].map((c) => +CSS.supports(c)).join('')",
  "[['display', 'flex'], ['DISPLAY', 'flex'], ['display', 'flex !important'], ['display', ''], ['--x', '1'], ['--X', 'a b'], ['color', 'rgb(1 2 3)'], ['transform', 'translateZ(0)'], ['transform', 'rotateY(180deg)'], ['transform', 'translate3d(1px, 2px)'], ['display', 'flex;']].map(([p, v]) => +CSS.supports(p, v)).join('')",
  "['(padding: env(safe-area-inset-bottom,0))', '(-webkit-touch-callout: none)', '(min-height: 100dvh)', '(top:max(0%))', '(opacity:0)', '(position: sticky)', '(display: grid)', '(gap: 1px)', '(aspect-ratio: 1)', '(inset: 0)', '(color: color-mix(in srgb, red, blue))', '(container-type: inline-size)'].map((c) => +CSS.supports(c)).join('')",
  "(() => { const st = document.createElement('style'); st.textContent = '@supports (display: grid) { #sp { width: 11px } } @supports (display: nope) { #sp { height: 12px } } @supports not (display: nope) { #sp { min-width: 13px } } @supports (-webkit-touch-callout: none) { #sp { max-width: 14px } } @supports selector(a > b) { #sp { min-height: 15px } } @supports (top: 0) and (nope: 1) { #sp { max-height: 16px } } @supports junk { #sp { margin-left: 17px } }'; document.head.append(st); const e = document.createElement('div'); e.id = 'sp'; document.body.append(e); const r = many('sp', ['width', 'height', 'min-width', 'max-width', 'min-height', 'max-height', 'margin-left']); e.remove(); st.remove(); return r; })()",
  "(() => { const st = document.createElement('style'); st.textContent = '@supports (display: grid) { @media (min-width: 1px) { #sp2 { width: 21px } } } @media all { @supports (display: nope) { #sp2 { height: 22px } } }'; document.head.append(st); const e = document.createElement('div'); e.id = 'sp2'; document.body.append(e); const r = many('sp2', ['width', 'height']); e.remove(); st.remove(); return r; })()",
  // 3-D transform functions (CSS Transforms 2 §12): computed as a matrix,
  // matrix3d() when not 2-D.
  ...['translateZ(0)', 'translate(16px) translateZ(0)', 'translate(-50%, -50%) translateZ(0)', 'translate3d(1px, 2px, 3px)', 'translate3d(10%, 0, 0)', 'translateZ(1em)',
    'rotateY(180deg)', 'rotateX(30deg)', 'rotate3d(1, 1, 1, 45deg)', 'rotate3d(0, 0, 1, 30deg)', 'rotate3d(0, 0, 0, 30deg)', 'scaleZ(2)', 'scale3d(2, 3, 4)', 'scale3d(1, 1, 1)',
    'perspective(100px)', 'perspective(100px) translateZ(50px)', 'perspective(none)', 'perspective(0.5px)', 'perspective(0)', 'matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 5, 6, 0, 1)',
    'matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 5, 6, 7, 1)', 'rotate(10deg) rotateY(20deg) translate(5px)',
    'translate3d(1px, 2px)', 'translateZ(10%)', 'translate(1px, 2px, 3px)', 'scale3d(1, 2)', 'perspective(-10px)', 'rotate3d(1, 0, 0)', 'matrix3d(1, 0, 0)', 'translateZ(0) junk(1)', 'scale(150%)',
  ].map((t) => `(() => { const e = document.createElement('div'); e.style.cssText = 'width: 200px; height: 100px; font-size: 10px'; e.style.transform = ${JSON.stringify(t)}; document.body.append(e); const r = getComputedStyle(e).transform; e.remove(); return r; })()`),
  "(() => { const e = document.createElement('div'); e.style.cssText = 'position: absolute; left: 100px; top: 100px; width: 200px; height: 100px; transform: translate(16px) translateZ(0)'; document.body.append(e); const r = e.getBoundingClientRect(); e.remove(); return [r.x, r.y, r.width, r.height].join(','); })()",
  "(() => { const e = document.createElement('div'); e.style.cssText = 'position: absolute; left: 100px; top: 100px; width: 200px; height: 100px; transform: rotateY(180deg)'; document.body.append(e); const r = e.getBoundingClientRect(); e.remove(); return [r.x, r.y, r.width, r.height].join(','); })()",
  // Intrinsic keywords on height and the min/max limits (CSS Sizing 3
  // §3.1): content of three 40×10 inline blocks (min-content 40px,
  // max-content 120px) in a 300px-wide holder.
  ...[
    'width: 50px; min-width: max-content', 'width: 50px; min-width: min-content', 'min-width: fit-content; width: 10px',
    'max-width: min-content', 'max-width: max-content', 'max-width: fit-content', 'width: 250px; max-width: max-content',
    'width: 50px; min-width: max-content; box-sizing: border-box; padding: 0 5px', 'max-width: min-content; box-sizing: border-box; padding: 0 5px; border: 2px solid',
    'height: 100px; height: fit-content', 'height: max-content', 'height: min-content', 'height: 5px; min-height: min-content', 'height: 5px; min-height: max-content',
    'height: 500px; max-height: max-content', 'height: 500px; max-height: fit-content', 'max-height: min-content',
    'position: absolute; max-width: min-content', 'position: absolute; min-width: max-content; width: 1px', 'float: left; max-width: min-content',
    'display: inline-block; max-width: min-content', 'display: inline-block; min-width: max-content; width: 1px',
  ].map((css) => `(() => { const h = document.createElement('div'); h.style.cssText = 'position: relative; width: 300px; font-size: 0'; h.innerHTML = '<div id=kw style="${css}"><span style="display:inline-block;width:40px;height:10px"></span><span style="display:inline-block;width:40px;height:10px"></span><span style="display:inline-block;width:40px;height:10px"></span></div>'; document.body.append(h); const e = h.firstChild; const r = [e.offsetWidth, e.offsetHeight, getComputedStyle(e).minWidth, getComputedStyle(e).maxWidth, getComputedStyle(e).minHeight, getComputedStyle(e).maxHeight].join('|'); h.remove(); return r; })()`),
  ...['min-width: min-content', 'min-width: max-content', 'max-width: min-content', 'flex: 0 0 10px; min-width: max-content', 'flex: 1 1 500px; max-width: fit-content'].map((css) =>
    `(() => { const h = document.createElement('div'); h.style.cssText = 'display: flex; width: 300px; font-size: 0'; h.innerHTML = '<div style="${css}"><span style="display:inline-block;width:40px;height:10px"></span><span style="display:inline-block;width:40px;height:10px"></span><span style="display:inline-block;width:40px;height:10px"></span></div><div style="flex: 1 1 0; height: 10px"></div>'; document.body.append(h); const r = [...h.children].map((e) => e.offsetWidth + 'x' + e.offsetHeight).join(','); h.remove(); return r; })()`),
  ...['max-width: min-content', 'min-width: max-content; width: 10px'].map((css) =>
    `(() => { const h = document.createElement('div'); h.style.cssText = 'display: grid; grid-template-columns: 200px; width: 300px; font-size: 0'; h.innerHTML = '<div style="justify-self: start; ${css}"><span style="display:inline-block;width:40px;height:10px"></span><span style="display:inline-block;width:40px;height:10px"></span><span style="display:inline-block;width:40px;height:10px"></span></div>'; document.body.append(h); const r = h.firstChild.offsetWidth + 'x' + h.firstChild.offsetHeight; h.remove(); return r; })()`),
  // Query containers apply size containment (CSS Conditional 5 §6.1):
  // three 40×10 inline blocks inside, in a 300px-wide holder.
  ...[
    'container-type: inline-size', 'container-type: size', 'container-type: size; height: 30px', 'container-type: size; min-height: 15px',
    'container-type: inline-size; display: inline-block', 'container-type: inline-size; display: inline-block; padding: 0 3px', 'container-type: size; display: inline-block',
    'container-type: inline-size; float: left', 'container-type: inline-size; position: absolute', 'container-type: inline-size; width: max-content',
    'container-type: inline-size; display: flex', 'container-type: size; display: flex', 'container-type: inline-size; width: 70px', 'container-type: normal; display: inline-block',
  ].map((css) => `(() => { const h = document.createElement('div'); h.style.cssText = 'position: relative; width: 300px; font-size: 0'; h.innerHTML = '<div id=cq style="${css}"><span style="display:inline-block;width:40px;height:10px"></span><span style="display:inline-block;width:40px;height:10px"></span><span style="display:inline-block;width:40px;height:10px"></span></div><i style="display:inline-block;width:5px;height:5px"></i>'; document.body.append(h); const e = h.firstChild; const r = [e.offsetWidth, e.offsetHeight, h.offsetHeight, e.scrollWidth, e.scrollHeight].join('|'); h.remove(); return r; })()`),
  ...['container-type: inline-size', 'container-type: inline-size; flex: none', 'container-type: size'].map((css) =>
    `(() => { const h = document.createElement('div'); h.style.cssText = 'display: flex; width: 300px; font-size: 0; align-items: flex-start'; h.innerHTML = '<div style="${css}"><span style="display:inline-block;width:40px;height:10px"></span><span style="display:inline-block;width:40px;height:10px"></span></div><div style="flex: 1 1 0; height: 10px"></div>'; document.body.append(h); const r = [...h.children].map((e) => e.offsetWidth + 'x' + e.offsetHeight).join(','); h.remove(); return r; })()`),
  // object-position (CSS Images 3 §5.6): getComputedStyle's value.
  ...['', 'left top', 'right bottom', 'center', '10px 20%', 'right 10px top 5px', 'left 25% bottom', '1em 2em', 'top', '30% center', 'calc(10% + 4px) 0', 'bottom 10px right', 'inherit', 'bogus', '10px 20px 30px'].map((v) =>
    `(() => { const e = document.createElement('img'); e.style.objectPosition = ${JSON.stringify(v)}; e.style.fontSize = '10px'; document.body.append(e); const r = getComputedStyle(e).objectPosition; e.remove(); return r; })()`),
  // color() (CSS Color 4 §10.1): which forms Chrome accepts.
  ...['color(srgb 1 0 0)', 'color(srgb 100% 0% 0%)', 'color(srgb-linear 0.5 0.2 0)', 'color(display-p3 1 0 0)', 'color(display-p3 1 0 0 / 0.5)', 'color(display-p3 1 0 0 / 50%)', 'color(a98-rgb 0 1 0)', 'color(prophoto-rgb 0.3 0.4 0.5)', 'color(rec2020 0.1 0.9 0.3)', 'color(xyz 0.2 0.3 0.4)', 'color(xyz-d50 0.2 0.3 0.4)', 'color(xyz-d65 0.2 0.3 0.4)', 'color(display-p3 none 0.5 none)', 'color(display-p3 1.5 -0.2 0)', 'color(display-p3 1 0)', 'color(display-p3 1 0 0 0)', 'color(lab 50 20 20)', 'color(oklch 0.5 0.1 20)', 'color(foo 1 0 0)', 'color(display-p3, 1, 0, 0)', 'color(display-p3 1deg 0 0)', 'color(1 0 0)', 'color(display-p3 1 0 0 /)', 'color-mix(in display-p3, red, blue)', 'color-mix(in rec2020, red 30%, blue)', 'color-mix(in a98-rgb, red, blue)', 'color-mix(in prophoto-rgb, red, blue)'].map((v) => `CSS.supports('color', ${JSON.stringify(v)})`),
  // stretch / -webkit-fill-available (CSS Sizing 4 §6.1): a 300×200 holder
  // with 10px padding; the box has 5px margins, 2px borders, 3px padding.
  ...[
    'width: stretch', 'width: -webkit-fill-available', 'display: inline-block; width: stretch', 'display: inline-block; width: -webkit-fill-available',
    'float: left; width: -webkit-fill-available', 'position: absolute; width: -webkit-fill-available', 'position: absolute; left: 20px; width: stretch',
    'display: inline-block; width: stretch; box-sizing: border-box', 'height: stretch', 'height: -webkit-fill-available', 'height: stretch; box-sizing: border-box',
    'display: inline-block; height: -webkit-fill-available', 'position: absolute; height: stretch', 'min-height: stretch', 'max-height: -webkit-fill-available; height: 500px',
    'display: inline-block; min-width: -webkit-fill-available', 'display: inline-block; max-width: stretch; width: 900px', 'width: -moz-available', 'width: fill',
  ].map((css) => `(() => { const h = document.createElement('div'); h.style.cssText = 'position: relative; width: 300px; height: 200px; padding: 10px; font-size: 0'; h.innerHTML = '<div id=st style="margin: 5px; border: 2px solid; padding: 3px; ${css}"><span style="display:inline-block;width:40px;height:10px"></span></div>'; document.body.append(h); const e = h.firstChild; const cs = getComputedStyle(e); const r = [e.offsetWidth, e.offsetHeight, cs.width, cs.height, cs.minWidth, cs.maxWidth, cs.minHeight, cs.maxHeight].join('|'); h.remove(); return r; })()`),
  ...['stretch', '-webkit-fill-available'].map((v) =>
    `(() => { const h = document.createElement('div'); h.style.cssText = 'width: 300px; font-size: 0'; h.innerHTML = '<div style="height: 50px"><div style="height: ${v}; background: red"></div></div><div style="height: auto"><div style="height: ${v}"><span style="display:inline-block;width:5px;height:7px"></span></div></div>'; document.body.append(h); const r = [...h.querySelectorAll('div div')].map((e) => e.offsetHeight).join(','); h.remove(); return r; })()`),
  // stretch on flex and grid items.
  ...[
    ['display: flex', 'width: -webkit-fill-available'], ['display: flex', 'height: -webkit-fill-available'], ['display: flex; flex-direction: column', 'width: stretch'],
    ['display: flex; flex-direction: column', 'height: stretch'], ['display: flex; align-items: flex-start', 'height: stretch'], ['display: grid; grid-template-columns: 100px 1fr', 'width: stretch'],
    ['display: grid; justify-items: start', 'width: -webkit-fill-available'], ['display: grid; align-items: start; height: 120px', 'height: stretch'],
  ].map(([holder, css]) => `(() => { const h = document.createElement('div'); h.style.cssText = 'width: 300px; height: 200px; font-size: 0; ${holder}'; h.innerHTML = '<div style="margin: 5px; border: 2px solid; padding: 3px; ${css}"><span style="display:inline-block;width:40px;height:10px"></span></div><div style="width: 20px; height: 20px"></div>'; document.body.append(h); const r = [...h.children].map((e) => e.offsetWidth + 'x' + e.offsetHeight).join(','); h.remove(); return r; })()`),
  // Column flex items with fixed heights shrink to their content, not to
  // their height (CSS Flexbox 1 §4.5).
  ...['height: 150px', 'height: 150px; padding: 4px', 'height: 150px; min-height: 120px', 'height: 150px; overflow: hidden'].map((css) =>
    `(() => { const h = document.createElement('div'); h.style.cssText = 'display: flex; flex-direction: column; width: 100px; height: 200px; font-size: 0'; h.innerHTML = '<div style="${css}"><span style="display:inline-block;width:5px;height:30px"></span></div><div style="height: 100px"></div>'; document.body.append(h); const r = [...h.children].map((e) => e.offsetHeight).join(','); h.remove(); return r; })()`),
  // Which pseudo-elements and pseudo-classes Chrome knows (selector validity).
  ...['a::before', 'a::after', 'a::marker', 'a::placeholder', 'a::selection', 'a::first-line', 'a::first-letter', 'a::backdrop', 'a::file-selector-button', 'a::cue', 'a::grammar-error', 'a::spelling-error', 'a::target-text', 'a::search-text', 'a::column', 'a::scroll-marker', 'a::scroll-marker-group', 'a::details-content', 'a::picker-icon', 'a::checkmark', 'a::view-transition', 'a::view-transition-group(*)', 'a::view-transition-old(x)', 'a::part(x)', 'a::slotted(a)', 'a::highlight(x)', 'a::picker(select)', 'a::scroll-button(left)', 'a::cue(b)', 'a::-webkit-input-placeholder', 'a::-webkit-scrollbar', 'a::-webkit-scrollbar-thumb', 'a::-webkit-search-cancel-button', 'a::-webkit-inner-spin-button', 'a::-webkit-details-marker', 'a::-webkit-file-upload-button', 'a::-webkit-no-such-thing', 'a::-webkit-media-controls', 'a::-moz-placeholder', 'a::-moz-selection', 'a::-ms-clear', 'a::-ms-input-placeholder', 'a::-internal-autofill-previewed', 'a::no-such', 'a::-webkit-scrollbar-thumb:horizontal', 'a::-webkit-scrollbar-button:decrement', 'a::-webkit-scrollbar:window-inactive', 'a::-webkit-scrollbar-track-piece:start', 'a::-webkit-resizer', 'a::before:hover', 'a::after:focus', 'a::placeholder:hover', 'a::marker:hover', 'a::selection:window-inactive', 'a::first-letter:hover', 'a::-webkit-foo(x)', 'a::foo(x)', 'a:root', 'a:empty', 'a:link', 'a:any-link', 'a:visited', 'a:hover', 'a:active', 'a:focus', 'a:focus-visible', 'a:focus-within', 'a:target', 'a:target-within', 'a:checked', 'a:indeterminate', 'a:default', 'a:disabled', 'a:enabled', 'a:required', 'a:optional', 'a:valid', 'a:invalid', 'a:user-valid', 'a:user-invalid', 'a:in-range', 'a:out-of-range', 'a:read-only', 'a:read-write', 'a:placeholder-shown', 'a:autofill', 'a:-webkit-autofill', 'a:first-child', 'a:last-child', 'a:only-child', 'a:first-of-type', 'a:last-of-type', 'a:only-of-type', 'a:defined', 'a:scope', 'a:host', 'a:fullscreen', 'a:-webkit-full-screen', 'a:modal', 'a:open', 'a:closed', 'a:popover-open', 'a:playing', 'a:paused', 'a:seeking', 'a:buffering', 'a:stalled', 'a:muted', 'a:volume-locked', 'a:picture-in-picture', 'a:blank', 'a:local-link', 'a:current', 'a:past', 'a:future', 'a:has-slotted', 'a:window-inactive', 'a:horizontal', 'a:vertical', 'a:decrement', 'a:increment', 'a:start', 'a:end', 'a:double-button', 'a:single-button', 'a:no-button', 'a:corner-present', 'a:-webkit-drag', 'a:-webkit-any-link', 'a:-moz-focusring', 'a:-moz-placeholder', 'a:-ms-input-placeholder', 'a:-webkit-no-such', 'a:no-such', 'a:xr-overlay', 'a:active-view-transition', 'a:target-current', 'a:autofill', 'a:focus-ring', 'a:state(x)', 'a:not(a)', 'a:is(a)', 'a:where(a)', 'a:has(a)', 'a:nth-child(2)', 'a:nth-last-child(2)', 'a:nth-of-type(2)', 'a:nth-last-of-type(2)', 'a:lang(en)', 'a:dir(ltr)', 'a:host(a)', 'a:host-context(a)', 'a:-webkit-any(a)', 'a:matches(a)', 'a:current(a)', 'a:active-view-transition-type(x)', 'a:heading', 'a:heading(1)', 'a:nth-child(2 of a)', 'a:no-such(a)'].map((v) => `CSS.supports('selector(' + ${JSON.stringify(v)} + ')')`),
  // The same names in a stylesheet rule: does the rule survive (a list
  // with #st) or is it dropped whole?
  ...['a::-webkit-no-such', 'a::-webkit-details-marker', 'a::-webkit-scrollbar-thumb', 'a::-moz-placeholder', 'a::-ms-clear', 'a::no-such', 'a::-webkit-foo(x)', 'a::foo(x)', 'a::-internal-autofill-previewed', 'a::-webkit-scrollbar-thumb:horizontal', 'a:horizontal', 'a:matches(b)', 'a:nth-child(2 of b)', 'a:state(x)', 'a:current', 'a:muted', 'a:only-of-type', 'a:-moz-focusring', 'a::selection:window-inactive', 'a::before:hover', 'a:-webkit-no-such'].map((v) => `(() => { const st = document.createElement('style'); st.textContent = ${JSON.stringify(v)} + ', #st { color: rgb(1, 2, 3) }'; document.head.append(st); const e = document.createElement('div'); e.id = 'st'; document.body.append(e); const r = getComputedStyle(e).color === 'rgb(1, 2, 3)' ? 'kept' : 'dropped'; e.remove(); st.remove(); return r; })()`),
  // What the structural pseudo-classes match: which children of
  // <i>, <b class=x>, <i class=x>, <b class=y>, <i class=x>, <u>.
  ...[':nth-of-type(2)', ':nth-of-type(2n+1)', ':nth-last-of-type(1)', ':nth-last-of-type(odd)', ':only-of-type', ':nth-child(2 of .x)', ':nth-child(odd of .x)', ':nth-last-child(1 of .x)', ':nth-child(2 of .x, .y)', ':not(:nth-of-type(1))', ':is(:nth-child(1 of .y), :only-of-type)'].map((sel) => `(() => { const h = document.createElement('div'); h.innerHTML = '<i></i><b class=x></b><i class=x></i><b class=y></b><i class=x></i><u></u>'; document.body.append(h); const r = [...h.children].map((e, i) => e.matches(${JSON.stringify(sel)}) ? i : '').join(''); h.remove(); return r; })()`),
  // Where background-clip's text is accepted.
  ...[['background-clip', 'text'], ['-webkit-background-clip', 'text'], ['background-clip', 'text, border-box'], ['background-clip', 'padding-box, text'], ['background-origin', 'text'], ['background', 'red text'], ['background', 'linear-gradient(red, blue) text'], ['background', 'url(a.png) padding-box text'], ['-webkit-background-clip', 'content-box']].map(([p, v]) => `CSS.supports(${JSON.stringify(p)}, ${JSON.stringify(v)})`),
  // Misnested formatting elements (HTML §13.2.6.4.7, the adoption agency
  // and reconstruction): the tree as innerHTML and as a parsed document.
  ...['<b><i>x</b>y</i>z', '<p><b>x<p>y', '<a>1<p>2</a>3', '<b>1<div>2</b>3</div>4', '<a href=x>1<a>2', '<b><b><b><b>x</b></b></b></b>', '<b>1<table><tbody><tr><td>2</b>3</td></tr></tbody></table>4', '<i>1<b>2<div>3</i>4</b>5</div>6', '<div><b>x</div>y', '<nobr>a<nobr>b', '<font color=red><p>x</font>y', '<b id=1><p>x</b><p>y', '<em>a<strong>b<p>c</em>d</strong>e', '<u><div><div><div><div><div>x</u>y', '<a><div><a>x</a></div></a>', '<b>1<span>2</b>3</span>4', '<b><p>a</b>b<b>c</p>d', '<s><s><s><s><p>x</p>'].flatMap((src) => [
    `(() => { const d = document.createElement('div'); d.innerHTML = ${JSON.stringify(src)}; return d.innerHTML; })()`,
    `new DOMParser().parseFromString(${JSON.stringify(src)}, 'text/html').body.innerHTML`,
  ]),
  // Foster parenting (HTML §13.2.6.1, "in table" and "in table text"):
  // content that is not table content goes before the table.
  ...['<table>x<tr><td>y</td></tr></table>', '<table><div>a</div><tr><td>b</table>', '<table><tr>hello<td>c</td></tr></table>', '<table> <tr> <td>1</td> </tr> </table>', '<p>a<table>b<b>c</b>d<tr><td>e</table>', '<table><b><tr><td>x</td></tr></b></table>', '<table><form><tr><td>f</td></tr></form></table>', '<table><input type=hidden><input type=text><tr><td>i</table>', '<table><tbody>t<tr>u<td>v</td></tr></tbody></table>', '<b>1<table>2<tr><td>3</b>4</table>5', '<table><span>s</span>z<td>w</table>', '<div><table>x</table></div>', '<table><style>q{}</style><script>0</script><tr><td>k</table>', '<table><a href=x>link<tr><td>c</td></tr></a></table>'].flatMap((src) => [
    `(() => { const d = document.createElement('div'); d.innerHTML = ${JSON.stringify(src)}; return d.innerHTML; })()`,
    `new DOMParser().parseFromString(${JSON.stringify(src)}, 'text/html').body.innerHTML`,
  ]),
];
