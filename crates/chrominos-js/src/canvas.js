// Canvas 2D for Chrominos (SRS FR-CANVAS-1, HTML §4.12.5).
//
// Loaded by the prelude the first time a page touches a canvas API; this
// source evaluates to an installer that receives the prelude's internals.
// The drawing state lives here; pixels are drawn by the host (canvas.rs),
// one host operation per drawing operation:
// * the current default path is kept in device space: each point is
//   transformed by the current transform when it is added, as the spec
//   requires; a Path2D is kept in its own space and transformed when used;
// * styles become a "paint" array (colour, gradient or pattern) with the
//   matrix that maps the style's space to the space the host draws in.
(function (I) {
  'use strict';
  // Internal state on platform objects, under symbols so that script sees
  // no names of ours (the registry's: frames' windows share them).
  const [
    $$args, $$attrs, $$c, $$canvas, $$d, $$dir, $$h, $$id, $$keep, $$kind, $$m, $$p, $$path, $$rect, $$rep, $$s, $$src, $$stack, $$state,
    $$stops, $$strokeStyle, $$target, $$text, $$touched, $$w,
  ] = (
    'args attrs c canvas d dir h id keep kind m p path rect rep s src stack state stops strokeStyle target text touched w'
  ).split(' ').map((k) => Symbol.for('chrominos.' + k));
  const { H, g, domError, addTimer, Blob, bytesToStr, strToBytes, document, imageState, canvasSize, nid, define } = I;
  const hidden = (o, props) => {
    for (const k of Reflect.ownKeys(props)) Object.defineProperty(o, k, { value: props[k], writable: true, configurable: true, enumerable: false });
  };
  const tag = (proto, name) => Object.defineProperty(proto, Symbol.toStringTag, { value: name, configurable: true });
  const finite = (...v) => v.every((x) => Number.isFinite(x));
  const illegal = (name) => function () { throw new TypeError('Illegal constructor'); };
  const TAU = Math.PI * 2;

  // ---- matrices ([a, b, c, d, e, f]) ---------------------------------------------
  const ID = [1, 0, 0, 1, 0, 0];
  const mul = (m, n) => [
    m[0] * n[0] + m[2] * n[1], m[1] * n[0] + m[3] * n[1],
    m[0] * n[2] + m[2] * n[3], m[1] * n[2] + m[3] * n[3],
    m[0] * n[4] + m[2] * n[5] + m[4], m[1] * n[4] + m[3] * n[5] + m[5],
  ];
  const apply = (m, x, y) => [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
  const invert = (m) => {
    const det = m[0] * m[3] - m[1] * m[2];
    if (!det || !Number.isFinite(det)) return null;
    return [m[3] / det, -m[1] / det, -m[2] / det, m[0] / det, (m[2] * m[5] - m[3] * m[4]) / det, (m[1] * m[4] - m[0] * m[5]) / det];
  };
  const invertible = (m) => invert(m) !== null;

  // ---- DOMMatrix (Geometry Interfaces §6), the 2-D part ---------------------------------
  const M = new WeakMap();
  function initMatrix(self, init) {
    let m = ID.slice();
    if (typeof init === 'string') {
      const t = init.trim();
      if (t !== '' && t !== 'none') {
        const r = /^matrix\(([^)]*)\)$/.exec(t);
        const n = r ? r[1].split(/\s*,\s*|\s+/).map(Number) : [];
        if (n.length !== 6 || !finite(...n)) throw new SyntaxError(`Failed to construct 'DOMMatrix': Failed to parse '${init}'.`);
        m = n;
      }
    } else if (init !== undefined) {
      const n = Array.from(init, Number);
      if (n.length === 6) m = n;
      else if (n.length === 16) m = [n[0], n[1], n[4], n[5], n[12], n[13]];
      else throw new TypeError(`Failed to construct 'DOMMatrix': The sequence must contain 6 elements for a 2D matrix or 16 elements for a 3D matrix.`);
    }
    M.set(self, m);
  }
  const fromInit = (o) => {
    if (o instanceof DOMMatrixReadOnly) return M.get(o).slice();
    o = o || {};
    const pick = (a, b, d) => (o[a] !== undefined ? Number(o[a]) : o[b] !== undefined ? Number(o[b]) : d);
    return [pick('a', 'm11', 1), pick('b', 'm12', 0), pick('c', 'm21', 0), pick('d', 'm22', 1), pick('e', 'm41', 0), pick('f', 'm42', 0)];
  };
  class DOMMatrixReadOnly {
    constructor(init) { initMatrix(this, init); }
    static fromMatrix(o) { return new this(fromInit(o)); }
    static fromFloat64Array(a) { return new this(Array.from(a)); }
    static fromFloat32Array(a) { return new this(Array.from(a)); }
    get is2D() { return true; }
    get isIdentity() { return M.get(this).every((v, i) => v === ID[i]); }
    multiply(o) { return new DOMMatrix(mul(M.get(this), fromInit(o))); }
    translate(x = 0, y = 0) { return new DOMMatrix(mul(M.get(this), [1, 0, 0, 1, x, y])); }
    scale(sx = 1, sy = sx, sz = 1, ox = 0, oy = 0) { return new DOMMatrix(mul(mul(mul(M.get(this), [1, 0, 0, 1, ox, oy]), [sx, 0, 0, sy, 0, 0]), [1, 0, 0, 1, -ox, -oy])); }
    rotate(x = 0, y, z) { const deg = z !== undefined ? z : y !== undefined ? 0 : x; const r = deg * Math.PI / 180; return new DOMMatrix(mul(M.get(this), [Math.cos(r), Math.sin(r), -Math.sin(r), Math.cos(r), 0, 0])); }
    skewX(s = 0) { return new DOMMatrix(mul(M.get(this), [1, 0, Math.tan(s * Math.PI / 180), 1, 0, 0])); }
    skewY(s = 0) { return new DOMMatrix(mul(M.get(this), [1, Math.tan(s * Math.PI / 180), 0, 1, 0, 0])); }
    flipX() { return new DOMMatrix(mul(M.get(this), [-1, 0, 0, 1, 0, 0])); }
    flipY() { return new DOMMatrix(mul(M.get(this), [1, 0, 0, -1, 0, 0])); }
    inverse() { const i = invert(M.get(this)); return new DOMMatrix(i || [NaN, NaN, NaN, NaN, NaN, NaN]); }
    transformPoint(p) { p = p || {}; const [x, y] = apply(M.get(this), Number(p.x || 0), Number(p.y || 0)); return new DOMPoint(x, y, Number(p.z || 0), p.w === undefined ? 1 : Number(p.w)); }
    toFloat64Array() { return new Float64Array(this.__16()); }
    toFloat32Array() { return new Float32Array(this.__16()); }
    __16() { const [a, b, c, d, e, f] = M.get(this); return [a, b, 0, 0, c, d, 0, 0, 0, 0, 1, 0, e, f, 0, 1]; }
    toString() { return `matrix(${M.get(this).join(', ')})`; }
    toJSON() {
      const o = {};
      for (const k of ['a', 'b', 'c', 'd', 'e', 'f', 'm11', 'm12', 'm13', 'm14', 'm21', 'm22', 'm23', 'm24', 'm31', 'm32', 'm33', 'm34', 'm41', 'm42', 'm43', 'm44', 'is2D', 'isIdentity']) o[k] = this[k];
      return o;
    }
  }
  const FIELDS = { a: 0, b: 1, c: 2, d: 3, e: 4, f: 5, m11: 0, m12: 1, m21: 2, m22: 3, m41: 4, m42: 5 };
  const CONST = { m13: 0, m14: 0, m23: 0, m24: 0, m31: 0, m32: 0, m33: 1, m34: 0, m43: 0, m44: 1 };
  for (const [k, i] of Object.entries(FIELDS)) Object.defineProperty(DOMMatrixReadOnly.prototype, k, { get() { return M.get(this)[i]; }, configurable: true, enumerable: true });
  for (const [k, v] of Object.entries(CONST)) Object.defineProperty(DOMMatrixReadOnly.prototype, k, { get() { return v; }, configurable: true, enumerable: true });
  class DOMMatrix extends DOMMatrixReadOnly {
    multiplySelf(o) { M.set(this, mul(M.get(this), fromInit(o))); return this; }
    preMultiplySelf(o) { M.set(this, mul(fromInit(o), M.get(this))); return this; }
    translateSelf(x = 0, y = 0) { M.set(this, mul(M.get(this), [1, 0, 0, 1, x, y])); return this; }
    scaleSelf(sx = 1, sy = sx) { M.set(this, mul(M.get(this), [sx, 0, 0, sy, 0, 0])); return this; }
    rotateSelf(x = 0, y, z) { M.set(this, M.get(this.rotate(x, y, z))); return this; }
    invertSelf() { M.set(this, M.get(this.inverse())); return this; }
    setMatrixValue(s) { initMatrix(this, String(s)); return this; }
  }
  for (const [k, i] of Object.entries(FIELDS)) {
    Object.defineProperty(DOMMatrix.prototype, k, { get() { return M.get(this)[i]; }, set(v) { M.get(this)[i] = Number(v); }, configurable: true, enumerable: true });
  }
  tag(DOMMatrixReadOnly.prototype, 'DOMMatrixReadOnly');
  tag(DOMMatrix.prototype, 'DOMMatrix');
  class DOMPointReadOnly {
    constructor(x = 0, y = 0, z = 0, w = 1) { hidden(this, { [$$p]: [Number(x), Number(y), Number(z), Number(w)] }); }
    static fromPoint(p) { p = p || {}; return new this(p.x, p.y, p.z, p.w); }
    get x() { return this[$$p][0]; }
    get y() { return this[$$p][1]; }
    get z() { return this[$$p][2]; }
    get w() { return this[$$p][3]; }
    matrixTransform(m) { return new DOMMatrixReadOnly(fromInit(m)).transformPoint(this); }
    toJSON() { return { x: this.x, y: this.y, z: this.z, w: this.w }; }
  }
  class DOMPoint extends DOMPointReadOnly {}
  ['x', 'y', 'z', 'w'].forEach((k, i) => Object.defineProperty(DOMPoint.prototype, k, { get() { return this[$$p][i]; }, set(v) { this[$$p][i] = Number(v); }, configurable: true, enumerable: true }));
  tag(DOMPointReadOnly.prototype, 'DOMPointReadOnly');
  tag(DOMPoint.prototype, 'DOMPoint');

  // ---- paths ------------------------------------------------------------------------------
  // A path's segments as the host takes them: 0 x y move, 1 x y line,
  // 2 cx cy x y quad, 3 c1x c1y c2x c2y x y cubic, 4 close. `m` maps the
  // coordinates the page passes into the path's own space.
  class PathData {
    constructor() { this.cmds = []; this.open = false; this.sx = 0; this.sy = 0; this.lx = 0; this.ly = 0; }
    clone() { const p = new PathData(); p.cmds = this.cmds.slice(); Object.assign(p, { open: this.open, sx: this.sx, sy: this.sy, lx: this.lx, ly: this.ly }); return p; }
    move(x, y) { this.cmds.push(0, x, y); this.open = true; this.sx = this.lx = x; this.sy = this.ly = y; }
    line(x, y) { if (!this.open) { this.move(x, y); return; } this.cmds.push(1, x, y); this.lx = x; this.ly = y; }
    close() { if (!this.open) return; this.cmds.push(4); this.lx = this.sx; this.ly = this.sy; }
    // Appends another path's segments mapped through `m`.
    append(other, m) {
      const c = other.cmds;
      for (let i = 0; i < c.length;) {
        const op = c[i];
        const n = [2, 2, 4, 6, 0][op]; // numbers after the op
        const pts = [];
        for (let j = 0; j < n; j += 2) pts.push(...apply(m, c[i + 1 + j], c[i + 2 + j]));
        if (op === 0) this.move(...pts);
        else if (op === 1) this.line(...pts);
        else if (op === 4) this.close();
        else { this.cmds.push(op, ...pts); this.lx = pts[pts.length - 2]; this.ly = pts[pts.length - 1]; }
        i += 1 + n;
      }
    }
  }
  // The path-building methods shared by the context and Path2D (HTML
  // §4.12.5.1.7, CanvasPath). `this[$$path]()` is the PathData and
  // `this[$$m]()` the matrix into its space.
  const pathMethods = {
    moveTo(x, y) { x = +x; y = +y; if (!finite(x, y)) return; this[$$path]().move(...apply(this[$$m](), x, y)); },
    lineTo(x, y) { x = +x; y = +y; if (!finite(x, y)) return; this[$$path]().line(...apply(this[$$m](), x, y)); },
    closePath() { this[$$path]().close(); },
    quadraticCurveTo(cx, cy, x, y) {
      const v = [cx, cy, x, y].map(Number);
      if (!finite(...v)) return;
      const p = this[$$path](), m = this[$$m]();
      if (!p.open) p.move(...apply(m, v[0], v[1]));
      const [a, b] = apply(m, v[0], v[1]);
      const [c, d] = apply(m, v[2], v[3]);
      p.cmds.push(2, a, b, c, d); p.lx = c; p.ly = d;
    },
    bezierCurveTo(c1x, c1y, c2x, c2y, x, y) {
      const v = [c1x, c1y, c2x, c2y, x, y].map(Number);
      if (!finite(...v)) return;
      const p = this[$$path](), m = this[$$m]();
      if (!p.open) p.move(...apply(m, v[0], v[1]));
      const pts = [...apply(m, v[0], v[1]), ...apply(m, v[2], v[3]), ...apply(m, v[4], v[5])];
      p.cmds.push(3, ...pts); p.lx = pts[4]; p.ly = pts[5];
    },
    rect(x, y, w, h) {
      const v = [x, y, w, h].map(Number);
      if (!finite(...v)) return;
      [x, y, w, h] = v;
      this.moveTo(x, y); this.lineTo(x + w, y); this.lineTo(x + w, y + h); this.lineTo(x, y + h); this.closePath();
    },
    roundRect(x, y, w, h, radii = 0) {
      const v = [x, y, w, h].map(Number);
      if (!finite(...v)) return;
      [x, y, w, h] = v;
      const list = typeof radii === 'object' && radii !== null && typeof radii[Symbol.iterator] === 'function' ? Array.from(radii) : [radii];
      if (list.length < 1 || list.length > 4) throw new RangeError(`Failed to execute 'roundRect' on '${this instanceof Path2D ? 'Path2D' : 'CanvasRenderingContext2D'}': ${list.length} radii provided. Between one and four radii are necessary.`);
      const rs = list.map((r) => {
        if (typeof r === 'object' && r !== null) return [Number(r.x || 0), Number(r.y || 0)];
        return [Number(r), Number(r)];
      });
      if (!rs.every(([a, b]) => finite(a, b))) return;
      if (rs.some(([a, b]) => a < 0 || b < 0)) throw new RangeError(`Failed to execute 'roundRect' on '${this instanceof Path2D ? 'Path2D' : 'CanvasRenderingContext2D'}': Radius value ${rs.find(([a, b]) => a < 0 || b < 0).find((n) => n < 0)} is negative.`);
      const [tl, tr, br, bl] = rs.length === 1 ? [rs[0], rs[0], rs[0], rs[0]] : rs.length === 2 ? [rs[0], rs[1], rs[0], rs[1]] : rs.length === 3 ? [rs[0], rs[1], rs[2], rs[1]] : rs;
      // Negative sizes flip the rectangle and its corners.
      let corners = [tl, tr, br, bl];
      if (w < 0) { x += w; w = -w; corners = [corners[1], corners[0], corners[3], corners[2]]; }
      if (h < 0) { y += h; h = -h; corners = [corners[3], corners[2], corners[1], corners[0]]; }
      const [a, b, c, d] = corners;
      const scale = Math.min(1, w / (a[0] + b[0]) || 1, h / (b[1] + c[1]) || 1, w / (d[0] + c[0]) || 1, h / (a[1] + d[1]) || 1);
      const s = (r) => [r[0] * scale, r[1] * scale];
      const [ra, rb, rc, rd] = [s(a), s(b), s(c), s(d)];
      this.moveTo(x + ra[0], y);
      this.lineTo(x + w - rb[0], y);
      if (rb[0] || rb[1]) this.ellipse(x + w - rb[0], y + rb[1], rb[0], rb[1], 0, -Math.PI / 2, 0);
      this.lineTo(x + w, y + h - rc[1]);
      if (rc[0] || rc[1]) this.ellipse(x + w - rc[0], y + h - rc[1], rc[0], rc[1], 0, 0, Math.PI / 2);
      this.lineTo(x + rd[0], y + h);
      if (rd[0] || rd[1]) this.ellipse(x + rd[0], y + h - rd[1], rd[0], rd[1], 0, Math.PI / 2, Math.PI);
      this.lineTo(x, y + ra[1]);
      if (ra[0] || ra[1]) this.ellipse(x + ra[0], y + ra[1], ra[0], ra[1], 0, Math.PI, Math.PI * 1.5);
      this.closePath();
      this.moveTo(x, y);
    },
    arc(x, y, r, start, end, ccw = false) { this.ellipse(x, y, r, r, 0, start, end, ccw); },
    ellipse(x, y, rx, ry, rot, start, end, ccw = false) {
      const v = [x, y, rx, ry, rot, start, end].map(Number);
      if (!finite(...v)) return;
      [x, y, rx, ry, rot, start, end] = v;
      if (rx < 0 || ry < 0) throw domError('IndexSizeError', `Failed to execute '${rx === ry ? 'arc' : 'ellipse'}' on '${this instanceof Path2D ? 'Path2D' : 'CanvasRenderingContext2D'}': The ${rx < 0 ? 'major-axis ' : 'minor-axis '}radius provided (${rx < 0 ? rx : ry}) is negative.`.replace(rx === ry ? /(major|minor)-axis / : /$^/, ''));
      let sweep = end - start;
      if (!ccw) sweep = sweep >= TAU ? TAU : ((sweep % TAU) + TAU) % TAU;
      else sweep = -sweep >= TAU ? -TAU : -((((-sweep) % TAU) + TAU) % TAU);
      const cr = Math.cos(rot), sr = Math.sin(rot);
      const pt = (t) => [x + rx * Math.cos(t) * cr - ry * Math.sin(t) * sr, y + rx * Math.cos(t) * sr + ry * Math.sin(t) * cr];
      const p = this[$$path]();
      const [x0, y0] = pt(start);
      if (p.open) this.lineTo(x0, y0); else this.moveTo(x0, y0);
      if (sweep === 0) return;
      const n = Math.max(1, Math.ceil(Math.abs(sweep) / (Math.PI / 2) - 1e-9));
      const step = sweep / n;
      const k = 4 / 3 * Math.tan(step / 4);
      const d = (t) => [-rx * Math.sin(t) * cr - ry * Math.cos(t) * sr, -rx * Math.sin(t) * sr + ry * Math.cos(t) * cr];
      let t = start;
      for (let i = 0; i < n; i++) {
        const t2 = t + step;
        const [ax, ay] = pt(t), [bx, by] = pt(t2), [dax, day] = d(t), [dbx, dby] = d(t2);
        this.bezierCurveTo(ax + k * dax, ay + k * day, bx - k * dbx, by - k * dby, bx, by);
        t = t2;
      }
    },
    arcTo(x1, y1, x2, y2, r) {
      const v = [x1, y1, x2, y2, r].map(Number);
      if (!finite(...v)) return;
      [x1, y1, x2, y2, r] = v;
      if (r < 0) throw domError('IndexSizeError', `Failed to execute 'arcTo' on '${this instanceof Path2D ? 'Path2D' : 'CanvasRenderingContext2D'}': The radius provided (${r}) is negative.`);
      const p = this[$$path]();
      if (!p.open) this.moveTo(x1, y1);
      const inv = invert(this[$$m]());
      if (!inv) return;
      const [x0, y0] = apply(inv, p.lx, p.ly);
      const near = (a, b, c, d) => Math.abs(a - c) < 1e-9 && Math.abs(b - d) < 1e-9;
      const cross = (x1 - x0) * (y2 - y1) - (y1 - y0) * (x2 - x1);
      if (near(x0, y0, x1, y1) || near(x1, y1, x2, y2) || r === 0 || Math.abs(cross) < 1e-9) { this.lineTo(x1, y1); return; }
      // The circle tangent to both lines: tangent points and centre.
      const v1 = [x0 - x1, y0 - y1], v2 = [x2 - x1, y2 - y1];
      const l1 = Math.hypot(...v1), l2 = Math.hypot(...v2);
      const u1 = [v1[0] / l1, v1[1] / l1], u2 = [v2[0] / l2, v2[1] / l2];
      const angle = Math.acos(Math.max(-1, Math.min(1, u1[0] * u2[0] + u1[1] * u2[1])));
      const dist = r / Math.tan(angle / 2);
      const t1 = [x1 + u1[0] * dist, y1 + u1[1] * dist], t2 = [x1 + u2[0] * dist, y1 + u2[1] * dist];
      const bis = [u1[0] + u2[0], u1[1] + u2[1]];
      const bl = Math.hypot(...bis);
      const cd = r / Math.sin(angle / 2);
      const c = [x1 + bis[0] / bl * cd, y1 + bis[1] / bl * cd];
      const a0 = Math.atan2(t1[1] - c[1], t1[0] - c[0]), a1 = Math.atan2(t2[1] - c[1], t2[0] - c[0]);
      this.lineTo(t1[0], t1[1]);
      this.ellipse(c[0], c[1], r, r, 0, a0, a1, cross < 0);
    },
  };

  // Path2D (HTML §4.12.5.1.8), with SVG path data.
  class Path2D {
    constructor(init) {
      hidden(this, { [$$p]: new PathData() });
      if (init instanceof Path2D) this[$$p].append(init[$$p], ID);
      else if (init !== undefined) parseSvgPath(this, String(init));
    }
    [$$path]() { return this[$$p]; }
    [$$m]() { return ID; }
    addPath(path, m) {
      if (!(path instanceof Path2D)) throw new TypeError("Failed to execute 'addPath' on 'Path2D': parameter 1 is not of type 'Path2D'.");
      const t = m === undefined ? ID : fromInit(m);
      if (!finite(...t)) return;
      this[$$p].append(path[$$p], t);
    }
  }
  Object.assign(Path2D.prototype, pathMethods);
  tag(Path2D.prototype, 'Path2D');
  // SVG path data (SVG 2 §9.3), for `new Path2D('M0 0 L…')`; parsing stops
  // at the first error, keeping what came before, as SVG does.
  function parseSvgPath(p, d) {
    const re = /([MmLlHhVvCcSsQqTtAaZz])|([-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?)/g;
    const toks = [];
    let m;
    while ((m = re.exec(d))) toks.push(m[1] || Number(m[2]));
    let i = 0, cmd = null, cx = 0, cy = 0, sx = 0, sy = 0, lc = null, lq = null;
    const num = () => (typeof toks[i] === 'number' ? toks[i++] : NaN);
    while (i < toks.length) {
      if (typeof toks[i] === 'string') cmd = toks[i++];
      else if (cmd === null) return;
      const rel = cmd === cmd.toLowerCase();
      const C = cmd.toUpperCase();
      const ox = rel ? cx : 0, oy = rel ? cy : 0;
      if (C === 'Z') { p.closePath(); cx = sx; cy = sy; lc = lq = null; continue; }
      const args = { M: 2, L: 2, H: 1, V: 1, C: 6, S: 4, Q: 4, T: 2, A: 7 }[C];
      const a = [];
      for (let k = 0; k < args; k++) a.push(num());
      if (a.some(Number.isNaN)) return;
      switch (C) {
        case 'M': cx = ox + a[0]; cy = oy + a[1]; sx = cx; sy = cy; p.moveTo(cx, cy); cmd = rel ? 'l' : 'L'; lc = lq = null; break;
        case 'L': cx = ox + a[0]; cy = oy + a[1]; p.lineTo(cx, cy); lc = lq = null; break;
        case 'H': cx = ox + a[0]; p.lineTo(cx, cy); lc = lq = null; break;
        case 'V': cy = oy + a[0]; p.lineTo(cx, cy); lc = lq = null; break;
        case 'C': p.bezierCurveTo(ox + a[0], oy + a[1], ox + a[2], oy + a[3], ox + a[4], oy + a[5]); lc = [ox + a[2], oy + a[3]]; cx = ox + a[4]; cy = oy + a[5]; lq = null; break;
        case 'S': { const c1 = lc ? [2 * cx - lc[0], 2 * cy - lc[1]] : [cx, cy]; p.bezierCurveTo(c1[0], c1[1], ox + a[0], oy + a[1], ox + a[2], oy + a[3]); lc = [ox + a[0], oy + a[1]]; cx = ox + a[2]; cy = oy + a[3]; lq = null; break; }
        case 'Q': p.quadraticCurveTo(ox + a[0], oy + a[1], ox + a[2], oy + a[3]); lq = [ox + a[0], oy + a[1]]; cx = ox + a[2]; cy = oy + a[3]; lc = null; break;
        case 'T': { const q = lq ? [2 * cx - lq[0], 2 * cy - lq[1]] : [cx, cy]; p.quadraticCurveTo(q[0], q[1], ox + a[0], oy + a[1]); lq = q; cx = ox + a[0]; cy = oy + a[1]; lc = null; break; }
        case 'A': { svgArc(p, cx, cy, a[0], a[1], a[2], a[3], a[4], ox + a[5], oy + a[6]); cx = ox + a[5]; cy = oy + a[6]; lc = lq = null; break; }
        default: return;
      }
    }
  }
  // SVG endpoint arc → centre parameterisation (SVG 2 §B.2.4).
  function svgArc(p, x1, y1, rx, ry, phi, large, sweep, x2, y2) {
    if (x1 === x2 && y1 === y2) return;
    rx = Math.abs(rx); ry = Math.abs(ry);
    if (!rx || !ry) { p.lineTo(x2, y2); return; }
    const r = phi * Math.PI / 180, cr = Math.cos(r), sr = Math.sin(r);
    const dx = (x1 - x2) / 2, dy = (y1 - y2) / 2;
    const x1p = cr * dx + sr * dy, y1p = -sr * dx + cr * dy;
    const lam = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if (lam > 1) { rx *= Math.sqrt(lam); ry *= Math.sqrt(lam); }
    const sign = (large ? 1 : 0) === (sweep ? 1 : 0) ? -1 : 1;
    const num = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
    const co = sign * Math.sqrt(Math.max(0, num / (rx * rx * y1p * y1p + ry * ry * x1p * x1p)));
    const cxp = co * rx * y1p / ry, cyp = -co * ry * x1p / rx;
    const cx = cr * cxp - sr * cyp + (x1 + x2) / 2, cy = sr * cxp + cr * cyp + (y1 + y2) / 2;
    const ang = (ux, uy, vx, vy) => Math.atan2(ux * vy - uy * vx, ux * vx + uy * vy);
    const t1 = ang(1, 0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let dt = ang((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry);
    if (!sweep && dt > 0) dt -= TAU; else if (sweep && dt < 0) dt += TAU;
    p.ellipse(cx, cy, rx, ry, r, t1, t1 + dt, !sweep);
  }

  // ---- styles -----------------------------------------------------------------------------
  // CSS colours parse in the host; serialised as Chrome does: #rrggbb when
  // opaque, rgba(r, g, b, a) otherwise.
  const colorCache = new Map();
  function parseColor(s) {
    s = String(s);
    let c = colorCache.get(s);
    if (c === undefined) {
      c = H('cvColor', s);
      if (colorCache.size > 500) colorCache.clear();
      colorCache.set(s, c);
    }
    return c;
  }
  function alphaText(a) {
    const a8 = Math.round(a * 255);
    for (let digits = 1; digits <= 6; digits++) {
      const t = Number((a8 / 255).toFixed(digits));
      if (Math.round(t * 255) === a8) return String(t);
    }
    return String(a8 / 255);
  }
  const serializeColor = ([r, g2, b, a]) => (a >= 1
    ? '#' + [r, g2, b].map((v) => Math.round(v).toString(16).padStart(2, '0')).join('')
    : `rgba(${Math.round(r)}, ${Math.round(g2)}, ${Math.round(b)}, ${alphaText(a)})`);

  class CanvasGradient {
    addColorStop(offset, color) {
      offset = Number(offset);
      if (!Number.isFinite(offset)) throw new TypeError("Failed to execute 'addColorStop' on 'CanvasGradient': The provided double value is non-finite.");
      if (offset < 0 || offset > 1) throw domError('IndexSizeError', `Failed to execute 'addColorStop' on 'CanvasGradient': The provided value (${offset}) is outside the range (0.0, 1.0).`);
      const c = parseColor(color);
      if (!c) throw domError('SyntaxError', `Failed to execute 'addColorStop' on 'CanvasGradient': The value provided ('${String(color)}') could not be parsed as a color.`);
      const stops = this[$$stops];
      let i = stops.length;
      while (i > 0 && stops[i - 1][0] > offset) i--;
      stops.splice(i, 0, [offset, ...c]);
    }
  }
  tag(CanvasGradient.prototype, 'CanvasGradient');
  const makeGradient = (kind, args) => {
    const gr = Object.create(CanvasGradient.prototype);
    hidden(gr, { [$$kind]: kind, [$$args]: args, [$$stops]: [] });
    return gr;
  };
  class CanvasPattern {
    setTransform(m) { const t = m === undefined ? ID : fromInit(m); if (finite(...t)) this[$$m] = t; }
  }
  tag(CanvasPattern.prototype, 'CanvasPattern');

  // The paint for a style; `base` maps the style's space (user space) to
  // the space the host draws in.
  function paintOf(style, base) {
    if (Array.isArray(style)) return ['c', ...style];
    if (style instanceof CanvasGradient) {
      const stops = style[$$stops].flat();
      if (!stops.length) return ['c', 0, 0, 0, 0];
      const a = style[$$args];
      // A degenerate gradient paints nothing (§4.12.5.1.9).
      if (style[$$kind] === 'l' && a[0] === a[2] && a[1] === a[3]) return ['c', 0, 0, 0, 0];
      if (style[$$kind] === 'r' && a[0] === a[3] && a[1] === a[4] && a[2] === a[5]) return ['c', 0, 0, 0, 0];
      if (style[$$kind] === 'l') return ['l', a[0], a[1], a[2], a[3], stops, base];
      if (style[$$kind] === 'r') return ['r', a[0], a[1], a[2], a[3], a[4], a[5], stops, base];
      return ['k', a[0], a[1], a[2], stops, base];
    }
    return ['p', style[$$kind], style[$$src], style[$$rep], mul(base, style[$$m])];
  }

  // ---- ImageData (HTML §4.12.5.1.15) -----------------------------------------------------
  class ImageData {
    constructor(a, b, c) {
      let w, h, data;
      if (a instanceof Uint8ClampedArray) {
        data = a;
        w = b >>> 0;
        if (!w) throw domError('IndexSizeError', "Failed to construct 'ImageData': The source width is zero or not a number.");
        if (data.length === 0 || data.length % 4) throw domError('InvalidStateError', "Failed to construct 'ImageData': The input data length is not a multiple of 4.");
        if ((data.length / 4) % w) throw domError('IndexSizeError', "Failed to construct 'ImageData': The input data length is not a multiple of (4 * width).");
        h = data.length / 4 / w;
        if (c !== undefined && c >>> 0 !== h) throw domError('IndexSizeError', "Failed to construct 'ImageData': The input data length is not equal to (4 * width * height).");
      } else {
        w = a >>> 0; h = b >>> 0;
        if (!w) throw domError('IndexSizeError', "Failed to construct 'ImageData': The source width is zero or not a number.");
        if (!h) throw domError('IndexSizeError', "Failed to construct 'ImageData': The source height is zero or not a number.");
        data = new Uint8ClampedArray(w * h * 4);
      }
      hidden(this, { [$$w]: w, [$$h]: h, [$$d]: data });
    }
    get width() { return this[$$w]; }
    get height() { return this[$$h]; }
    get data() { return this[$$d]; }
    get colorSpace() { return 'srgb'; }
  }
  tag(ImageData.prototype, 'ImageData');

  class TextMetrics {}
  const METRIC_NAMES = ['width', 'actualBoundingBoxLeft', 'actualBoundingBoxRight', 'fontBoundingBoxAscent', 'fontBoundingBoxDescent',
    'actualBoundingBoxAscent', 'actualBoundingBoxDescent', 'emHeightAscent', 'emHeightDescent', 'hangingBaseline', 'alphabeticBaseline', 'ideographicBaseline'];
  METRIC_NAMES.forEach((k, i) => Object.defineProperty(TextMetrics.prototype, k, { get() { return this[$$m][i]; }, configurable: true, enumerable: true }));
  tag(TextMetrics.prototype, 'TextMetrics');

  // ImageBitmap: pixels copied into a canvas of its own.
  class ImageBitmap {
    get width() { return this[$$c] ? this[$$w] : 0; }
    get height() { return this[$$c] ? this[$$h] : 0; }
    close() { this[$$c] = null; }
  }
  tag(ImageBitmap.prototype, 'ImageBitmap');

  // ---- image sources (HTML §4.12.5.1.14 "check the usability of the image") -----------------
  // → [kind, node id, width, height], null when the image is not ready
  // (nothing is drawn), or throws for a broken or detached one.
  function sourceOf(img, method) {
    if (img instanceof g.HTMLImageElement) {
      const st = imageState(img);
      if (st.status === 'error') throw domError('InvalidStateError', `Failed to execute '${method}' on 'CanvasRenderingContext2D': The HTMLImageElement provided is in the 'broken' state.`);
      if (st.status !== 'ok') return null;
      return ['img', nid(img), st.w, st.h];
    }
    if (img instanceof g.HTMLCanvasElement) {
      const [w, h] = canvasSize(img);
      if (!w || !h) throw domError('InvalidStateError', `Failed to execute '${method}' on 'CanvasRenderingContext2D': The image argument is a canvas element with a width or height of 0.`);
      surfaceOf(img);
      return ['cv', nid(img), w, h];
    }
    if (img instanceof ImageBitmap) {
      if (!img[$$c]) throw domError('InvalidStateError', `Failed to execute '${method}' on 'CanvasRenderingContext2D': The image source is detached.`);
      return ['cv', nid(img[$$c]), img[$$w], img[$$h]];
    }
    if (g.HTMLVideoElement && img instanceof g.HTMLVideoElement) return null; // no video frames
    throw new TypeError(`Failed to execute '${method}' on 'CanvasRenderingContext2D': The provided value is not of type '(CSSImageValue or HTMLCanvasElement or HTMLImageElement or HTMLVideoElement or ImageBitmap or OffscreenCanvas or SVGImageElement or VideoFrame)'.`);
  }

  // ---- the context -------------------------------------------------------------------------
  const contexts = new WeakMap(); // canvas → context
  const surfaces = new WeakMap(); // canvas → [width, height] of its bitmap
  function surfaceOf(canvas, opaque) {
    let s = surfaces.get(canvas);
    if (!s) {
      s = canvasSize(canvas);
      H('cvInit', nid(canvas), s[0], s[1], !!opaque);
      surfaces.set(canvas, s);
    }
    return s;
  }
  const COMPOSITE = ['source-over', 'source-in', 'source-out', 'source-atop', 'destination-over', 'destination-in', 'destination-out',
    'destination-atop', 'lighter', 'copy', 'xor', 'multiply', 'screen', 'overlay', 'darken', 'lighten', 'color-dodge', 'color-burn',
    'hard-light', 'soft-light', 'difference', 'exclusion', 'hue', 'saturation', 'color', 'luminosity'];
  const freshState = () => ({
    fill: [0, 0, 0, 1], stroke: [0, 0, 0, 1], alpha: 1, op: 'source-over', lineWidth: 1, lineCap: 'butt', lineJoin: 'miter', miter: 10,
    dash: [], dashOffset: 0, shadowColor: [0, 0, 0, 0], shadowBlur: 0, shadowOffsetX: 0, shadowOffsetY: 0, font: '10px sans-serif',
    textAlign: 'start', textBaseline: 'alphabetic', direction: 'inherit', smoothing: true, smoothingQuality: 'low', m: ID.slice(),
    filter: 'none', letterSpacing: '0px', wordSpacing: '0px', fontKerning: 'auto', fontStretch: 'normal', fontVariantCaps: 'normal',
    textRendering: 'auto', lang: 'inherit',
  });
  const copyState = (s) => Object.assign({}, s, { dash: s.dash.slice(), m: s.m.slice() });
  const N = (name) => `Failed to execute '${name}' on 'CanvasRenderingContext2D'`;

  class CanvasRenderingContext2D {
    get canvas() { return this[$$canvas]; }
    [$$path]() { return this[$$p]; }
    [$$m]() { return this[$$s].m; }
    [$$id]() { this[$$touched] = true; surfaceOf(this[$$canvas], !this[$$attrs].alpha); return nid(this[$$canvas]); }
    [$$state]() {
      const s = this[$$s];
      return [s.alpha, s.op, s.smoothing, s.shadowColor, s.shadowBlur, s.shadowOffsetX, s.shadowOffsetY];
    }
    [$$strokeStyle]() { const s = this[$$s]; return [s.lineWidth, s.lineCap, s.lineJoin, s.miter, s.dash, s.dashOffset]; }
    // The device-space path for a Path2D argument, or the current path.
    [$$target](path) { if (path === undefined) return this[$$p]; const p = new PathData(); p.append(path[$$p], this[$$s].m); return p; }

    // State (§4.12.5.1.3).
    save() { this[$$stack].push(copyState(this[$$s])); H('cvSave', this[$$id]()); }
    restore() { if (!this[$$stack].length) return; this[$$s] = this[$$stack].pop(); H('cvRestore', this[$$id]()); }
    reset() {
      this[$$s] = freshState(); this[$$stack] = []; this[$$p] = new PathData();
      surfaces.delete(this[$$canvas]);
      this[$$id]();
    }
    isContextLost() { return false; }
    getContextAttributes() { return Object.assign({}, this[$$attrs], { toneMapping: Object.assign({}, this[$$attrs].toneMapping) }); }

    // Transformations (§4.12.5.1.6).
    scale(x, y) { if (finite(x, y)) this[$$s].m = mul(this[$$s].m, [x, 0, 0, y, 0, 0]); }
    rotate(a) { if (finite(a)) this[$$s].m = mul(this[$$s].m, [Math.cos(a), Math.sin(a), -Math.sin(a), Math.cos(a), 0, 0]); }
    translate(x, y) { if (finite(x, y)) this[$$s].m = mul(this[$$s].m, [1, 0, 0, 1, x, y]); }
    transform(a, b, c, d, e, f) { if (finite(a, b, c, d, e, f)) this[$$s].m = mul(this[$$s].m, [a, b, c, d, e, f]); }
    setTransform(a, b, c, d, e, f) {
      if (arguments.length <= 1) { const t = fromInit(a); if (finite(...t)) this[$$s].m = t; return; }
      if (finite(a, b, c, d, e, f)) this[$$s].m = [a, b, c, d, e, f];
    }
    resetTransform() { this[$$s].m = ID.slice(); }
    getTransform() { return new DOMMatrix(this[$$s].m); }

    // Rectangles (§4.12.5.1.10).
    [$$rect](x, y, w, h) {
      const p = new PathData(), m = this[$$s].m;
      p.move(...apply(m, x, y)); p.line(...apply(m, x + w, y)); p.line(...apply(m, x + w, y + h)); p.line(...apply(m, x, y + h)); p.close();
      return p;
    }
    clearRect(x, y, w, h) {
      if (!finite(x, y, w, h) || !w || !h || !invertible(this[$$s].m)) return;
      H('cvClear', this[$$id](), this[$$rect](x, y, w, h).cmds);
    }
    fillRect(x, y, w, h) {
      if (!finite(x, y, w, h) || !w || !h || !invertible(this[$$s].m)) return;
      H('cvFill', this[$$id](), this[$$rect](x, y, w, h).cmds, 'nonzero', paintOf(this[$$s].fill, this[$$s].m), this[$$state]());
    }
    strokeRect(x, y, w, h) {
      if (!finite(x, y, w, h) || (!w && !h) || !invertible(this[$$s].m)) return;
      H('cvStroke', this[$$id](), this[$$rect](x, y, w, h).cmds, paintOf(this[$$s].stroke, ID), this[$$state](), this[$$s].m, this[$$strokeStyle]());
    }

    // Paths (§4.12.5.1.13).
    beginPath() { this[$$p] = new PathData(); }
    fill(a, b) {
      const [path, rule] = a instanceof Path2D ? [a, b] : [undefined, a];
      if (!invertible(this[$$s].m) && path === undefined) return;
      H('cvFill', this[$$id](), this[$$target](path).cmds, fillRule(rule, 'fill'), paintOf(this[$$s].fill, this[$$s].m), this[$$state]());
    }
    stroke(path) {
      if (!invertible(this[$$s].m)) return;
      H('cvStroke', this[$$id](), this[$$target](path).cmds, paintOf(this[$$s].stroke, ID), this[$$state](), this[$$s].m, this[$$strokeStyle]());
    }
    clip(a, b) {
      const [path, rule] = a instanceof Path2D ? [a, b] : [undefined, a];
      H('cvClip', this[$$id](), this[$$target](path).cmds, fillRule(rule, 'clip'));
    }
    isPointInPath(a, b, c, d) {
      const [path, x, y, rule] = a instanceof Path2D ? [a, b, c, d] : [undefined, a, b, c];
      if (!finite(x, y)) return false;
      return H('cvInPath', this[$$target](path).cmds, x, y, fillRule(rule, 'isPointInPath'));
    }
    isPointInStroke(a, b, c) {
      const [path, x, y] = a instanceof Path2D ? [a, b, c] : [undefined, a, b];
      if (!finite(x, y)) return false;
      return H('cvInStroke', this[$$target](path).cmds, x, y, this[$$s].m, this[$$strokeStyle]());
    }
    drawFocusIfNeeded() {}
    scrollPathIntoView() {}

    // Line styles (§4.12.5.1.4).
    setLineDash(segments) {
      const list = Array.from(segments, Number);
      if (!list.every((v) => Number.isFinite(v) && v >= 0)) return;
      this[$$s].dash = list.length % 2 ? list.concat(list) : list;
    }
    getLineDash() { return this[$$s].dash.slice(); }

    // Fill and stroke styles (§4.12.5.1.9).
    createLinearGradient(x0, y0, x1, y1) {
      const v = [x0, y0, x1, y1].map(Number);
      if (!finite(...v)) throw new TypeError(`${N('createLinearGradient')}: The provided double value is non-finite.`);
      return makeGradient('l', v);
    }
    createRadialGradient(x0, y0, r0, x1, y1, r1) {
      const v = [x0, y0, r0, x1, y1, r1].map(Number);
      if (!finite(...v)) throw new TypeError(`${N('createRadialGradient')}: The provided double value is non-finite.`);
      if (v[2] < 0 || v[5] < 0) throw domError('IndexSizeError', `${N('createRadialGradient')}: The ${v[2] < 0 ? 'r0' : 'r1'} provided is less than 0.`);
      return makeGradient('r', v);
    }
    createConicGradient(angle, x, y) {
      const v = [angle, x, y].map(Number);
      if (!finite(...v)) throw new TypeError(`${N('createConicGradient')}: The provided double value is non-finite.`);
      return makeGradient('k', v);
    }
    createPattern(image, repetition) {
      const src = sourceOf(image, 'createPattern');
      repetition = repetition === null || repetition === undefined ? '' : String(repetition);
      if (repetition === '') repetition = 'repeat';
      if (!['repeat', 'repeat-x', 'repeat-y', 'no-repeat'].includes(repetition)) {
        throw domError('SyntaxError', `${N('createPattern')}: The provided type ('${repetition}') is not one of 'repeat', 'no-repeat', 'repeat-x', or 'repeat-y'.`);
      }
      if (!src) return null;
      // A pattern keeps the source's pixels as they are now.
      let [kind, id] = src;
      if (kind === 'cv') {
        const copy = document.createElement('canvas');
        copy.width = src[2]; copy.height = src[3];
        copy.getContext('2d').drawImage(image instanceof ImageBitmap ? image : image, 0, 0);
        id = nid(copy);
        hidden(copy, { [$$keep]: true });
        kindHold.add(copy);
      }
      const p = Object.create(CanvasPattern.prototype);
      hidden(p, { [$$kind]: kind, [$$src]: id, [$$rep]: repetition, [$$m]: ID.slice() });
      return p;
    }

    // Drawing images (§4.12.5.1.14).
    drawImage(image, ...a) {
      if (a.length !== 2 && a.length !== 4 && a.length !== 8) throw new TypeError(`${N('drawImage')}: Valid arities are: [3, 5, 9], but ${a.length + 1} arguments provided.`);
      const src = sourceOf(image, 'drawImage');
      if (!src) return;
      const [kind, id, iw, ih] = src;
      a = a.map(Number);
      if (!finite(...a)) return;
      let sx = 0, sy = 0, sw = iw, sh = ih, dx, dy, dw, dh;
      if (a.length === 2) [dx, dy, dw, dh] = [a[0], a[1], iw, ih];
      else if (a.length === 4) [dx, dy, dw, dh] = a;
      else [sx, sy, sw, sh, dx, dy, dw, dh] = a;
      if (!sw || !sh || !dw || !dh) return;
      // Normalise negative sizes, then clip the source to the image and the
      // destination with it (§4.12.5.1.14 step 5).
      if (sw < 0) { sx += sw; sw = -sw; }
      if (sh < 0) { sy += sh; sh = -sh; }
      if (dw < 0) { dx += dw; dw = -dw; }
      if (dh < 0) { dy += dh; dh = -dh; }
      const fx = dw / sw, fy = dh / sh;
      if (sx < 0) { dx -= sx * fx; dw += sx * fx; sw += sx; sx = 0; }
      if (sy < 0) { dy -= sy * fy; dh += sy * fy; sh += sy; sy = 0; }
      if (sx + sw > iw) { dw -= (sx + sw - iw) * fx; sw = iw - sx; }
      if (sy + sh > ih) { dh -= (sy + sh - ih) * fy; sh = ih - sy; }
      if (sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0) return;
      H('cvImage', this[$$id](), kind, id, [sx, sy, sw, sh], [dx, dy, dw, dh], this[$$s].m, this[$$state]());
    }

    // Text (§4.12.5.1.11, §4.12.5.1.12).
    fillText(t, x, y, maxWidth) { this[$$text]('fill', t, x, y, maxWidth); }
    strokeText(t, x, y, maxWidth) { this[$$text]('stroke', t, x, y, maxWidth); }
    [$$text](mode, t, x, y, maxWidth) {
      if (!finite(x, y) || (maxWidth !== undefined && (!Number.isFinite(+maxWidth) || +maxWidth <= 0))) return;
      const s = this[$$s];
      const style = mode === 'fill' ? s.fill : s.stroke;
      H('cvText', this[$$id](), mode, String(t), x, y, s.font, s.textAlign, s.textBaseline, this[$$dir](), maxWidth === undefined ? null : +maxWidth,
        paintOf(style, ID), this[$$state](), s.m, this[$$strokeStyle]());
    }
    [$$dir]() { return this[$$s].direction === 'rtl' ? 'rtl' : this[$$s].direction === 'ltr' ? 'ltr' : (this[$$canvas].closest && this[$$canvas].closest('[dir=rtl]') ? 'rtl' : 'ltr'); }
    measureText(t) {
      const s = this[$$s];
      const m = Object.create(TextMetrics.prototype);
      hidden(m, { [$$m]: H('cvMeasure', String(t), s.font, s.textAlign, s.textBaseline, this[$$dir]()) });
      return m;
    }

    // Pixel manipulation (§4.12.5.1.15).
    createImageData(a, b, settings) {
      if (a instanceof ImageData) return new ImageData(a.width, a.height);
      const w = Math.abs(Math.trunc(Number(a))), h = Math.abs(Math.trunc(Number(b)));
      if (!w || !h) throw domError('IndexSizeError', `${N('createImageData')}: The source ${!w ? 'width' : 'height'} is 0.`);
      void settings;
      return new ImageData(w, h);
    }
    getImageData(sx, sy, sw, sh) {
      const v = [sx, sy, sw, sh].map(Number);
      if (!finite(...v)) throw new TypeError(`${N('getImageData')}: The provided double value is non-finite.`);
      [sx, sy, sw, sh] = v.map(Math.trunc);
      if (!sw || !sh) throw domError('IndexSizeError', `${N('getImageData')}: The source ${!sw ? 'width' : 'height'} is 0.`);
      // Chrome reads transparent black from a context nothing has used yet,
      // even an opaque one: its backing store does not exist until then.
      if (!this[$$touched]) return new ImageData(Math.abs(sw), Math.abs(sh));
      const id = this[$$id]();
      if (H('cvTainted', id)) throw domError('SecurityError', `${N('getImageData')}: The canvas has been tainted by cross-origin data.`);
      if (sw < 0) { sx += sw; sw = -sw; }
      if (sh < 0) { sy += sh; sh = -sh; }
      const bytes = H('cvGet', id, sx, sy, sw, sh);
      const data = new Uint8ClampedArray(sw * sh * 4);
      for (let i = 0; i < data.length; i++) data[i] = bytes.charCodeAt(i);
      return new ImageData(data, sw, sh);
    }
    putImageData(img, dx, dy, x = 0, y = 0, w, h) {
      if (!(img instanceof ImageData)) throw new TypeError(`${N('putImageData')}: parameter 1 is not of type 'ImageData'.`);
      if (w === undefined) w = img.width;
      if (h === undefined) h = img.height;
      const v = [dx, dy, x, y, w, h].map(Number);
      if (!finite(...v)) throw new TypeError(`${N('putImageData')}: The provided double value is non-finite.`);
      [dx, dy, x, y, w, h] = v.map(Math.trunc);
      if (w < 0) { x += w; w = -w; }
      if (h < 0) { y += h; h = -h; }
      const x0 = Math.max(0, x), y0 = Math.max(0, y);
      const x1 = Math.min(img.width, x + w), y1 = Math.min(img.height, y + h);
      if (x1 <= x0 || y1 <= y0) return;
      H('cvPut', this[$$id](), bytesToStr(new Uint8Array(img.data.buffer, img.data.byteOffset, img.data.length)), img.width, img.height, dx, dy, x0, y0, x1 - x0, y1 - y0);
    }
  }
  Object.assign(CanvasRenderingContext2D.prototype, pathMethods);
  for (const k of Object.keys(pathMethods)) Object.defineProperty(CanvasRenderingContext2D.prototype, k, { enumerable: false });
  tag(CanvasRenderingContext2D.prototype, 'CanvasRenderingContext2D');
  const kindHold = new Set(); // pattern snapshots stay alive
  function fillRule(r, method) {
    if (r === undefined) return 'nonzero';
    r = String(r);
    if (r !== 'nonzero' && r !== 'evenodd') throw new TypeError(`${N(method)}: The provided value '${r}' is not a valid enum value of type CanvasFillRule.`);
    return r;
  }

  // Attributes with validation: invalid values are ignored (§4.12.5.1).
  const prop = (name, get, set) => Object.defineProperty(CanvasRenderingContext2D.prototype, name, { get, set, configurable: true, enumerable: true });
  const styleProp = (name, key) => prop(name, function () {
    const v = this[$$s][key];
    return Array.isArray(v) ? serializeColor(v) : v;
  }, function (v) {
    if (v instanceof CanvasGradient || v instanceof CanvasPattern) { this[$$s][key] = v; return; }
    const c = parseColor(v);
    if (c) this[$$s][key] = c;
  });
  styleProp('fillStyle', 'fill');
  styleProp('strokeStyle', 'stroke');
  prop('shadowColor', function () { return serializeColor(this[$$s].shadowColor); }, function (v) { const c = parseColor(v); if (c) this[$$s].shadowColor = c; });
  const numProp = (name, key, ok) => prop(name, function () { return this[$$s][key]; }, function (v) { v = Number(v); if (Number.isFinite(v) && ok(v)) this[$$s][key] = v; });
  numProp('globalAlpha', 'alpha', (v) => v >= 0 && v <= 1);
  numProp('lineWidth', 'lineWidth', (v) => v > 0);
  numProp('miterLimit', 'miter', (v) => v > 0);
  numProp('lineDashOffset', 'dashOffset', () => true);
  numProp('shadowBlur', 'shadowBlur', (v) => v >= 0);
  numProp('shadowOffsetX', 'shadowOffsetX', () => true);
  numProp('shadowOffsetY', 'shadowOffsetY', () => true);
  const enumProp = (name, key, values) => prop(name, function () { return this[$$s][key]; }, function (v) { v = String(v); if (values.includes(v)) this[$$s][key] = v; });
  enumProp('globalCompositeOperation', 'op', COMPOSITE);
  enumProp('lineCap', 'lineCap', ['butt', 'round', 'square']);
  enumProp('lineJoin', 'lineJoin', ['round', 'bevel', 'miter']);
  enumProp('textAlign', 'textAlign', ['start', 'end', 'left', 'right', 'center']);
  enumProp('textBaseline', 'textBaseline', ['top', 'hanging', 'middle', 'alphabetic', 'ideographic', 'bottom']);
  enumProp('direction', 'direction', ['ltr', 'rtl', 'inherit']);
  enumProp('imageSmoothingQuality', 'smoothingQuality', ['low', 'medium', 'high']);
  enumProp('fontKerning', 'fontKerning', ['auto', 'normal', 'none']);
  enumProp('fontStretch', 'fontStretch', ['ultra-condensed', 'extra-condensed', 'condensed', 'semi-condensed', 'normal', 'semi-expanded', 'expanded', 'extra-expanded', 'ultra-expanded']);
  enumProp('fontVariantCaps', 'fontVariantCaps', ['normal', 'small-caps', 'all-small-caps', 'petite-caps', 'all-petite-caps', 'unicase', 'titling-caps']);
  enumProp('textRendering', 'textRendering', ['auto', 'optimizeSpeed', 'optimizeLegibility', 'geometricPrecision']);
  prop('imageSmoothingEnabled', function () { return this[$$s].smoothing; }, function (v) { this[$$s].smoothing = !!v; });
  prop('filter', function () { return this[$$s].filter; }, function (v) { this[$$s].filter = String(v); }); // stored, not applied
  prop('lang', function () { return this[$$s].lang; }, function (v) { this[$$s].lang = String(v); });
  for (const k of ['letterSpacing', 'wordSpacing']) {
    prop(k, function () { return this[$$s][k]; }, function (v) { v = String(v); if (/^-?(\d+\.?\d*|\.\d+)px$/.test(v)) this[$$s][k] = v; });
  }
  prop('font', function () { return this[$$s].font; }, function (v) { const f = H('cvFont', String(v)); if (f) this[$$s].font = f; });

  // ---- HTMLCanvasElement (§4.12.5) -----------------------------------------------------------
  const ctxTypes = new WeakMap(); // canvas → the context type it has
  // Workers have no canvas elements (and no OffscreenCanvas here).
  if (g.HTMLCanvasElement) hidden(g.HTMLCanvasElement.prototype, {
    getContext(type, attrs) {
      if (arguments.length === 0) throw new TypeError("Failed to execute 'getContext' on 'HTMLCanvasElement': 1 argument required, but only 0 present.");
      type = String(type);
      // "experimental-webgl" is the same context mode as "webgl".
      const mode = type === 'experimental-webgl' ? 'webgl' : type;
      const had = ctxTypes.get(this);
      if (had && had !== mode) return null;
      if (mode === 'webgl' || mode === 'webgl2') {
        let c = contexts.get(this);
        if (!c) {
          c = webgl().create(this, mode, attrs);
          if (!c) return null;
          contexts.set(this, c);
          ctxTypes.set(this, mode);
        }
        return c;
      }
      if (mode === 'webgpu') {
        let c = contexts.get(this);
        if (!c) {
          c = webgpu().create(this);
          contexts.set(this, c);
          ctxTypes.set(this, mode);
        }
        return c;
      }
      if (type !== '2d') return null; // no bitmaprenderer
      let c = contexts.get(this);
      if (!c) {
        const a = attrs || {};
        c = Object.create(CanvasRenderingContext2D.prototype);
        hidden(c, {
          [$$canvas]: this, [$$s]: freshState(), [$$stack]: [], [$$p]: new PathData(), [$$touched]: false,
          [$$attrs]: { alpha: a.alpha === undefined ? true : !!a.alpha, colorSpace: 'srgb', colorType: 'unorm8', desynchronized: !!a.desynchronized, toneMapping: { mode: 'standard' }, willReadFrequently: !!a.willReadFrequently },
        });
        contexts.set(this, c);
        ctxTypes.set(this, type);
        surfaces.delete(this);
        surfaceOf(this, !c[$$attrs].alpha);
      }
      return c;
    },
    toDataURL(type, quality) {
      surfaceOf(this);
      if (H('cvTainted', nid(this))) throw domError('SecurityError', "Failed to execute 'toDataURL' on 'HTMLCanvasElement': Tainted canvases may not be exported.");
      return H('cvEncode', nid(this), type === undefined ? 'image/png' : String(type), typeof quality === 'number' ? quality : null, true);
    },
    toBlob(callback, type, quality) {
      if (typeof callback !== 'function') throw new TypeError("Failed to execute 'toBlob' on 'HTMLCanvasElement': The callback provided as parameter 1 is not a function.");
      surfaceOf(this);
      if (H('cvTainted', nid(this))) throw domError('SecurityError', "Failed to execute 'toBlob' on 'HTMLCanvasElement': Tainted canvases may not be exported.");
      const [w, h] = canvasSize(this);
      const r = w && h ? H('cvEncode', nid(this), type === undefined ? 'image/png' : String(type), typeof quality === 'number' ? quality : null, false) : null;
      addTimer(() => callback(r ? new Blob([strToBytes(r[1])], { type: r[0] }) : null), 0, [], false);
    },
    captureStream() { throw domError('NotSupportedError', "Failed to execute 'captureStream' on 'HTMLCanvasElement': Not supported."); },
    transferControlToOffscreen() { throw domError('NotSupportedError', "Failed to execute 'transferControlToOffscreen' on 'HTMLCanvasElement': Not supported."); },
  });
  if (g.HTMLCanvasElement) {
    for (const k of ['getContext', 'toDataURL', 'toBlob', 'captureStream', 'transferControlToOffscreen']) {
      Object.defineProperty(g.HTMLCanvasElement.prototype, k, Object.assign(Object.getOwnPropertyDescriptor(g.HTMLCanvasElement.prototype, k), { enumerable: true }));
    }
  }

  // createImageBitmap(source[, sx, sy, sw, sh][, options]) (§8.11.4): the
  // pixels copied into a detached canvas.
  function createImageBitmap(source, ...rest) {
    return new Promise((resolve, reject) => {
      try {
        let w, h, draw;
        if (source instanceof ImageData) {
          [w, h] = [source.width, source.height];
          draw = (ctx) => ctx.putImageData(source, 0, 0);
        } else if (source instanceof Blob) {
          const img = document.createElement('img');
          img.onload = () => createImageBitmap(img, ...rest).then(resolve, reject);
          img.onerror = () => reject(domError('InvalidStateError', "Failed to execute 'createImageBitmap' on 'Window': The source image could not be decoded."));
          img.src = URL.createObjectURL(source);
          return;
        } else {
          const src = sourceOf(source, 'createImageBitmap');
          if (!src) throw domError('InvalidStateError', "Failed to execute 'createImageBitmap' on 'Window': The image element contains no image data.");
          [w, h] = [src[2], src[3]];
          draw = (ctx, sx, sy, sw, sh) => ctx.drawImage(source, sx, sy, sw, sh, 0, 0, sw, sh);
        }
        let [sx, sy, sw, sh] = rest.length >= 4 ? rest.slice(0, 4).map(Number) : [0, 0, w, h];
        if (rest.length >= 4 && (!sw || !sh)) throw new RangeError(`Failed to execute 'createImageBitmap' on 'Window': The crop rect ${!sw ? 'width' : 'height'} is 0.`);
        if (sw < 0) { sx += sw; sw = -sw; }
        if (sh < 0) { sy += sh; sh = -sh; }
        const c = document.createElement('canvas');
        c.width = sw; c.height = sh;
        const ctx = c.getContext('2d');
        if (source instanceof ImageData) ctx.putImageData(source, -sx, -sy);
        else draw(ctx, sx, sy, sw, sh);
        const bmp = Object.create(ImageBitmap.prototype);
        Object.defineProperties(bmp, { [$$c]: { value: c, writable: true }, [$$w]: { value: sw }, [$$h]: { value: sh } });
        resolve(bmp);
      } catch (e) { reject(e); }
    });
  }

  for (const [k, v] of Object.entries({
    CanvasRenderingContext2D, CanvasGradient, CanvasPattern, ImageData, Path2D, TextMetrics, DOMMatrix, DOMMatrixReadOnly, DOMPoint, DOMPointReadOnly,
    ImageBitmap, createImageBitmap,
  })) {
    define(k, { value: v, writable: true, configurable: true, enumerable: k === 'createImageBitmap' });
  }
  // Web IDL operations and attributes are enumerable, statics too (Web IDL
  // §3.7.3–3.7.6); class members are not.
  for (const C of [CanvasRenderingContext2D, CanvasGradient, CanvasPattern, ImageData, Path2D, DOMMatrix, DOMMatrixReadOnly, DOMPoint, DOMPointReadOnly, ImageBitmap]) {
    for (const o of [C, C.prototype]) {
      for (const k of Object.getOwnPropertyNames(o)) {
        if (/^(constructor|prototype|length|name|__.*)$/.test(k)) continue;
        const d = Object.getOwnPropertyDescriptor(o, k);
        if (!d.enumerable && d.configurable) Object.defineProperty(o, k, Object.assign(d, { enumerable: true }));
      }
    }
  }
  // Interfaces that pages may not construct.
  for (const C of [CanvasRenderingContext2D, CanvasGradient, CanvasPattern, TextMetrics, ImageBitmap]) {
    const proto = C.prototype;
    const ctor = { [C.name]: illegal(C.name) }[C.name];
    ctor.prototype = proto;
    Object.defineProperty(proto, 'constructor', { value: ctor, writable: true, configurable: true });
    define(C.name, { value: ctor, writable: true, configurable: true, enumerable: false });
  }

  // WebGL (webgl.js, FR-WEBGL-1), loaded on first use.
  let webglApi = null;
  function webgl() {
    if (!webglApi) {
      webglApi = (0, eval)(H('webglSource'))({
        H, g, domError, nid, canvasSize, sourceOf, bytesToStr, strToBytes, addTimer,
        // A WebGL canvas's surface exists from the start (the host made it).
        registerSurface: (c) => surfaces.set(c, canvasSize(c)),
      });
      for (const [k, v] of Object.entries(webglApi.globals)) define(k, { value: v, writable: true, configurable: true, enumerable: false });
    }
    return webglApi;
  }
  if (g.HTMLCanvasElement) {
    for (const k of ['WebGLRenderingContext', 'WebGL2RenderingContext', 'WebGLObject', 'WebGLBuffer', 'WebGLFramebuffer', 'WebGLProgram', 'WebGLRenderbuffer',
      'WebGLShader', 'WebGLTexture', 'WebGLUniformLocation', 'WebGLActiveInfo', 'WebGLShaderPrecisionFormat', 'WebGLVertexArrayObject', 'WebGLQuery',
      'WebGLSampler', 'WebGLSync', 'WebGLTransformFeedback', 'WebGLContextEvent']) {
      define(k, {
        configurable: true, enumerable: false,
        get() { return webgl().globals[k]; },
        set(v) { Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: false }); },
      });
    }
  }

  // WebGPU (webgpu.js, FR-WEBGPU-1), loaded on first use: by navigator.gpu,
  // a 'webgpu' context or a GPU* global.
  let webgpuApi = null;
  function webgpu() {
    if (!webgpuApi) {
      webgpuApi = (0, eval)(H('webgpuSource'))({
        H, g, domError, nid, canvasSize, sourceOf, bytesToStr, strToBytes, addTimer,
        registerSurface: (c) => surfaces.set(c, canvasSize(c)),
      });
      for (const [k, v] of Object.entries(webgpuApi.globals)) define(k, { value: v, writable: true, configurable: true, enumerable: false });
    }
    return webgpuApi;
  }
  const GPU_NAMES = ["GPU", "GPUAdapter", "GPUAdapterInfo", "GPUBindGroup", "GPUBindGroupLayout", "GPUBuffer", "GPUBufferUsage", "GPUCanvasContext", "GPUColorWrite", "GPUCommandBuffer", "GPUCommandEncoder", "GPUCompilationInfo", "GPUCompilationMessage", "GPUComputePassEncoder", "GPUComputePipeline", "GPUDevice", "GPUDeviceLostInfo", "GPUError", "GPUExternalTexture", "GPUInternalError", "GPUMapMode", "GPUOutOfMemoryError", "GPUPipelineError", "GPUPipelineLayout", "GPUQuerySet", "GPUQueue", "GPURenderBundle", "GPURenderBundleEncoder", "GPURenderPassEncoder", "GPURenderPipeline", "GPUSampler", "GPUShaderModule", "GPUShaderStage", "GPUSupportedFeatures", "GPUSupportedLimits", "GPUTexture", "GPUTextureUsage", "GPUTextureView", "GPUUncapturedErrorEvent", "GPUValidationError"];
  if (g.HTMLCanvasElement) {
    for (const k of GPU_NAMES) {
      define(k, {
        configurable: true, enumerable: false,
        get() { return webgpu().globals[k]; },
        set(v) { Object.defineProperty(g, k, { value: v, writable: true, configurable: true, enumerable: false }); },
      });
    }
  }

  return {
    // navigator.gpu.
    gpu: () => webgpu().gpu,
    // The canvas's width or height attribute was set: a new, blank bitmap
    // and a fresh drawing state (§4.12.5 "set bitmap dimensions").
    resized(canvas) {
      const mode = ctxTypes.get(canvas);
      // A WebGPU canvas's next texture takes the new size.
      if (mode === 'webgpu') return;
      if (mode === 'webgl' || mode === 'webgl2') {
        if (!contexts.get(canvas)) return;
        webglApi.resized(canvas);
        surfaces.set(canvas, canvasSize(canvas));
        return;
      }
      const c = contexts.get(canvas);
      if (c) {
        c[$$s] = freshState(); c[$$stack] = []; c[$$p] = new PathData();
        surfaces.delete(canvas);
        surfaceOf(canvas, !c[$$attrs].alpha);
      } else if (surfaces.has(canvas)) {
        surfaces.delete(canvas);
        surfaceOf(canvas);
      }
    },
  };
})
