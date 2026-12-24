// XPath 1.0 (DOM §8) and XML serialization (DOM Parsing and Serialization
// §3.2), loaded by the prelude on first use through the host op
// `xpathSource`. Evaluates to a function of the prelude's helpers.
'use strict';
(({ nid, kids, type, parent, root, elementById, templateContent, H, domError }) => {
  const HTML = 'http://www.w3.org/1999/xhtml';
  const XLINK = 'http://www.w3.org/1999/xlink';
  const VOID = new Set('area base br col embed hr img input link meta source track wbr basefont bgsound frame keygen param'.split(' '));

  // ---- the expression grammar (XPath 1.0 §3) ------------------------------
  const AXES = new Set('ancestor ancestor-or-self attribute child descendant descendant-or-self following following-sibling namespace parent preceding preceding-sibling self'.split(' '));
  const NODE_TYPES = new Set(['comment', 'text', 'processing-instruction', 'node']);
  // Each function: [fewest arguments, most].
  const ARITY = {
    last: [0, 0], position: [0, 0], count: [1, 1], id: [1, 1], 'local-name': [0, 1], 'namespace-uri': [0, 1], name: [0, 1],
    string: [0, 1], concat: [2, Infinity], 'starts-with': [2, 2], contains: [2, 2], 'substring-before': [2, 2], 'substring-after': [2, 2],
    substring: [2, 3], 'string-length': [0, 1], 'normalize-space': [0, 1], translate: [3, 3], boolean: [1, 1], not: [1, 1], true: [0, 0], false: [0, 0],
    lang: [1, 1], number: [0, 1], sum: [1, 1], floor: [1, 1], ceiling: [1, 1], round: [1, 1],
  };
  const NUMERIC = new Set(['last', 'position', 'count', 'string-length', 'number', 'sum', 'floor', 'ceiling', 'round']);
  const invalid = (text) => domError('SyntaxError', `The string '${text}' is not a valid XPath expression.`);
  const conversion = () => domError('SyntaxError', 'Type conversion failed while evaluating the expression.');

  // §3.7: tokens [kind, text]; a name or `*` after an operand is an operator.
  function tokens(text) {
    const re = /[ \t\r\n]*(?:(\d+(?:\.\d*)?|\.\d+)|"([^"]*)"|'([^']*)'|(\.\.|::|\/\/|!=|<=|>=|[()[\].@,/|+\-=<>*$:])|([\p{L}_][\p{L}\p{N}\p{M}_.\-·]*))/uy;
    const out = [];
    let at = 0;
    const end = text.replace(/[ \t\r\n]+$/, '').length;
    while (at < end) {
      re.lastIndex = at;
      const m = re.exec(text);
      if (!m) throw invalid(text);
      at = re.lastIndex;
      const prev = out[out.length - 1];
      const operand = prev && !(prev[0] === 'op' || (prev[0] === 'sym' && /^(::|[@([,$:])$/.test(prev[1])));
      if (m[1] !== undefined) out.push(['num', m[1]]);
      else if (m[2] !== undefined) out.push(['str', m[2]]);
      else if (m[3] !== undefined) out.push(['str', m[3]]);
      else if (m[4] !== undefined) {
        const s = m[4];
        if (s === '*') out.push(operand ? ['op', '*'] : ['name', '*']);
        else out.push([/^(\/\/?|\||\+|-|=|!=|<=?|>=?)$/.test(s) ? 'op' : 'sym', s]);
      } else if (operand) {
        if (!/^(and|or|mod|div)$/.test(m[5])) throw invalid(text);
        out.push(['op', m[5]]);
      } else out.push(['name', m[5]]);
    }
    return out;
  }

  function parse(text, resolve) {
    const toks = tokens(text);
    let i = 0;
    const fail = () => { throw invalid(text); };
    const is = (v, kind) => i < toks.length && toks[i][1] === v && toks[i][0] !== 'str' && toks[i][0] !== 'num' && (!kind || toks[i][0] === kind);
    const take = (v, kind) => (is(v, kind) ? (i += 1, true) : false);
    const need = (v) => { if (!take(v)) fail(); };
    const namespace = (prefix) => {
      const ns = resolve ? resolve(prefix) : null;
      if (!ns) throw domError('NamespaceError', `The string '${text}' contains unresolvable namespaces.`);
      return String(ns);
    };
    const LEVELS = [['or'], ['and'], ['=', '!='], ['<', '<=', '>', '>='], ['+', '-'], ['*', 'div', 'mod']];
    function binary(level) {
      if (level === LEVELS.length) return unary();
      let a = binary(level + 1);
      while (i < toks.length && toks[i][0] === 'op' && LEVELS[level].includes(toks[i][1])) {
        const op = toks[i][1];
        i += 1;
        a = { t: 'binary', op, a, b: binary(level + 1) };
      }
      return a;
    }
    function unary() {
      if (take('-')) return { t: 'negate', a: unary() };
      let a = path();
      while (take('|')) a = { t: 'union', a, b: path() };
      return a;
    }
    function path() {
      const tok = toks[i];
      if (!tok) fail();
      const next = toks[i + 1];
      const call = tok[0] === 'name' && !NODE_TYPES.has(tok[1]) && ((next && next[1] === '(' && next[0] === 'sym')
        || (next && next[1] === ':' && toks[i + 2] && toks[i + 3] && toks[i + 3][1] === '('));
      let from = null;
      if (call || tok[0] === 'num' || tok[0] === 'str' || is('(') || is('$')) {
        from = primary();
        const filters = predicates();
        if (filters.length) from = { t: 'filter', a: from, filters };
        if (!is('/') && !is('//')) return from;
      }
      const steps = [];
      const anywhere = { axis: 'descendant-or-self', test: { kind: 'node' }, filters: [] };
      const absolute = from === null && (is('/') || is('//'));
      if (absolute && is('/')) {
        i += 1;
        if (i >= toks.length || !(toks[i][0] === 'name' || is('.') || is('..') || is('@'))) return { t: 'path', from, absolute, steps };
        steps.push(step());
      } else if (!absolute && from === null) steps.push(step());
      while (is('/') || is('//')) {
        if (toks[i][1] === '//') steps.push(anywhere);
        i += 1;
        steps.push(step());
      }
      return { t: 'path', from, absolute, steps: steps.reduce(joinSteps, []) };
    }
    // `//x` is `descendant-or-self::node()/child::x`: a descendant step,
    // when no predicate counts positions among siblings.
    function joinSteps(out, s) {
      const last = out[out.length - 1];
      if (last && last.axis === 'descendant-or-self' && last.test.kind === 'node' && !last.filters.length && s.axis === 'child' && !s.filters.some(positional)) {
        out[out.length - 1] = { axis: 'descendant', test: s.test, filters: s.filters };
      } else out.push(s);
      return out;
    }
    function step() {
      if (take('.')) return { axis: 'self', test: { kind: 'node' }, filters: [] };
      if (take('..')) return { axis: 'parent', test: { kind: 'node' }, filters: [] };
      let axis = 'child';
      if (take('@')) axis = 'attribute';
      else if (toks[i + 1] && toks[i + 1][1] === '::' && toks[i + 1][0] === 'sym') {
        axis = toks[i][1];
        if (!AXES.has(axis)) fail();
        i += 2;
      }
      const tok = toks[i];
      if (!tok || tok[0] !== 'name') fail();
      i += 1;
      let test;
      if (NODE_TYPES.has(tok[1]) && is('(')) {
        i += 1;
        test = { kind: tok[1] };
        if (tok[1] === 'processing-instruction' && toks[i] && toks[i][0] === 'str') { test.name = toks[i][1]; i += 1; }
        need(')');
      } else if (tok[1] !== '*' && take(':')) {
        const local = toks[i];
        if (!local || local[0] !== 'name') fail();
        i += 1;
        test = { kind: 'name', name: local[1], ns: namespace(tok[1]) };
      } else test = { kind: 'name', name: tok[1], ns: null };
      return { axis, test, filters: predicates() };
    }
    function predicates() {
      const out = [];
      while (take('[')) { out.push(binary(0)); need(']'); }
      return out;
    }
    function primary() {
      const tok = toks[i];
      i += 1;
      if (tok[0] === 'num') return { t: 'number', v: Number(tok[1]) };
      if (tok[0] === 'str') return { t: 'string', v: tok[1] };
      if (tok[1] === '(') { const e = binary(0); need(')'); return e; }
      if (tok[1] === '$') {
        if (!toks[i] || toks[i][0] !== 'name' || toks[i][1] === '*') fail();
        i += 1;
        return { t: 'string', v: '' }; // no variables in the DOM's XPath: Chrome's are empty
      }
      if (take(':')) { namespace(tok[1]); fail(); }
      const name = tok[1];
      if (!Object.hasOwn(ARITY, name)) fail();
      need('(');
      const args = [];
      if (!is(')')) do args.push(binary(0)); while (take(','));
      need(')');
      if (args.length < ARITY[name][0] || args.length > ARITY[name][1]) fail();
      return { t: 'call', name, args };
    }
    const e = binary(0);
    if (i !== toks.length) fail();
    return e;
  }
  // Whether a predicate looks at the context position: its value is (or may
  // be) a number, or it calls `position()` or `last()` for this context.
  function positional(e) {
    const uses = (x) => {
      switch (x.t) {
        case 'call': return x.name === 'position' || x.name === 'last' || x.args.some(uses);
        case 'binary': case 'union': return uses(x.a) || uses(x.b);
        case 'negate': case 'filter': return uses(x.a);
        case 'path': return !!x.from && uses(x.from);
        default: return false;
      }
    };
    const numeric = e.t === 'number' || e.t === 'negate' || (e.t === 'call' && NUMERIC.has(e.name)) || (e.t === 'binary' && /^([+\-*]|div|mod)$/.test(e.op));
    return numeric || uses(e);
  }

  // ---- values: a number, a string, a boolean or a node set -----------------
  // A set of nodes without duplicates; `sorted` says it is in document order.
  const key = (n) => (type(n) === 2 ? `${n.ownerElement ? nid(n.ownerElement) : '?'}@${n.name}` : nid(n));
  class Nodes {
    constructor(nodes, sorted) { this.nodes = nodes; this.sorted = sorted || nodes.length < 2; }
    inOrder() {
      if (!this.sorted) {
        // Positions from a walk of the trees the nodes are in.
        const at = new Map();
        for (const n of this.nodes) {
          const r = root(type(n) === 2 ? n.ownerElement || n : n);
          if (at.has(nid(r))) continue;
          const stack = [r];
          while (stack.length) {
            const x = stack.pop();
            at.set(nid(x), at.size);
            const c = kids(x);
            for (let i = c.length - 1; i >= 0; i--) stack.push(c[i]);
          }
        }
        const place = (n) => {
          if (type(n) !== 2) return at.get(nid(n));
          const e = n.ownerElement;
          if (!e) return 0;
          const names = [...e.attributes].map((a) => a.name);
          return at.get(nid(e)) + (names.indexOf(n.name) + 1) / (names.length + 2);
        };
        const placed = this.nodes.map((n) => [place(n), n]);
        placed.sort((a, b) => a[0] - b[0]);
        this.nodes = placed.map((p) => p[1]);
        this.sorted = true;
      }
      return this.nodes;
    }
  }
  const textOf = (n) => {
    const t = type(n);
    if (t === 2) return n.value;
    if (t !== 9) return n.textContent || '';
    return kids(n).filter((c) => type(c) === 1).map((c) => c.textContent).join('');
  };
  const toStr = (v) => {
    if (typeof v === 'string') return v;
    if (typeof v === 'boolean') return v ? 'true' : 'false';
    if (v instanceof Nodes) return v.nodes.length ? textOf(v.inOrder()[0]) : '';
    if (v === 0) return '0';
    if (!Number.isFinite(v)) return String(v);
    const s = v.toPrecision(6); // Chrome's six significant digits
    return s.includes('e') || !s.includes('.') ? s : s.replace(/\.?0+$/, '');
  };
  const toNum = (v) => {
    if (typeof v === 'number') return v;
    if (typeof v === 'boolean') return v ? 1 : 0;
    const s = toStr(v).replace(/^[ \t\r\n]+|[ \t\r\n]+$/g, '');
    return /^-?(\d+(\.\d*)?|\.\d+)$/.test(s) ? Number(s) : NaN;
  };
  const toBool = (v) => (v instanceof Nodes ? v.nodes.length > 0 : typeof v === 'string' ? v !== '' : typeof v === 'number' ? v !== 0 && v === v : v);
  const toNodes = (v) => { if (!(v instanceof Nodes)) throw conversion(); return v; };

  function compare(op, a, b) {
    const test = (x, y) => {
      switch (op) {
        case '=': return x === y;
        case '!=': return x !== y;
        case '<': return x < y;
        case '<=': return x <= y;
        case '>': return x > y;
        default: return x >= y;
      }
    };
    const equality = op === '=' || op === '!=';
    const an = a instanceof Nodes, bn = b instanceof Nodes;
    if (an && bn) {
      const ys = b.nodes.map(textOf);
      return a.nodes.map(textOf).some((x) => ys.some((y) => (equality ? test(x, y) : test(toNum(x), toNum(y)))));
    }
    if (an || bn) {
      const other = an ? b : a;
      const each = (f) => (an ? a : b).nodes.some((n) => { const s = textOf(n); return an ? f(s, other) : f(other, s); });
      if (typeof other === 'boolean') return equality ? test(toBool(a), toBool(b)) : test(toNum(toBool(a)), toNum(toBool(b)));
      if (equality && typeof other === 'string') return each(test);
      return each((x, y) => test(toNum(x), toNum(y)));
    }
    if (!equality) return test(toNum(a), toNum(b));
    if (typeof a === 'boolean' || typeof b === 'boolean') return test(toBool(a), toBool(b));
    if (typeof a === 'number' || typeof b === 'number') return test(toNum(a), toNum(b));
    return test(a, b);
  }

  // ---- axes and node tests (§2.2, §2.3) ------------------------------------
  const up = (n) => (type(n) === 2 ? n.ownerElement : parent(n));
  function* descendants(n) {
    const stack = type(n) === 2 ? [] : kids(n).slice().reverse();
    while (stack.length) {
      const x = stack.pop();
      yield x;
      const c = kids(x);
      for (let i = c.length - 1; i >= 0; i--) stack.push(c[i]);
    }
  }
  function* siblings(n, forward) {
    const p = type(n) === 2 ? null : parent(n);
    if (!p) return;
    const c = kids(p);
    const id = nid(n);
    const at = c.findIndex((x) => nid(x) === id);
    if (forward) for (let i = at + 1; i < c.length; i++) yield c[i];
    else for (let i = at - 1; i >= 0; i--) yield c[i];
  }
  function* along(axis, n) {
    switch (axis) {
      case 'self': yield n; return;
      case 'child': if (type(n) !== 2) yield* kids(n); return;
      case 'parent': { const p = up(n); if (p) yield p; return; }
      case 'ancestor-or-self': yield n; // falls through
      case 'ancestor': for (let p = up(n); p; p = up(p)) yield p; return;
      case 'descendant-or-self': yield n; // falls through
      case 'descendant': yield* descendants(n); return;
      case 'attribute': if (type(n) === 1) yield* n.attributes; return;
      case 'following-sibling': yield* siblings(n, true); return;
      case 'preceding-sibling': yield* siblings(n, false); return;
      case 'following':
        if (type(n) === 2) { n = n.ownerElement; if (!n) return; yield* descendants(n); }
        for (let p = n; p; p = parent(p)) for (const s of siblings(p, true)) { yield s; yield* descendants(s); }
        return;
      case 'preceding':
        if (type(n) === 2) n = n.ownerElement;
        for (let p = n; p; p = parent(p)) for (const s of siblings(p, false)) { yield* [...descendants(s)].reverse(); yield s; }
        return;
      default: // namespace: no such nodes in the DOM
    }
  }
  const REVERSE = new Set(['ancestor', 'ancestor-or-self', 'preceding', 'preceding-sibling']);
  function matches(n, axis, test) {
    const t = type(n);
    switch (test.kind) {
      case 'node': return true;
      case 'text': return t === 3 || t === 4;
      case 'comment': return t === 8;
      case 'processing-instruction': return t === 7 && (test.name === undefined || n.target === test.name);
      default:
    }
    if (t !== (axis === 'attribute' ? 2 : 1)) return false;
    if (test.name === '*') return test.ns === null || n.namespaceURI === test.ns;
    if (t === 2) {
      if (test.ns === null) return n.name === test.name;
      return test.ns === XLINK && n.name === 'xlink:' + test.name;
    }
    // In an HTML document a name without a prefix is an HTML element's,
    // in any case.
    if (n.namespaceURI === HTML) return (test.ns === null || test.ns === HTML) && n.localName === test.name.toLowerCase();
    return test.ns === n.namespaceURI && n.localName === test.name;
  }
  function filter(nodes, filters, ctx) {
    for (const f of filters) {
      const size = nodes.length;
      nodes = nodes.filter((n, i) => {
        const v = evaluate(f, { node: n, position: i + 1, size });
        return typeof v === 'number' ? v === i + 1 : toBool(v);
      });
    }
    return nodes;
  }
  function walk(set, steps) {
    for (const s of steps) {
      const seen = new Set();
      const out = [];
      for (const n of set.nodes) {
        const found = [];
        for (const m of along(s.axis, n)) if (matches(m, s.axis, s.test)) found.push(m);
        for (const m of filter(found, s.filters)) {
          const k = key(m);
          if (!seen.has(k)) { seen.add(k); out.push(m); }
        }
      }
      const forward = !REVERSE.has(s.axis);
      set = new Nodes(out, forward && (set.nodes.length < 2 || (set.sorted && (s.axis === 'self' || s.axis === 'attribute'))));
    }
    return set;
  }

  function evaluate(e, ctx) {
    switch (e.t) {
      case 'number': case 'string': return e.v;
      case 'negate': return -toNum(evaluate(e.a, ctx));
      case 'union': {
        const a = toNodes(evaluate(e.a, ctx)), b = toNodes(evaluate(e.b, ctx));
        const seen = new Set(a.nodes.map(key));
        return new Nodes(a.nodes.concat(b.nodes.filter((n) => !seen.has(key(n)))), false);
      }
      case 'binary': {
        if (e.op === 'or') return toBool(evaluate(e.a, ctx)) || toBool(evaluate(e.b, ctx));
        if (e.op === 'and') return toBool(evaluate(e.a, ctx)) && toBool(evaluate(e.b, ctx));
        const a = evaluate(e.a, ctx), b = evaluate(e.b, ctx);
        switch (e.op) {
          case '+': return toNum(a) + toNum(b);
          case '-': return toNum(a) - toNum(b);
          case '*': return toNum(a) * toNum(b);
          case 'div': return toNum(a) / toNum(b);
          case 'mod': return toNum(a) % toNum(b);
          default: return compare(e.op, a, b);
        }
      }
      case 'filter': return new Nodes(filter(toNodes(evaluate(e.a, ctx)).inOrder(), e.filters), true);
      case 'path': {
        const from = e.from ? toNodes(evaluate(e.from, ctx)) : new Nodes([e.absolute ? root(type(ctx.node) === 2 ? ctx.node.ownerElement || ctx.node : ctx.node) : ctx.node], true);
        return walk(from, e.steps);
      }
      default: return call(e.name, e.args.map((a) => evaluate(a, ctx)), ctx);
    }
  }
  // The function library (§4).
  function call(name, a, ctx) {
    const first = () => (a.length ? toNodes(a[0]).inOrder()[0] : ctx.node);
    const str = () => (a.length ? toStr(a[0]) : textOf(ctx.node));
    switch (name) {
      case 'last': return ctx.size;
      case 'position': return ctx.position;
      case 'count': return toNodes(a[0]).nodes.length;
      case 'id': {
        const ids = (a[0] instanceof Nodes ? a[0].nodes.map(textOf).join(' ') : toStr(a[0])).split(/[ \t\r\n]+/).filter(Boolean);
        const found = new Map();
        for (const i of ids) { const el = elementById(ctx.node, i); if (el) found.set(nid(el), el); }
        return new Nodes([...found.values()], false);
      }
      case 'local-name': { const n = first(); return n ? (type(n) === 2 ? n.name.replace(/^.*:/, '') : type(n) === 1 ? n.localName : '') : ''; }
      case 'name': { const n = first(); return n ? (type(n) === 2 ? n.name : type(n) === 1 ? n.localName : '') : ''; }
      case 'namespace-uri': { const n = first(); return n && type(n) === 1 ? n.namespaceURI : ''; }
      case 'string': return str();
      case 'concat': return a.map(toStr).join('');
      case 'starts-with': return toStr(a[0]).startsWith(toStr(a[1]));
      case 'contains': return toStr(a[0]).includes(toStr(a[1]));
      case 'substring-before': { const s = toStr(a[0]), i = s.indexOf(toStr(a[1])); return i < 0 ? '' : s.slice(0, i); }
      case 'substring-after': { const s = toStr(a[0]), t = toStr(a[1]), i = s.indexOf(t); return i < 0 ? '' : s.slice(i + t.length); }
      case 'substring': {
        const s = toStr(a[0]);
        const from = Math.round(toNum(a[1]));
        const to = a.length > 2 ? from + Math.round(toNum(a[2])) : Infinity;
        if (from !== from || to !== to) return '';
        return s.slice(Math.max(from, 1) - 1, Math.max(Math.min(to, s.length + 1), 1) - 1);
      }
      case 'string-length': return str().length;
      case 'normalize-space': return str().replace(/[ \t\r\n]+/g, ' ').replace(/^ | $/g, '');
      case 'translate': {
        const from = toStr(a[1]), to = toStr(a[2]);
        let out = '';
        for (const c of toStr(a[0]).split('')) {
          const i = from.indexOf(c);
          if (i < 0) out += c; else if (i < to.length) out += to[i];
        }
        return out;
      }
      case 'boolean': return toBool(a[0]);
      case 'not': return !toBool(a[0]);
      case 'true': return true;
      case 'false': return false;
      case 'lang': {
        const want = toStr(a[0]).toLowerCase();
        for (let n = ctx.node; n; n = up(n)) {
          const v = type(n) === 1 ? n.getAttribute('xml:lang') : null; // Chrome looks at xml:lang alone
          if (v !== null) return v.toLowerCase() === want || v.toLowerCase().startsWith(want + '-');
        }
        return false;
      }
      case 'number': return a.length ? toNum(a[0]) : toNum(textOf(ctx.node));
      case 'sum': return toNodes(a[0]).nodes.reduce((s, n) => s + toNum(textOf(n)), 0);
      case 'floor': return Math.floor(toNum(a[0]));
      case 'ceiling': return Math.ceil(toNum(a[0]));
      default: return Math.round(toNum(a[0]));
    }
  }

  // ---- serialization ---------------------------------------------------------
  const escapeText = (s) => s.replace(/[&<>]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' })[c]);
  const escapeAttr = (s) => escapeText(s).replace(/["\t\n\r]/g, (c) => ({ '"': '&quot;', '\t': '&#9;', '\n': '&#10;', '\r': '&#13;' })[c]);
  // `ns`: the default namespace in scope; `xlink`: whether that prefix is
  // declared. Attributes here keep their prefix in their name.
  function serialize(n, ns, xlink, out) {
    const inside = (p, ns, xlink) => { for (const c of kids(p)) serialize(c, ns, xlink, out); };
    switch (type(n)) {
      case 3: out.push(escapeText(n.data)); return;
      case 8: out.push(`<!--${n.data}-->`); return;
      case 10: {
        const pub = n.publicId, sys = n.systemId;
        out.push(`<!DOCTYPE ${n.name}${pub ? ` PUBLIC "${pub}"` : ''}${sys ? `${pub ? '' : ' SYSTEM'} "${sys}"` : ''}>`);
        return;
      }
      case 9: case 11: inside(n, ns, xlink); return;
      case 1: break;
      default: return;
    }
    const name = n.localName, own = n.namespaceURI;
    const attrs = H('attrs', nid(n)) || [];
    const declared = new Set();
    for (let i = 0; i < attrs.length; i += 2) if (/^xmlns(:|$)/.test(attrs[i])) declared.add(attrs[i]);
    out.push('<', name);
    if (own !== ns && !declared.has('xmlns')) out.push(` xmlns="${own}"`);
    if (declared.has('xmlns:xlink')) xlink = true;
    for (let i = 0; i < attrs.length; i += 2) {
      if (!xlink && attrs[i].startsWith('xlink:')) { out.push(` xmlns:xlink="${XLINK}"`); xlink = true; }
      out.push(` ${attrs[i]}="${attrs[i] === 'xmlns' ? own : escapeAttr(attrs[i + 1])}"`);
    }
    const inner = own === HTML && name === 'template' ? templateContent(n) : n;
    if (!kids(inner).length && (own !== HTML || VOID.has(name))) { out.push(own === HTML ? ' />' : '/>'); return; }
    out.push('>');
    inside(inner, own, xlink);
    out.push(`</${name}>`);
  }

  return {
    parse,
    // The value of a parsed expression: ['number' | 'string' | 'boolean', it]
    // or ['nodes', the nodes as found, a function giving them in order].
    evaluate(e, node) {
      const v = evaluate(e, { node, position: 1, size: 1 });
      return v instanceof Nodes ? ['nodes', v.nodes, () => v.inOrder()] : [typeof v, v];
    },
    toStr, toNum, toBool,
    serialize(n) { const out = []; serialize(n, null, false, out); return out.join(''); },
  };
})
