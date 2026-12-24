// Emoji metrics for the Chrome oracle (scripts/js-oracle.py emoji): the
// advances and line heights colour emoji get from the emoji font
// (FR-TEXT-7), in an 800×600 viewport. macOS (Apple Color Emoji).

document.body.insertAdjacentHTML('beforeend', `
<style>
  #root { position: absolute; left: 0; top: 0; font: 16px Helvetica, Arial, sans-serif; white-space: nowrap; }
  #root div { position: absolute; left: 0; top: 0; }
</style>
<div id=root><div id=d></div></div>
`);

const $ = (id) => document.getElementById(id);
// The width of `text` in a span and the height of its line, at `size` px.
const m = (text, size) => {
  const d = $('d');
  d.style.fontSize = size + 'px';
  d.textContent = 'A';
  const s = document.createElement('span');
  s.textContent = text;
  d.append(s);
  // Widths to a tenth of a pixel: Latin text around the emoji may differ
  // in the last bits of its advances.
  return [Math.round(s.getBoundingClientRect().width * 10) / 10, d.offsetHeight].join(',');
};

var CASES = [
  // One emoji at sizes around Core Text's small-size enlargement.
  ...[10, 12, 13, 14, 16, 18, 20, 22, 24, 28, 32, 40, 48, 64].map((s) => `m('\\u{1F602}', ${s})`),
  // Sequences are one glyph each.
  "m('\\u{1F468}\\u{200D}\\u{1F469}\\u{200D}\\u{1F467}\\u{200D}\\u{1F466}', 16)",
  "m('\\u{1F44D}\\u{1F3FD}', 16)", "m('\\u{1F1FA}\\u{1F1F8}\\u{1F1EF}\\u{1F1F5}', 16)", "m('#\\u{FE0F}\\u{20E3}1\\u{FE0F}\\u{20E3}', 16)",
  "m('\\u{1F3F3}\\u{FE0F}\\u{200D}\\u{1F308}', 16)", "m('\\u{1F469}\\u{1F3FF}\\u{200D}\\u{1F4BB}', 16)",
  // VS16 makes a text-default emoji an emoji; alone it is text.
  "m('\\u{2764}\\u{FE0F}', 16)", "m('\\u{2764}', 16)", "m('\\u{263A}\\u{FE0F}', 16)", "m('\\u{270C}', 16)",
  // Mixed with Latin text.
  "m('Pray \\u{1F64F} fire \\u{1F525} joy \\u{1F602}', 16)", "m('\\u{1F64F}\\u{1F525}\\u{1F602}\\u{1F64F}\\u{1F525}', 13)",
  // Text fallback around them: the fonts Core Text's cascade gives Chrome
  // (their advances and line heights). Not yet: the per-script fonts of
  // Thai, Hebrew, Arabic and Devanagari, and some symbols (★, ←).
  ...['日本', '中文', '한국', '\u{2764}', '\u{2702}', 'ﾃ', '\u{1F170}', '\u{2600}']
    .flatMap((t) => [`m('${t}', 16)`, `m('${t}', 24)`]),
  // No font has these: Core Text's LastResort draws them.
  "m('\u{E000}', 16)", "m('\u{0378}', 16)", "m('\u{10FFFD}', 24)",
  "(() => { const c = document.createElement('canvas').getContext('2d'); c.font = '16px Helvetica'; return [c.measureText('\\u{1F64F}').width, c.measureText('a\\u{1F525}b').width > 20].join(','); })()",
];
