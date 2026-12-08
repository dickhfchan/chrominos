// Grid layout cases for the Chrome oracle (scripts/js-oracle.py grid):
// CSS Grid Layout 1 (SRS FR-LAYOUT-12, ADR-0017). Each case builds a grid
// and reports every item's border box relative to the grid's content box,
// to a tenth of a pixel. Items are sized without text where the case is
// not about text, so the results do not depend on font metrics.

const host = document.createElement('div');
host.style.cssText = 'position:absolute;left:0;top:0;width:800px';
document.body.append(host);

function grid(gridCss, items, itemCss = '') {
  host.innerHTML = `<style>#g{display:grid;${gridCss}} #g>*{${itemCss}}</style><div id=g>${items}</div>`;
  const g = host.firstElementChild.nextElementSibling;
  const gr = g.getBoundingClientRect();
  const cs = getComputedStyle(g);
  const ox = gr.x + parseFloat(cs.borderLeftWidth) + parseFloat(cs.paddingLeft);
  const oy = gr.y + parseFloat(cs.borderTopWidth) + parseFloat(cs.paddingTop);
  const f = (v) => String(Math.round(v * 10) / 10);
  const kids = [...g.children].map((c) => {
    const r = c.getBoundingClientRect();
    return [r.x - ox, r.y - oy, r.width, r.height].map(f).join(',');
  });
  return [f(gr.width), f(gr.height)].join('x') + ' ' + kids.join(' ');
}
const n = (k, css = '') => Array.from({ length: k }, () => `<div style="${css}"></div>`).join('');

