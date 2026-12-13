// Canvas 2D cases for the Chrome oracle (scripts/js-oracle.py canvas).
// Each case is an expression; its result (or "throws <ErrorName>") is
// compared with Chrome's. Helpers are global so cases can use them.

// A 2D context on a fresh canvas.
function C(w = 20, h = 20, attrs) {
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  return c.getContext('2d', attrs);
}
// One pixel as "r,g,b,a".
function px(ctx, x, y) { return Array.from(ctx.getImageData(x, y, 1, 1).data).join(','); }
// Sets a property and reads it back.
function set(prop, v, ctx = C()) { ctx[prop] = v; return ctx[prop]; }
// The value after a valid then an invalid assignment.
function keep(prop, good, bad) { const ctx = C(); ctx[prop] = good; ctx[prop] = bad; return ctx[prop]; }
// Draws with `f` on a fresh 20×20 context, then reads (x, y).
function draw(f, x = 10, y = 10, w, h) { const ctx = C(w, h); f(ctx); return px(ctx, x, y); }
// The exception name `f` throws, or "ok".
function err(f) { try { f(); return 'ok'; } catch (e) { return e.name; } }

const CASES = [
  // Interface objects and the context.
  "typeof CanvasRenderingContext2D", "String(C())", "C().canvas.width", "C().canvas.getContext('2d') === C().canvas.getContext('2d')",
  "(() => { const c = document.createElement('canvas'); return c.getContext('2d') === c.getContext('2d'); })()",
  // WebGL itself is the webgl suite's (recorded with the GPU).
  "document.createElement('canvas').getContext('2d') === null", "document.createElement('canvas').getContext('bogus')",
  "(() => { const c = document.createElement('canvas'); c.getContext('2d'); return c.getContext('webgl'); })()",
  "err(() => new CanvasRenderingContext2D())", "err(() => document.createElement('canvas').getContext())",
  "JSON.stringify(C().getContextAttributes())", "JSON.stringify(C(5, 5, { alpha: false }).getContextAttributes())",
  "C().isContextLost()", "typeof Path2D", "typeof ImageData", "typeof CanvasGradient", "typeof DOMMatrix", "typeof createImageBitmap",
  "err(() => new CanvasGradient())", "err(() => new TextMetrics())",

  // Element size attributes.
  "document.createElement('canvas').width", "document.createElement('canvas').height",
  "(() => { const c = document.createElement('canvas'); c.width = 'abc'; return c.width + ' ' + c.getAttribute('width'); })()",
  "(() => { const c = document.createElement('canvas'); c.setAttribute('width', ' 42px'); return c.width; })()",
  "(() => { const c = document.createElement('canvas'); c.setAttribute('width', '-5'); return c.width; })()",
  "(() => { const c = document.createElement('canvas'); c.width = 12.7; return c.width; })()",
  "(() => { const ctx = C(); ctx.fillStyle = 'red'; ctx.translate(5, 5); ctx.canvas.width = 20; return ctx.fillStyle + ' ' + ctx.getTransform().e; })()",
  "(() => { const ctx = C(); ctx.fillRect(0, 0, 20, 20); ctx.canvas.width = ctx.canvas.width; return px(ctx, 5, 5); })()",
  "(() => { const ctx = C(); ctx.fillRect(0, 0, 20, 20); ctx.canvas.setAttribute('height', '20'); return px(ctx, 5, 5); })()",

  // Defaults.
  "(() => { const ctx = C(); return [ctx.fillStyle, ctx.strokeStyle, ctx.globalAlpha, ctx.globalCompositeOperation, ctx.lineWidth, ctx.lineCap, ctx.lineJoin, ctx.miterLimit, ctx.lineDashOffset].join('|'); })()",
  "(() => { const ctx = C(); return [ctx.shadowColor, ctx.shadowBlur, ctx.shadowOffsetX, ctx.shadowOffsetY, ctx.font, ctx.textAlign, ctx.textBaseline, ctx.direction].join('|'); })()",
  "(() => { const ctx = C(); return [ctx.imageSmoothingEnabled, ctx.imageSmoothingQuality, ctx.filter, ctx.letterSpacing, ctx.wordSpacing, ctx.fontKerning, ctx.fontStretch, ctx.fontVariantCaps, ctx.textRendering].join('|'); })()",

  // Colours.
  "set('fillStyle', 'red')", "set('fillStyle', 'RED')", "set('fillStyle', '#abc')", "set('fillStyle', '#AABBCC')", "set('fillStyle', '#11223344')",
  "set('fillStyle', 'rgb(1, 2, 3)')", "set('fillStyle', 'rgba(255,0,0,0.5)')", "set('fillStyle', 'rgba(255,0,0,0.25)')", "set('fillStyle', 'rgba(255,0,0,0.1)')",
  "set('fillStyle', 'rgba(255,0,0,0)')", "set('fillStyle', 'transparent')", "set('fillStyle', 'hsl(120, 100%, 50%)')", "set('fillStyle', 'hsla(240, 100%, 50%, 0.3)')",
  "set('fillStyle', 'rgb(300, -5, 128.4)')", "set('fillStyle', 'rebeccapurple')", "set('strokeStyle', 'rgb(10 20 30 / 50%)')",
  "keep('fillStyle', 'red', 'nonsense')", "keep('fillStyle', 'red', '')", "keep('fillStyle', 'red', null)", "keep('fillStyle', 'red', 5)",
  "keep('fillStyle', 'red', 'red blue')", "set('shadowColor', 'blue')", "keep('shadowColor', 'blue', 'bad')",
  "(() => { const ctx = C(); ctx.fillStyle = ctx.createLinearGradient(0, 0, 1, 1); return String(ctx.fillStyle); })()",
  "(() => { const ctx = C(); const g = ctx.createLinearGradient(0, 0, 1, 1); ctx.fillStyle = g; return ctx.fillStyle === g; })()",

  // Numeric and enumerated attributes ignore invalid values.
  "keep('globalAlpha', 0.5, 2)", "keep('globalAlpha', 0.5, -0.1)", "keep('globalAlpha', 0.5, NaN)", "set('globalAlpha', 0)",
  "keep('lineWidth', 3, 0)", "keep('lineWidth', 3, -1)", "keep('lineWidth', 3, Infinity)", "set('lineWidth', '7')",
  "keep('miterLimit', 4, 0)", "keep('shadowBlur', 2, -1)", "set('shadowOffsetX', -3.5)", "keep('shadowOffsetY', 2, NaN)",
  "keep('globalCompositeOperation', 'multiply', 'bogus')", "keep('globalCompositeOperation', 'xor', 'Source-Over')",
  "keep('lineCap', 'round', 'bad')", "keep('lineJoin', 'bevel', 'bad')", "keep('textAlign', 'center', 'middle')",
  "keep('textBaseline', 'top', 'center')", "keep('direction', 'rtl', 'up')", "set('imageSmoothingEnabled', 0)",
  "keep('imageSmoothingQuality', 'high', 'best')", "keep('letterSpacing', '2px', 'wide')", "set('letterSpacing', '1.5px')",

  // Fonts.
  "set('font', 'bold 20px Arial')", "set('font', '12px/30px Georgia')", "set('font', 'italic 600 2em serif')",
  "set('font', '16px \"Times New Roman\", serif')", "set('font', 'small-caps 14px sans-serif')", "set('font', 'oblique 10px sans-serif')",
  "set('font', 'bolder 9px sans-serif')", "keep('font', '20px serif', 'foo')", "keep('font', '20px serif', '12px')", "keep('font', '20px serif', 'inherit')",

  // Transforms.
  "(() => { const ctx = C(); ctx.translate(10, 20); ctx.scale(2, 3); return ctx.getTransform().toString(); })()",
  "(() => { const ctx = C(); ctx.rotate(Math.PI / 2); const m = ctx.getTransform(); return [m.a, m.b, m.c, m.d].map((v) => Math.round(v * 1e6) / 1e6).join(); })()",
  "(() => { const ctx = C(); ctx.setTransform(1, 2, 3, 4, 5, 6); ctx.transform(1, 0, 0, 1, 1, 1); return ctx.getTransform().toString(); })()",
  "(() => { const ctx = C(); ctx.setTransform({ a: 2, d: 3, e: 4 }); return ctx.getTransform().toString(); })()",
  "(() => { const ctx = C(); ctx.translate(1, 1); ctx.translate(NaN, 5); ctx.scale(Infinity, 1); return ctx.getTransform().toString(); })()",
  "(() => { const ctx = C(); ctx.scale(3, 3); ctx.resetTransform(); return ctx.getTransform().isIdentity; })()",
  "(() => { const ctx = C(); ctx.save(); ctx.translate(5, 5); ctx.fillStyle = 'red'; ctx.restore(); return ctx.getTransform().e + ' ' + ctx.fillStyle; })()",
  "(() => { const ctx = C(); ctx.restore(); ctx.restore(); return ctx.fillStyle; })()",
  "new DOMMatrix([1, 2, 3, 4, 5, 6]).toString()", "new DOMMatrix().isIdentity", "new DOMMatrix('matrix(2, 0, 0, 2, 10, 10)').inverse().toString()",
  "new DOMMatrix([1, 0, 0, 1, 5, 5]).multiply(new DOMMatrix([2, 0, 0, 2, 0, 0])).toString()", "new DOMMatrix().translate(3, 4).scale(2).toString()",
  "new DOMMatrix().is2D", "JSON.stringify(new DOMMatrix([1, 2, 3, 4, 5, 6]).transformPoint({ x: 1, y: 1 }))", "err(() => new DOMMatrix('bogus'))",

  // Line dashes.
  "(() => { const ctx = C(); ctx.setLineDash([1, 2, 3]); return ctx.getLineDash().join(); })()",
  "(() => { const ctx = C(); ctx.setLineDash([4, 2]); ctx.setLineDash([1, -1]); return ctx.getLineDash().join(); })()",
  "(() => { const ctx = C(); ctx.setLineDash([4, NaN]); return ctx.getLineDash().join(); })()",

  // Exceptions.
  "err(() => C().createImageData(0, 5))", "err(() => C().getImageData(0, 0, 0, 5))", "err(() => C().getImageData(0, 0, NaN, 5))",
  "err(() => C().createLinearGradient(0, 0, NaN, 1))", "err(() => C().createRadialGradient(0, 0, -1, 0, 0, 5))",
  "err(() => C().createLinearGradient(0, 0, 1, 1).addColorStop(1.5, 'red'))", "err(() => C().createLinearGradient(0, 0, 1, 1).addColorStop(0.5, 'nope'))",
  "err(() => C().createPattern(document.createElement('canvas'), 'diagonal'))", "C().createPattern(document.createElement('canvas'), '') !== null",
  "C().createPattern(document.createElement('canvas'), null) !== null", "err(() => { const c = document.createElement('canvas'); c.width = 0; C().createPattern(c, 'repeat'); })",
  "err(() => C().arc(0, 0, -1, 0, 1))", "err(() => C().ellipse(0, 0, 1, -1, 0, 0, 1))", "err(() => C().arcTo(0, 0, 1, 1, -2))",
  "err(() => C().drawImage(document.createElement('canvas'), 0))", "err(() => C().drawImage({}, 0, 0))",
  "err(() => C().drawImage(document.createElement('canvas'), 0, 0))", "err(() => { const c = document.createElement('canvas'); c.height = 0; C().drawImage(c, 0, 0); })",
  "err(() => C().putImageData({}, 0, 0))", "err(() => C().fill('bogus'))", "err(() => C().roundRect(0, 0, 10, 10, [1, 2, 3, 4, 5]))",
  "err(() => C().roundRect(0, 0, 10, 10, -1))", "err(() => new ImageData(0, 1))", "err(() => new ImageData(new Uint8ClampedArray(6), 1))",
  "err(() => new ImageData(new Uint8ClampedArray(8), 3))",

  // ImageData.
  "C().createImageData(2, 3).data.length", "C().createImageData(-2, 3).width", "C().createImageData(new ImageData(4, 5)).height",
  "new ImageData(new Uint8ClampedArray(16), 2).height", "new ImageData(1, 1).colorSpace", "String(new ImageData(1, 1))",
  "C().getImageData(0, 0, 2, 2).data.length", "(() => { const d = C().getImageData(15, 15, 10, 10); return d.width + 'x' + d.height + ' ' + d.data.length; })()",
  "(() => { const d = C().getImageData(5, 5, -3, -2); return d.width + 'x' + d.height; })()",

  // Pixels.
  "draw((c) => { c.fillStyle = 'red'; c.fillRect(0, 0, 20, 20); })", "draw((c) => { c.fillStyle = 'rgba(255,0,0,0.5)'; c.fillRect(0, 0, 20, 20); })",
  "draw((c) => { c.fillStyle = 'rgba(0,128,255,0.25)'; c.fillRect(0, 0, 20, 20); })", "draw((c) => { c.globalAlpha = 0.5; c.fillStyle = 'blue'; c.fillRect(0, 0, 20, 20); })",
  "draw((c) => { c.fillRect(0, 0, 20, 20); c.clearRect(5, 5, 10, 10); })", "draw((c) => { c.fillRect(0, 0, 20, 20); c.clearRect(5, 5, 10, 10); }, 2, 2)",
  "draw((c) => { c.fillStyle = 'red'; c.fillRect(0, 0, 10, 20); }, 9, 5)", "draw((c) => { c.fillStyle = 'red'; c.fillRect(0, 0, 10, 20); }, 10, 5)",
  "draw((c) => { c.fillStyle = 'red'; c.fillRect(0, 0, 10.5, 20); }, 10, 5)", "draw((c) => { c.fillStyle = 'lime'; c.fillRect(0, 0, 20, 20); c.globalCompositeOperation = 'destination-out'; c.fillRect(0, 0, 20, 20); })",
  "draw((c) => { c.fillStyle = 'lime'; c.fillRect(0, 0, 20, 20); c.globalCompositeOperation = 'copy'; c.fillStyle = 'blue'; c.fillRect(0, 0, 5, 5); }, 15, 15)",
  "draw((c) => { c.fillStyle = 'lime'; c.fillRect(0, 0, 20, 20); c.globalCompositeOperation = 'source-in'; c.fillStyle = 'blue'; c.fillRect(0, 0, 5, 5); }, 15, 15)",
  "draw((c) => { c.fillStyle = 'lime'; c.fillRect(0, 0, 20, 20); c.globalCompositeOperation = 'destination-over'; c.fillStyle = 'blue'; c.fillRect(0, 0, 20, 20); })",
  "draw((c) => { c.fillStyle = '#808080'; c.fillRect(0, 0, 20, 20); c.globalCompositeOperation = 'multiply'; c.fillStyle = '#ff8000'; c.fillRect(0, 0, 20, 20); })",
  "draw((c) => { c.fillStyle = '#404040'; c.fillRect(0, 0, 20, 20); c.globalCompositeOperation = 'lighter'; c.fillRect(0, 0, 20, 20); })",
  "draw((c) => { c.beginPath(); c.arc(10, 10, 8, 0, Math.PI * 2); c.fill(); })", "draw((c) => { c.beginPath(); c.arc(10, 10, 8, 0, Math.PI * 2); c.fill(); }, 1, 1)",
  "draw((c) => { c.beginPath(); c.rect(0, 0, 20, 20); c.rect(5, 5, 10, 10); c.fill('evenodd'); })", "draw((c) => { c.beginPath(); c.rect(0, 0, 20, 20); c.rect(5, 5, 10, 10); c.fill(); })",
  "draw((c) => { c.beginPath(); c.rect(5, 5, 10, 10); c.clip(); c.fillRect(0, 0, 20, 20); }, 2, 2)", "draw((c) => { c.beginPath(); c.rect(5, 5, 10, 10); c.clip(); c.fillRect(0, 0, 20, 20); })",
  "draw((c) => { c.save(); c.beginPath(); c.rect(5, 5, 10, 10); c.clip(); c.restore(); c.fillRect(0, 0, 20, 20); }, 2, 2)",
  "draw((c) => { c.translate(10, 10); c.fillRect(0, 0, 5, 5); }, 12, 12)", "draw((c) => { c.scale(2, 2); c.fillRect(0, 0, 4, 4); }, 7, 7)",
  "draw((c) => { c.lineWidth = 4; c.strokeRect(5, 5, 10, 10); }, 5, 10)", "draw((c) => { c.lineWidth = 4; c.strokeRect(5, 5, 10, 10); })",
  "draw((c) => { const g = c.createLinearGradient(0, 0, 20, 0); g.addColorStop(0, 'black'); g.addColorStop(1, 'white'); c.fillStyle = g; c.fillRect(0, 0, 20, 20); }, 0, 5)",
  "draw((c) => { const g = c.createLinearGradient(0, 0, 20, 0); g.addColorStop(0, 'black'); g.addColorStop(1, 'white'); c.fillStyle = g; c.fillRect(0, 0, 20, 20); }, 19, 5)",
  "draw((c) => { const g = c.createLinearGradient(0, 0, 0, 0); g.addColorStop(0, 'red'); c.fillStyle = g; c.fillRect(0, 0, 20, 20); })",
  "draw((c) => { c.fillStyle = c.createLinearGradient(0, 0, 20, 0); c.fillRect(0, 0, 20, 20); })",
  "draw((c) => { const g = c.createRadialGradient(10, 10, 0, 10, 10, 10); g.addColorStop(0, 'red'); g.addColorStop(1, 'blue'); c.fillStyle = g; c.fillRect(0, 0, 20, 20); })",
  "draw((c) => { const t = C(2, 2); t.fillStyle = 'red'; t.fillRect(0, 0, 1, 1); c.fillStyle = c.createPattern(t.canvas, 'repeat'); c.fillRect(0, 0, 20, 20); }, 4, 4)",
  "draw((c) => { const t = C(2, 2); t.fillStyle = 'red'; t.fillRect(0, 0, 1, 1); c.fillStyle = c.createPattern(t.canvas, 'repeat'); c.fillRect(0, 0, 20, 20); }, 5, 4)",
  "draw((c) => { const t = C(2, 2); t.fillStyle = 'red'; t.fillRect(0, 0, 2, 2); c.fillStyle = c.createPattern(t.canvas, 'no-repeat'); c.fillRect(0, 0, 20, 20); }, 10, 10)",
  "draw((c) => { const t = C(4, 4); t.fillStyle = 'green'; t.fillRect(0, 0, 4, 4); c.drawImage(t.canvas, 8, 8); }, 9, 9)",
  "draw((c) => { const t = C(4, 4); t.fillStyle = 'green'; t.fillRect(0, 0, 4, 4); c.drawImage(t.canvas, 0, 0, 20, 20); }, 15, 15)",
  "draw((c) => { const t = C(4, 4); t.fillStyle = 'green'; t.fillRect(0, 0, 2, 4); c.imageSmoothingEnabled = false; c.drawImage(t.canvas, 0, 0, 20, 20); }, 11, 5)",
  "draw((c) => { const t = C(4, 4); t.fillStyle = 'green'; t.fillRect(0, 0, 4, 4); c.drawImage(t.canvas, -2, -2, 8, 8, 0, 0, 20, 20); }, 2, 2)",
  "draw((c) => { c.shadowColor = 'red'; c.shadowOffsetX = 10; c.fillRect(0, 0, 5, 5); }, 12, 2)",
  "draw((c) => { c.lineWidth = 2; c.setLineDash([4, 4]); c.beginPath(); c.moveTo(0, 10); c.lineTo(20, 10); c.stroke(); }, 2, 10)",
  "draw((c) => { c.lineWidth = 2; c.setLineDash([4, 4]); c.beginPath(); c.moveTo(0, 10); c.lineTo(20, 10); c.stroke(); }, 6, 10)",
  "draw((c) => { c.moveTo(0, 0); c.lineTo(20, 0); c.lineTo(20, 20); c.fill(); }, 15, 5)", "draw((c) => { c.lineTo(20, 20); c.lineTo(0, 20); c.lineTo(20, 0); c.fill(); }, 15, 15)",
  "draw((c) => { c.fill(new Path2D('M0 0 H20 V20 Z')); }, 15, 5)", "draw((c) => { const p = new Path2D(); p.rect(0, 0, 10, 10); const q = new Path2D(); q.addPath(p, { e: 10, f: 10 }); c.fill(q); }, 15, 15)",
  "draw((c) => { c.roundRect(0, 0, 20, 20, 8); c.fill(); }, 1, 1)", "draw((c) => { c.roundRect(0, 0, 20, 20, 8); c.fill(); }, 10, 1)",
  "(() => { const ctx = C(); const d = ctx.createImageData(1, 1); d.data.set([10, 20, 30, 255]); ctx.putImageData(d, 3, 3); return px(ctx, 3, 3); })()",
  "(() => { const ctx = C(); const d = ctx.createImageData(1, 1); d.data.set([10, 20, 30, 100]); ctx.putImageData(d, 3, 3); return px(ctx, 3, 3); })()",
  "(() => { const ctx = C(); const d = ctx.createImageData(1, 1); d.data.set([200, 100, 50, 7]); ctx.putImageData(d, 3, 3); return px(ctx, 3, 3); })()",
  "(() => { const ctx = C(); ctx.fillRect(0, 0, 20, 20); const d = ctx.createImageData(2, 2); ctx.putImageData(d, 0, 0); return px(ctx, 0, 0); })()",
  "(() => { const ctx = C(); const d = ctx.createImageData(4, 4); d.data.fill(255); ctx.putImageData(d, 0, 0, 1, 1, 2, 2); return px(ctx, 0, 0) + ' ' + px(ctx, 1, 1); })()",
  "(() => { const ctx = C(); ctx.globalAlpha = 0.2; ctx.globalCompositeOperation = 'xor'; const d = ctx.createImageData(1, 1); d.data.set([1, 2, 3, 255]); ctx.putImageData(d, 0, 0); return px(ctx, 0, 0); })()",
  "C(5, 5, { alpha: false }).getImageData(1, 1, 1, 1).data.join()",

  // Paths and hit testing.
  "(() => { const ctx = C(); ctx.rect(5, 5, 10, 10); return [ctx.isPointInPath(10, 10), ctx.isPointInPath(1, 1), ctx.isPointInPath(15, 15), ctx.isPointInPath(5, 5)].join(); })()",
  "(() => { const ctx = C(); ctx.rect(0, 0, 20, 20); ctx.rect(5, 5, 10, 10); return [ctx.isPointInPath(10, 10), ctx.isPointInPath(10, 10, 'evenodd')].join(); })()",
  "(() => { const ctx = C(); ctx.translate(10, 10); ctx.rect(0, 0, 5, 5); return [ctx.isPointInPath(12, 12), ctx.isPointInPath(2, 2)].join(); })()",
  "(() => { const ctx = C(); ctx.translate(10, 10); return ctx.isPointInPath(new Path2D('M0 0 h5 v5 h-5 z'), 12, 12); })()",
  "(() => { const ctx = C(); ctx.lineWidth = 4; ctx.moveTo(0, 10); ctx.lineTo(20, 10); return [ctx.isPointInStroke(10, 11), ctx.isPointInStroke(10, 13)].join(); })()",
  "(() => { const ctx = C(); ctx.arc(10, 10, 5, 0, Math.PI * 2); return [ctx.isPointInPath(10, 10), ctx.isPointInPath(14, 10), ctx.isPointInPath(16, 10)].join(); })()",
  "(() => { const ctx = C(); ctx.rect(0, 0, 10, 10); return ctx.isPointInPath(NaN, 1); })()", "(() => { const ctx = C(); ctx.beginPath(); return ctx.isPointInPath(1, 1); })()",

  // Text.
  "(() => { const ctx = C(); return Math.round(ctx.measureText('Hello world').width); })()",
  "(() => { const ctx = C(); ctx.font = '20px sans-serif'; return Math.round(ctx.measureText('Hello world').width); })()",
  "(() => { const ctx = C(); ctx.font = '16px monospace'; return Math.round(ctx.measureText('abcdef').width); })()",
  "(() => { const ctx = C(); return ctx.measureText('').width; })()", "String(C().measureText('x'))",
  "(() => { const ctx = C(); ctx.font = '20px sans-serif'; const m = ctx.measureText('Hxg'); return [m.actualBoundingBoxAscent > 10, m.actualBoundingBoxDescent > 2, m.fontBoundingBoxAscent > m.actualBoundingBoxAscent].join(); })()",
  "(() => { const ctx = C(); ctx.font = '20px sans-serif'; const m = ctx.measureText('abc'); return m.alphabeticBaseline; })()",
  "(() => { const ctx = C(); ctx.textAlign = 'center'; const m = ctx.measureText('abc'); return Math.round(m.actualBoundingBoxLeft - m.width / 2); })()",
  "draw((c) => { c.font = '20px sans-serif'; c.fillText('█', 2, 18); }, 8, 12, 20, 20) !== '0,0,0,0'",
  "draw((c) => { c.font = '20px sans-serif'; c.fillText('█', 2, 18, 0); }, 8, 12, 20, 20)",

  // Export.
  "C().canvas.toDataURL().slice(0, 22)", "C().canvas.toDataURL('image/jpeg').slice(0, 23)", "C().canvas.toDataURL('image/bogus').slice(0, 22)",
  "(() => { const c = document.createElement('canvas'); c.width = 0; return c.toDataURL(); })()",
  "document.createElement('canvas').toDataURL().length > 100",
];

if (typeof module !== 'undefined') module.exports = CASES;
