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
  // Liveness: the declaration follows later changes.
  "(() => { const s = getComputedStyle($('auto')); $('auto').style.width = '60px'; const w = s.width; $('auto').style.width = ''; return w + ',' + s.width; })()",
  "(() => { const s = getComputedStyle($('auto')); $('auto').classList.add('hidden'); const d = s.display; $('auto').classList.remove('hidden'); return d + ',' + s.display; })()",
  // Not in the document.
  "(() => { const d = document.createElement('div'); d.style.color = 'red'; const s = getComputedStyle(d); return [s.color, s.display, s.width].join('|'); })()",
];
