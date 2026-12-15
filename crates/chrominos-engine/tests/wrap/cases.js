// Line wrapping around atomic inlines for the Chrome oracle
// (scripts/js-oracle.py wrap, FR-LAYOUT-5): the soft wrap opportunities
// before and after an inline-block follow `white-space` of the box it sits
// in, not its own (CSS Text 3 §5.1), as in a carousel row
// (`ol { white-space: nowrap }` of `li { display: inline-block;
// white-space: normal }` cards) that must stay one line. Each row is
// 300px wide and holds 120px × 30px blocks, so a height of 30 is one line.
// The text is spread by letter-spacing so its width hardly depends on the
// font.

document.body.insertAdjacentHTML('beforeend', `
<style>
  .c { width: 300px; font: 16px/20px sans-serif; }
  .c i { display: inline-block; width: 120px; height: 30px; vertical-align: top; }
  .nw { white-space: nowrap; }
  .n { white-space: normal; }
  .t { letter-spacing: 40px; }
  #m { width: 0; }
  #m > span { display: inline-block; }
</style>
<div class="c nw" id=t1><i class=n></i><i class=n></i><i class=n></i></div>
<div class=c id=t2><i class=nw></i><i class=nw></i><i class=nw></i></div>
<div class=c id=t3><span class=nw><i></i><i></i><i></i></span></div>
<div class="c nw" id=t4><span class=n><i></i><i></i><i></i></span></div>
<div class="c nw" id=t5><span class=t>aaaaa</span><i class=n></i></div>
<div class=c id=t6><span class=t>aaaaa</span><i class=nw></i></div>
<div class="c nw" id=t7><i class=n></i><span class=t>aaaaa</span></div>
<div class=c id=t8><i class=nw></i><span class=t>aaaaa</span></div>
<div class=c id=t9><span class=nw><i></i><i></i></span><i></i></div>
<div class=c id=t10><i></i><span class=nw><i></i><i></i></span></div>
<div class="c nw" id=t11><i class=n></i> <i class=n></i> <i class=n></i></div>
<div class=c id=t12><span class=nw><i class=n></i><i class=n></i><i class=n></i></span></div>
<div class="c nw" id=t13><span class=n><i class=nw></i><i class=nw></i><i class=nw></i></span></div>
<div class="c nw" id=t14><i class=n><i></i><i></i><i></i></i></div>
<div class=c id=m><span id=m1><span class=nw><i></i><i></i></span></span><br><span id=m2><span class=nw><i class=n></i><i class=n></i></span></span><br><span id=m3><i class=nw></i><i class=nw></i></span></div>
`);

const $ = (id) => document.getElementById(id);

var CASES = [
  "$('t1').offsetHeight",
  "$('t2').offsetHeight",
  "$('t3').offsetHeight",
  "$('t4').offsetHeight",
  "$('t5').offsetHeight",
  "$('t6').offsetHeight",
  "$('t7').offsetHeight",
  "$('t8').offsetHeight",
  "$('t9').offsetHeight",
  "$('t10').offsetHeight",
  "$('t11').offsetHeight",
  "$('t12').offsetHeight",
  "$('t13').offsetHeight",
  "$('t14').offsetHeight",
  // min-content widths: where the blocks may part.
  "$('m1').offsetWidth",
  "$('m2').offsetWidth",
  "$('m3').offsetWidth",
];
