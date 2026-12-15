// clip-path cases for the Chrome oracle (scripts/js-oracle.py clippath):
// computed values of the basic shapes (CSS Masking 1 §3, CSS Shapes 1
// §3) and hit testing through them, in an 800×600 viewport.

document.body.insertAdjacentHTML('beforeend', `
<style>
  body { margin: 0; }
  .hit { position: absolute; width: 100px; height: 100px; background: #36c; }
  #h1 { left: 0; top: 0; clip-path: circle(50px); }
  #h2 { left: 120px; top: 0; clip-path: circle(0); }
  #h3 { left: 240px; top: 0; clip-path: polygon(0 0, 100% 0, 0 100%); }
  #h4 { left: 360px; top: 0; clip-path: inset(10px 20px round 30px); }
  #h5 { left: 480px; top: 0; clip-path: ellipse(50px 20px at 50% 50%); }
  #h6 { left: 0; top: 120px; clip-path: path('M0 0 L100 0 L100 50 Z'); }
  #h7 { left: 120px; top: 120px; padding: 20px; border: 10px solid; width: 40px; height: 40px; clip-path: circle(30px) content-box; }
  #h8 { left: 240px; top: 120px; clip-path: xywh(10px 10px 30px 30px); }
  #h9 { left: 360px; top: 120px; clip-path: rect(10px 50px 50px 10px round 5px); }
  #h10 { left: 480px; top: 120px; clip-path: circle(0); }
  #h10 > span { position: absolute; left: 0; top: 0; width: 100px; height: 100px; }
  .a-icon-alt { position: absolute; left: auto; top: auto; display: block; width: 100%; height: 100%; overflow: hidden; clip-path: circle(0); white-space: nowrap; }
  #lbl { position: absolute; left: 600px; top: 0; width: 60px; height: 60px; }
</style>
<div class=hit id=h1></div><div class=hit id=h2></div><div class=hit id=h3></div><div class=hit id=h4></div>
<div class=hit id=h5></div><div class=hit id=h6></div><div class=hit id=h7></div><div class=hit id=h8></div>
<div class=hit id=h9></div><div class=hit id=h10><span id=h10s></span></div>
<a id=lbl href=#><i><span class=a-icon-alt id=alt>Next page</span></i></a>
<div id=c></div>
`);

const C = document.getElementById('c');
const cp = (v) => { C.style.clipPath = ''; C.style.clipPath = v; return getComputedStyle(C).clipPath; };
const at = (x, y) => { const e = document.elementFromPoint(x, y); return e ? e.id || e.tagName : null; };