const CASES = [
  // Fixed, fr and minmax tracks with gaps.
  "grid('grid-template-columns:100px 1fr 2fr minmax(50px,80px);gap:4px 6px;width:500px', n(6), 'height:20px')",
  "grid('grid-template-columns:1fr 1fr 1fr;width:301px', n(3), 'height:10px')",
  "grid('grid-template-columns:minmax(84px,1fr) repeat(13,36px) minmax(0,1fr);width:760px', '<div style=\"grid-column:2/-2;height:20px\"></div><div style=\"grid-column:span 2/-1;height:10px\"></div>')",
  "grid('grid-template-columns:minmax(84px,1fr) repeat(13,36px) minmax(0,1fr);width:500px', '<div style=\"grid-column:2/-2;height:20px\"></div>')",
  // fr below its base: minmax(0,1fr) vs 1fr (auto minimum).
  "grid('grid-template-columns:1fr 1fr;width:200px', '<div><div style=\"width:150px;height:5px\"></div></div><div style=\"height:5px\"></div>')",
  "grid('grid-template-columns:minmax(0,1fr) minmax(0,1fr);width:200px', '<div><div style=\"width:150px;height:5px\"></div></div><div style=\"height:5px\"></div>')",
  // Placement: lines, negative lines, spans, auto-placement around them.
  "grid('grid-template-columns:repeat(6,50px);grid-auto-rows:18px;gap:2px', '<div style=\"grid-column:2/-2\"></div><div></div><div style=\"grid-column:span 2;grid-row:span 2\"></div><div style=\"grid-column:6;grid-row:1/3\"></div><div></div><div></div><div></div>')",
  "grid('grid-template-columns:repeat(3,40px);grid-auto-rows:10px', '<div style=\"grid-column:-1\"></div><div style=\"grid-row:2\"></div><div style=\"grid-row:2\"></div><div></div>')",
  "grid('grid-template-columns:repeat(3,40px);grid-auto-rows:10px;grid-auto-columns:15px', '<div style=\"grid-column:5\"></div><div style=\"grid-column:-5\"></div><div></div>')",
  "grid('grid-template-columns:40px 40px;grid-auto-rows:10px', '<div style=\"grid-column:3/1\"></div><div style=\"grid-column:2/2\"></div>')",
  // Areas and named lines.
  "grid('grid-template:\"h h h\" 20px \"n m m\" 40px \"n f f\" auto / 80px 1fr 120px;width:400px', '<div style=\"grid-area:h\"></div><div style=\"grid-area:n\"></div><div style=\"grid-area:m\"></div><div style=\"grid-area:f;height:12px\"></div>')",
  "grid('grid-template-columns:[a] 50px [b c] 60px [d] 70px [e];grid-auto-rows:10px', '<div style=\"grid-column:b/e\"></div><div style=\"grid-column:a/d\"></div><div style=\"grid-column:c\"></div><div style=\"grid-column:x\"></div>')",
  "grid('grid-template-columns:repeat(3,[col] 30px);grid-auto-rows:10px', '<div style=\"grid-column:col 2/span col 1\"></div><div style=\"grid-column:col -1\"></div>')",
  // Flow: column, dense.
  "grid('grid-template-rows:repeat(3,16px);grid-auto-flow:column;grid-auto-columns:40px;gap:2px', n(7))",
  "grid('grid-template-columns:repeat(4,40px);grid-auto-flow:row dense;grid-auto-rows:16px;gap:2px', '<div style=\"grid-column:span 3\"></div><div style=\"grid-column:span 3\"></div><div></div><div></div><div></div>')",
  "grid('grid-template-columns:repeat(4,40px);grid-auto-rows:16px', '<div style=\"grid-column:span 3\"></div><div style=\"grid-column:span 3\"></div><div></div><div></div><div></div>')",
  // auto-fill and auto-fit.
  "grid('grid-template-columns:repeat(auto-fill,minmax(70px,1fr));width:330px;gap:5px;grid-auto-rows:14px', n(5))",
  "grid('grid-template-columns:repeat(auto-fit,minmax(70px,1fr));width:330px;gap:5px;grid-auto-rows:14px', n(2))",
  "grid('grid-template-columns:repeat(auto-fill,100px);width:350px;grid-auto-rows:14px', n(2))",
  // Intrinsic tracks.
  "grid('grid-template-columns:auto auto;width:400px', '<div style=\"width:50px;height:10px\"></div><div style=\"width:100px;height:20px\"></div>')",
  "grid('grid-template-columns:min-content max-content 1fr;width:400px', '<div><span style=\"display:inline-block;width:40px;height:5px\"></span> <span style=\"display:inline-block;width:60px;height:5px\"></span></div><div><span style=\"display:inline-block;width:40px;height:5px\"></span> <span style=\"display:inline-block;width:60px;height:5px\"></span></div><div></div>')",
  "grid('grid-template-columns:fit-content(80px) fit-content(300px) 1fr;width:400px', '<div><div style=\"width:200px;height:5px\"></div></div><div><div style=\"width:120px;height:5px\"></div></div><div></div>')",
  "grid('grid-template-columns:auto 1fr auto;width:400px', '<div style=\"grid-column:1/3\"><div style=\"width:250px;height:5px\"></div></div><div style=\"width:30px;height:5px\"></div>')",
  "grid('grid-template-columns:100px 100px;grid-template-rows:auto 1fr;height:200px', '<div style=\"height:30px\"></div><div style=\"height:50px\"></div><div></div>')",
  "grid('grid-template-columns:repeat(2,minmax(auto,60px))', '<div><div style=\"width:100px;height:5px\"></div></div><div style=\"height:5px\"></div>')",
  // Rows: auto rows by content; spanning items.
  "grid('grid-template-columns:50px 50px', '<div style=\"height:30px\"></div><div style=\"height:10px\"></div><div style=\"grid-column:span 2;height:25px\"></div>')",
  "grid('grid-template-columns:50px 50px', '<div style=\"grid-row:span 2;height:60px\"></div><div style=\"height:10px\"></div><div style=\"height:10px\"></div>')",
  "grid('grid-template-rows:20px 1fr 2fr;height:200px;grid-template-columns:30px', n(3))",
  "grid('grid-template-rows:1fr 2fr;min-height:90px;grid-template-columns:30px', n(2))",
  // Alignment of items.
  "grid('grid-template-columns:repeat(3,60px);grid-template-rows:50px 50px;justify-items:center;align-items:center', n(3, 'width:30px;height:20px'))",
  "grid('grid-template-columns:100px;grid-template-rows:60px', '<div style=\"justify-self:end;align-self:end;width:30px;height:20px\"></div>')",
  "grid('grid-template-columns:100px;grid-template-rows:60px', '<div style=\"margin:auto;width:30px;height:20px\"></div>')",
  "grid('grid-template-columns:100px;grid-template-rows:60px', '<div style=\"margin:5px 10px\"></div>')",
  "grid('grid-template-columns:100px;grid-template-rows:60px', '<div style=\"justify-self:start;align-self:start\"><div style=\"width:40px;height:7px\"></div></div>')",
  "grid('grid-template-columns:100px;grid-template-rows:60px', '<img width=20 height=10>')",
  "grid('grid-template-columns:100px 100px;grid-template-rows:60px', '<div style=\"width:50%;height:50%\"></div><div style=\"padding:10%\"></div>')",
  // Alignment of tracks.
  "grid('grid-template-columns:repeat(3,60px);grid-template-rows:50px 50px;justify-content:space-between;align-content:end;height:140px;width:300px', n(6))",
  "grid('grid-template-columns:repeat(2,60px);justify-content:center;width:300px;grid-auto-rows:10px', n(2))",
  "grid('grid-template-columns:repeat(2,60px);justify-content:space-evenly;width:300px;grid-auto-rows:10px', n(2))",
  "grid('grid-template-columns:auto auto;width:300px;justify-content:start', '<div style=\"width:50px;height:5px\"></div><div style=\"width:20px;height:5px\"></div>')",
  "grid('grid-template-columns:auto auto;width:300px', '<div style=\"width:50px;height:5px\"></div><div style=\"width:20px;height:5px\"></div>')",
  // The grid itself: padding, border, inline-grid, order, absolute children.
  "grid('grid-template-columns:50px 50px;padding:10px;border:3px solid;width:200px;column-gap:10%', n(2, 'height:10px'))",
  "grid('grid-template-columns:50px 50px;display:inline-grid;column-gap:5px', n(3, 'height:10px'))",
  "grid('grid-template-columns:30px auto;display:inline-grid', '<div style=\"height:5px\"></div><div style=\"width:70px;height:5px\"></div>')",
  "grid('grid-template-columns:repeat(3,30px);grid-auto-rows:10px', '<div style=\"order:2\"></div><div></div><div style=\"order:-1\"></div>')",
  "grid('grid-template-columns:repeat(3,30px);grid-auto-rows:10px;position:relative', '<div></div><div style=\"position:absolute;right:0;top:0;width:5px;height:5px\"></div><div></div>')",
  "grid('grid-template-columns:repeat(2,30px);grid-auto-rows:10px', '<div></div>text<span>span</span>')",
  "grid('grid:auto-flow 12px / 40px 50px', n(3))",
  "grid('grid:20px 30px / auto-flow 25px', n(3))",
  "grid('grid-template-columns:40px 40px;place-items:end center;grid-auto-rows:30px', n(2, 'width:10px;height:10px'))",
];
