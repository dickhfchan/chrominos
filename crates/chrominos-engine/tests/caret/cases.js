// Caret rectangle cases for the Chrome oracle (scripts/js-oracle.py caret):
// a collapsed range's getBoundingClientRect in editable text that is
// scrolled, stuck (position: sticky) or fixed, against its element's box,
// in an 800×600 viewport (FR-JS-5).

document.body.insertAdjacentHTML('beforeend', `
<style>
  body { margin: 0; font: 16px/20px sans-serif; }
  #sc { height: 300px; overflow: auto; width: 400px; }
  #tall { height: 2000px; }
  #dock { position: sticky; bottom: 0; background: #eee; }
  #fx { position: fixed; left: 500px; top: 100px; width: 200px; }
  #plain { margin-top: 10px; }
</style>
<div id=sc><div id=tall></div><div id=dock><div id=ed contenteditable><p id=edp>hello</p></div></div></div>
<div id=fx contenteditable><p id=fxp>fixed</p></div>
<div id=sc2 style="height:100px;overflow:auto;width:300px"><div style="height:500px"></div><div id=plain contenteditable><p id=plp>plain</p></div></div>
<div style="height:3000px"></div>
`);
document.getElementById('sc').scrollTop = 600;
document.getElementById('sc2').scrollTop = 400;
scrollTo(0, 200);

const R = (r) => [Math.round(r.top), Math.round(r.height)];
const caret = (id, off) => { const t = document.getElementById(id).firstChild; const r = document.createRange(); r.setStart(t, off); r.collapse(true); return R(r.getBoundingClientRect()); };
const box = (id) => R(document.getElementById(id).getBoundingClientRect());

const CASES = [
  "box('edp')",
  "caret('edp', 0)",
  "caret('edp', 3)",
  "caret('edp', 0)[0] === box('edp')[0]",
  "box('fxp')",
  "caret('fxp', 2)",
  "box('plp')",
  "caret('plp', 1)",
  "(() => { const t = document.getElementById('edp').firstChild; getSelection().collapse(t, 2); return R(getSelection().getRangeAt(0).getBoundingClientRect()); })()",
];