var CASES = [
  "getComputedStyle(C).clipPath",
  "cp('none')",
  "cp('circle(0)')",
  "cp('circle()')",
  "cp('circle(10px)')",
  "cp('circle(50%)')",
  "cp('circle(closest-side)')",
  "cp('circle(farthest-side at left top)')",
  "cp('circle(10px at 20px 30%)')",
  "cp('circle(at right 10px bottom 20%)')",
  "cp('circle(at center)')",
  "cp('circle(at left)')",
  "cp('circle(at top)')",
  "cp('circle(1em at 1em 2em)')",
  "cp('circle(calc(10px + 5%))')",
  "cp('circle(-1px)')",
  "cp('ellipse()')",
  "cp('ellipse(10px 20px)')",
  "cp('ellipse(closest-side farthest-side at 10% 20%)')",
  "cp('ellipse(10px)')",
  "cp('ellipse(at 5px 6px)')",
  "cp('polygon(0 0, 100% 0, 0 100%)')",
  "cp('polygon(evenodd, 0 0, 10px 0, 0 10px)')",
  "cp('polygon(nonzero, 0 0, 10px 0, 0 10px)')",
  "cp('polygon(1em 2em)')",
  "cp('polygon()')",
  "cp('inset(10px)')",
  "cp('inset(10px 20px)')",
  "cp('inset(1px 2px 3px)')",
  "cp('inset(1px 2px 3px 4px)')",
  "cp('inset(1px 1px 1px 1px)')",
  "cp('inset(10% round 5px)')",
  "cp('inset(10px round 5px 10px)')",
  "cp('inset(10px round 5px / 10px)')",
  "cp('inset(10px round 5px 5px 5px 5px / 2px 2px)')",
  "cp('inset(0 round 0)')",
  "cp('xywh(10px 20px 30px 40px)')",
  "cp('xywh(10px 20% 30% 40px round 5px)')",
  "cp('rect(10px 50px 60px 5px)')",
  "cp('rect(auto auto auto auto)')",
  "cp('rect(10px auto 60px 5px round 3px)')",
  "cp('path(\"M0 0 L10 0 L10 10 Z\")')",
  "cp('path(evenodd, \"M 0 0 h 10 v 10 z\")')",
  "cp('path(nonzero, \"M0,0 C10,0 10,10 0,10 Z\")')",
  "cp('path(\"M 0 0 A 5 5 0 0 1 10 10\")')",
  "cp('path(\"\")')",
  "cp('path(\"M 5 5 h 10 v 10 l 3 4 c 1 2 3 4 5 6 s 1 1 2 2 q 1 1 2 2 t 3 3 a 1 2 3 0 1 4 4 z m 1 1 l 2 2\")')",
  "cp('path(\"M5,5L10,10M20 20 30 30\")')",
  "cp('path(\"m 5 5 10 10\")')",
  "cp('path(\"M 0.5 1.25 L 1e2 3\")')",
  "cp('ellipse(closest-side closest-side)')",
  "cp('ellipse(closest-side 10px)')",
  "cp('circle(at 10px)')",
  "cp('circle(at 10px 20px) margin-box')",
  "cp('inset(-10px)')",
  "cp('inset(10px round 0)')",
  "cp('inset(10px round 5px 6px 7px 8px)')",
  "cp('inset(10px round 5px 5px 7px 5px)')",
  "cp('polygon(calc(10px + 1%) 0, 1px 1px)')",
  "cp('rect(10% 20% 30% 40%)')",
  "cp('xywh(0 0 100% 100%)')",
  "cp('circle(10px at 1px 2px 3px)')",
  "cp('circle(at left 10px top 5px)')",
  "cp('circle(at bottom 10px right 5px)')",
  "cp('circle(at 10px bottom)')",
  "cp('CIRCLE(10PX)')",
  "cp('inset(calc(1px + 2px))')",
  "cp('inset(1px) border-box')",
  "cp('ellipse(10px 20px) stroke-box')",
  "cp('circle(10px) border-box')",
  "cp('circle(10px) padding-box')",
  "cp('content-box circle(10px)')",
  "cp('margin-box')",
  "cp('border-box')",
  "cp('fill-box')",
  "cp('stroke-box')",
  "cp('view-box')",
  "cp('url(#foo)')",
  "cp('circle(10px) inset(1px)')",
  "cp('bogus(1px)')",
  "cp('inset(10px) margin-box')",
  "[at(50, 50), at(5, 5), at(95, 95), at(50, 2)]",
  "[at(170, 50), at(121, 1)]",
  "[at(250, 10), at(330, 90), at(260, 50)]",
  "[at(365, 5), at(375, 50), at(410, 50), at(410, 5), at(445, 50)]",
  "[at(530, 50), at(530, 25), at(482, 50)]",
  "[at(90, 130), at(10, 160), at(50, 125)]",
  "[at(185, 185), at(135, 135), at(200, 185)]",
  "[at(255, 135), at(245, 125), at(275, 165)]",
  "[at(375, 135), at(365, 125), at(372, 132)]",
  "[at(530, 170), at(481, 121)]",
  "[at(630, 30), at(601, 1)]",
  "(() => { const r = document.getElementById('alt').getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; })()",
  "getComputedStyle(document.getElementById('alt')).clipPath",
];
