// -webkit-line-clamp and -webkit-box cases for the Chrome oracle
// (scripts/js-oracle.py clamp): computed values (CSSOM §9) and geometry
// (CSSOM View) of clamping boxes and legacy flexbox (FR-CSS-31), in an
// 800×600 viewport.

document.body.insertAdjacentHTML('beforeend', `
<style>
  #root { position: absolute; left: 0; top: 0; width: 760px; font: 16px/20px Helvetica, Arial, sans-serif; }
  #root div { width: 120px; }
  .clamp { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; }
  .yt { font-size: 16px; line-height: 22px; overflow: hidden; display: block; max-height: 44px; display: box; display: -webkit-box;
        -webkit-box-orient: vertical; text-overflow: ellipsis; white-space: normal; width: 200px; margin: 0; }
  .yt { -webkit-line-clamp: 2; max-height: none; }
  p { margin: 5px 0; }
</style>
<div id=root>
  <div id=c1 class=clamp>aaa bbb ccc ddd eee fff ggg hhh <span id=late>iii jjj</span> kkk</div>
  <div id=c2 class=clamp style="-webkit-line-clamp: 3"><p id=p1>aaa bbb ccc ddd eee fff</p><p id=p2>ccc ddd eee fff ggg hhh iii</p><p id=p3 style="margin: 16px 0">zzz</p></div>
  <div id=c3 class=clamp style="overflow: hidden">aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk</div>
  <div id=c4 class=clamp>short</div>
  <div id=c5 class=clamp style="white-space: nowrap; -webkit-line-clamp: 1">aaa bbb ccc ddd eee fff ggg hhh</div>
  <div id=c6 class=clamp style="-webkit-line-clamp: 1">aaa<br>bbb</div>
  <div id=c7 class=clamp style="height: 100px">aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk</div>
  <div id=c8 class=clamp style="padding: 5px; border: 2px solid">aaa bbb <a href=#x id=link>ccc ddd eee fff ggg</a> hhh iii jjj kkk</div>
  <div id=c9 class=clamp><span id=ib style="display: inline-block; width: 20px; height: 30px"></span> aaa bbb ccc ddd eee fff ggg hhh</div>
  <div id=c10 style="display: -webkit-box; -webkit-line-clamp: 2">aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk</div>
  <div id=c11 style="display: -webkit-inline-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2">aaa bbb ccc ddd eee fff ggg</div>
  <div id=c12 style="display: block; -webkit-box-orient: vertical; -webkit-line-clamp: 2">aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk</div>
  <div id=c13 class=clamp style="-webkit-line-clamp: none">aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk</div>
  <div id=c14 class=clamp style="line-height: 30px; -webkit-line-clamp: 3">aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk lll mmm nnn</div>
  <h3 id=yt class=yt><a id=yta style="display: block"><span id=yts style="white-space: pre-wrap">One two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty</span></a></h3>
  <div id=b1 style="display: -webkit-box; width: 300px; height: 50px; -webkit-box-pack: center; -webkit-box-align: center"><p id=b1a style="margin: 0">xx</p><p id=b1b style="margin: 0; -webkit-box-flex: 1">yy</p></div>
  <div id=b2 style="display: -webkit-box; width: 300px; -webkit-box-pack: justify; -webkit-box-direction: reverse"><p id=b2a style="margin: 0">xx</p><p id=b2b style="margin: 0; -webkit-box-ordinal-group: 1">yy</p><p id=b2c style="margin: 0; -webkit-box-ordinal-group: 2">zz</p></div>
  <div id=b3 style="display: -webkit-box; -webkit-box-orient: vertical; width: 300px; -webkit-box-align: end"><p id=b3a style="margin: 0">xx</p><p id=b3b style="margin: 0">yy</p></div>
  <div id=b4 style="display: -webkit-box; width: 300px"><p id=b4a style="margin: 0; -webkit-box-flex: 1; flex: 0 0 10px; width: 50px">xx</p><p id=b4b style="margin: 0; flex-grow: 1">yy</p><p id=b4c style="margin: 0; -webkit-box-flex: 2">zz</p></div>
  <div id=b5 style="display: -webkit-box; width: 100px"><p id=b5a style="margin: 0; width: 80px; -webkit-box-flex: 1">xx</p><p id=b5b style="margin: 0; width: 80px">yy</p></div>
  <div id=b6 style="display: -webkit-box; width: 300px; height: 50px; -webkit-box-pack: center; -webkit-box-align: center"><span id=b6a>xx</span><span id=b6b style="-webkit-box-flex: 1">yy</span></div>
</div>
`);

const $ = (id) => document.getElementById(id);
const cs = (id, p) => getComputedStyle($(id))[p];
const geo = (id) => { const e = $(id); return [e.offsetLeft, e.offsetTop, e.offsetWidth, e.offsetHeight, e.scrollHeight, e.clientHeight].join(','); };
const at = (x, y) => { const e = document.elementFromPoint(x, y); return e ? e.id || e.nodeName : null; };
const props = ['display', 'webkitLineClamp', 'webkitBoxOrient', 'webkitBoxAlign', 'webkitBoxPack', 'webkitBoxFlex', 'webkitBoxOrdinalGroup', 'webkitBoxDirection'];
const all = (id) => props.map((p) => cs(id, p)).join('|');

var CASES = [
  // Computed values.
  "all('c1')", "all('c10')", "all('c11')", "all('c12')", "all('c13')", "all('yt')", "all('b1')", "all('b1b')", "all('b2c')", "all('b6a')",
  "cs('yta', 'display')", "cs('yts', 'display')", "cs('late', 'display')", "cs('b6b', 'display')", "cs('b2', 'flexDirection')", "cs('b1', 'justifyContent')",
  "cs('root', 'webkitLineClamp')", "getComputedStyle($('c1')).getPropertyValue('-webkit-line-clamp')", "cs('c1', 'WebkitLineClamp')",
  "'webkitLineClamp' in $('c1').style", "'WebkitLineClamp' in $('c1').style", "'lineClamp' in $('c1').style",
  // Invalid values (0, negative, fractional) are dropped; standard
  // `line-clamp` is not supported by Chrome 159.
  "(() => { const d = document.createElement('div'); d.style.cssText = '-webkit-line-clamp: 0'; document.body.append(d); const v = getComputedStyle(d).webkitLineClamp; d.remove(); return v; })()",
  "(() => { const d = document.createElement('div'); d.style.cssText = '-webkit-line-clamp: 4; -webkit-line-clamp: -1'; document.body.append(d); const v = getComputedStyle(d).webkitLineClamp; d.remove(); return v; })()",
  "(() => { const d = document.createElement('div'); d.style.cssText = '-webkit-line-clamp: 4; -webkit-line-clamp: 2.5'; document.body.append(d); const v = getComputedStyle(d).webkitLineClamp; d.remove(); return v; })()",
  "(() => { const d = document.createElement('div'); d.style.cssText = '-webkit-box-orient: block-axis'; document.body.append(d); const v = getComputedStyle(d).webkitBoxOrient; d.remove(); return v; })()",
  "(() => { const d = document.createElement('div'); d.style.cssText = '-webkit-line-clamp: 3'; return d.style.webkitLineClamp; })()",
  // Geometry of clamping boxes.
  "geo('c1')", "geo('c2')", "geo('p1')", "geo('p2')", "geo('p3')", "geo('c3')", "geo('c4')", "geo('c5')", "geo('c6')", "geo('c7')", "geo('c8')", "geo('c9')",
  "geo('c10')", "geo('c11')", "geo('c12')", "geo('c13')", "geo('c14')", "geo('yt')", "geo('yta')",
  "[$('late').offsetTop, $('late').getClientRects().length].join(',')",
  "$('link').getClientRects().length",
  // Lines after the clamp are overflow: hit-tested unless clipped.
  "at(5, $('c1').offsetTop + 50)", "at(5, $('c3').offsetTop + 50)", "at(5, $('c1').offsetTop + 30)",
  // -webkit-box layout: inline children share one anonymous item.
  "geo('b1a')", "geo('b1b')", "geo('b2a')", "geo('b2b')", "geo('b2c')", "geo('b3a')", "geo('b3b')", "geo('b4a')", "geo('b4b')", "geo('b4c')",
  "geo('b5a')", "geo('b5b')", "[$('b6a').offsetLeft, $('b6a').offsetTop, $('b6b').offsetLeft, $('b6b').offsetWidth].join(',')",
];
