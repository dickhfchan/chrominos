// ECMA-402 `Intl` for Chrominos (SRS FR-JS-12), with English locale data.
//
// QuickJS has no Intl. This file provides Intl.Collator, DateTimeFormat,
// DisplayNames, ListFormat, Locale, NumberFormat, PluralRules,
// RelativeTimeFormat and Segmenter, getCanonicalLocales and
// supportedValuesOf, and the locale-sensitive methods of Number, BigInt,
// String and Date that use them.
//
// Locale data is CLDR English as Chrome ships it ("en" / "en-US"): other
// locales fall back to it, as a browser without their data would, and
// supportedLocalesOf reports only English. Every string format here is
// checked against Chrome (crates/chrominos-js/tests/intl).
//
// Time zones come from the system tz database through the host
// (`tzInfo`, `tzCanon`, `tzDefault`, `tzList`).
//
// Loaded lazily: intl-stub.js runs in every context and evaluates this
// file the first time a page touches Intl or one of those methods
// (parsing it costs about 6 ms, which most contexts never need). The stub
// passes the host function as `__intlHost`, removed again by the stub.
(function (g) {
  'use strict';
  const H = g.__intlHost;
  const hidden = (o, props) => {
    for (const [k, v] of Object.entries(props)) Object.defineProperty(o, k, { value: v, writable: true, configurable: true, enumerable: false });
  };
  const tag = (proto, name) => Object.defineProperty(proto, Symbol.toStringTag, { value: name, configurable: true });

  // ---- options ------------------------------------------------------------
  function toOptions(o) {
    if (o === undefined) return Object.create(null);
    if (o === null) throw new TypeError('Cannot convert undefined or null to object');
    return Object(o);
  }
  function getOpt(o, key, type, values, fallback) {
    let v = o[key];
    if (v === undefined) return fallback;
    if (type === 'boolean') v = Boolean(v);
    else v = String(v);
    if (values && !values.includes(v)) throw new RangeError(`Value ${v} out of range for Intl options property ${key}`);
    return v;
  }
  function getNum(o, key, min, max, fallback) {
    let v = o[key];
    if (v === undefined) return fallback;
    v = Number(v);
    if (Number.isNaN(v) || v < min || v > max) throw new RangeError(`${key} value is out of range.`);
    return Math.floor(v);
  }
  function brand(map, o, cls, method) {
    const s = typeof o === 'object' && o !== null ? map.get(o) : undefined;
    if (!s) throw new TypeError(`Method Intl.${cls}.prototype.${method} called on incompatible receiver ${String(o)}`);
    return s;
  }

  // ---- locales (BCP 47) ---------------------------------------------------
  const LANG_TAG = /^[a-z]{2,3}(?:-[a-z]{4})?(?:-(?:[a-z]{2}|\d{3}))?(?:-(?:[a-z0-9]{5,8}|\d[a-z0-9]{3}))*(?:-[0-9a-wyz](?:-[a-z0-9]{2,8})+)*(?:-x(?:-[a-z0-9]{1,8})+)?$/i;
  function parseTag(t) {
    const parts = t.toLowerCase().split('-');
    const r = { language: parts.shift(), script: undefined, region: undefined, variants: [], ext: {}, private: '' };
    if (parts[0] && /^[a-z]{4}$/.test(parts[0])) r.script = parts.shift().replace(/^./, (c) => c.toUpperCase());
    if (parts[0] && /^(?:[a-z]{2}|\d{3})$/.test(parts[0])) r.region = parts.shift().toUpperCase();
    while (parts[0] && /^(?:[a-z0-9]{5,8}|\d[a-z0-9]{3})$/.test(parts[0])) r.variants.push(parts.shift());
    while (parts.length) {
      const single = parts.shift();
      if (single === 'x') { r.private = parts.join('-'); break; }
      const sub = [];
      while (parts[0] && parts[0].length > 1) sub.push(parts.shift());
      if (single === 'u') {
        let key = null;
        for (const p of sub) {
          if (p.length === 2) { key = p; r.ext[key] = ''; } else if (key) r.ext[key] = r.ext[key] ? r.ext[key] + '-' + p : p;
        }
      }
    }
    return r;
  }
  function baseName(r) {
    return [r.language, r.script, r.region, ...r.variants].filter(Boolean).join('-');
  }
  function tagString(r) {
    let s = baseName(r);
    const keys = Object.keys(r.ext).sort();
    if (keys.length) s += '-u-' + keys.map((k) => (r.ext[k] && r.ext[k] !== 'true' ? k + '-' + r.ext[k] : k)).join('-');
    if (r.private) s += '-x-' + r.private;
    return s;
  }
  function canonicalTag(t) {
    if (t instanceof Locale) return t.toString();
    if (typeof t !== 'string' && (typeof t !== 'object' || t === null)) throw new TypeError('Language ID should be string or object.');
    t = String(t);
    if (!LANG_TAG.test(t)) throw new RangeError(`Incorrect locale information provided`);
    return tagString(parseTag(t));
  }
  function canonicalList(locales) {
    if (locales === undefined) return [];
    const list = typeof locales === 'string' || locales instanceof Locale ? [locales] : Array.from(Object(locales));
    const out = [];
    for (const l of list) {
      const c = canonicalTag(l);
      if (!out.includes(c)) out.push(c);
    }
    return out;
  }
  // The locales Chrominos has data for: English, in its default (US) form.
  const supported = (r) => r.language === 'en' && (!r.script || r.script === 'Latn') && (!r.region || r.region === 'US') && !r.variants.length;
  // Resolves the requested locales to the one used: the first English one
  // (keeping its relevant -u- keywords that are valid), else en-US.
  function resolveLocale(locales, keys) {
    for (const t of canonicalList(locales)) {
      const r = parseTag(t);
      if (!supported(r)) continue;
      const out = { language: r.language, script: r.script, region: r.region, variants: [], ext: {}, private: '' };
      const ext = {};
      for (const [k, valid] of Object.entries(keys || {})) {
        if (k in r.ext && valid(r.ext[k])) { out.ext[k] = r.ext[k]; ext[k] = r.ext[k]; }
      }
      return { locale: tagString(out), ext };
    }
    return { locale: 'en-US', ext: {} };
  }
  function supportedLocalesOf(locales, options) {
    if (options !== undefined) getOpt(toOptions(options), 'localeMatcher', 'string', ['lookup', 'best fit'], 'best fit');
    return canonicalList(locales).filter((t) => supported(parseTag(t)));
  }

  // ---- Intl.Locale --------------------------------------------------------
  const LIKELY = {
    en: 'en-Latn-US', fr: 'fr-Latn-FR', de: 'de-Latn-DE', es: 'es-Latn-ES', it: 'it-Latn-IT', pt: 'pt-Latn-BR', ru: 'ru-Cyrl-RU', zh: 'zh-Hans-CN',
    'zh-TW': 'zh-Hant-TW', 'zh-HK': 'zh-Hant-HK', 'zh-Hant': 'zh-Hant-TW', ja: 'ja-Jpan-JP', ko: 'ko-Kore-KR', ar: 'ar-Arab-EG', hi: 'hi-Deva-IN',
    nl: 'nl-Latn-NL', sv: 'sv-Latn-SE', pl: 'pl-Latn-PL', tr: 'tr-Latn-TR', uk: 'uk-Cyrl-UA', vi: 'vi-Latn-VN', th: 'th-Thai-TH', id: 'id-Latn-ID',
    he: 'he-Hebr-IL', el: 'el-Grek-GR', fa: 'fa-Arab-IR', bn: 'bn-Beng-BD',
  };
  const LOCALE_KEYS = [['calendar', 'ca'], ['collation', 'co'], ['hourCycle', 'hc'], ['caseFirst', 'kf'], ['numeric', 'kn'], ['numberingSystem', 'nu']];
  const LocaleSlots = new WeakMap();
  class Locale {
    constructor(t, options) {
      if (!new.target) throw new TypeError("Constructor Intl.Locale requires 'new'");
      if (typeof t !== 'string' && !(t instanceof Locale) && (typeof t !== 'object' || t === null)) throw new TypeError('First argument to Intl.Locale constructor can\'t be empty or missing');
      const r = parseTag(canonicalTag(t));
      const o = toOptions(options);
      const lang = getOpt(o, 'language', 'string', null, undefined);
      if (lang !== undefined) { if (!/^[a-z]{2,3}$|^[a-z]{5,8}$/i.test(lang)) throw new RangeError('Incorrect locale information provided'); r.language = lang.toLowerCase(); }
      const script = getOpt(o, 'script', 'string', null, undefined);
      if (script !== undefined) { if (!/^[a-z]{4}$/i.test(script)) throw new RangeError('Incorrect locale information provided'); r.script = script[0].toUpperCase() + script.slice(1).toLowerCase(); }
      const region = getOpt(o, 'region', 'string', null, undefined);
      if (region !== undefined) { if (!/^(?:[a-z]{2}|\d{3})$/i.test(region)) throw new RangeError('Incorrect locale information provided'); r.region = region.toUpperCase(); }
      for (const [name, key] of LOCALE_KEYS) {
        let v = o[name];
        if (v === undefined) continue;
        v = name === 'numeric' ? String(Boolean(v)) : String(v);
        if (name === 'hourCycle' && !['h11', 'h12', 'h23', 'h24'].includes(v)) throw new RangeError(`Value ${v} out of range for Intl.Locale options property hourCycle`);
        if (name === 'caseFirst' && !['upper', 'lower', 'false'].includes(v)) throw new RangeError(`Value ${v} out of range for Intl.Locale options property caseFirst`);
        r.ext[key] = v;
      }
      LocaleSlots.set(this, r);
    }
    maximize() {
      const r = brand(LocaleSlots, this, 'Locale', 'maximize');
      const likely = LIKELY[[r.language, r.script].filter(Boolean).join('-')] || LIKELY[[r.language, r.region].filter(Boolean).join('-')] || LIKELY[r.language];
      const m = Object.assign({}, r, { ext: Object.assign({}, r.ext), variants: r.variants.slice() });
      if (likely) {
        const l = parseTag(likely);
        m.script = m.script || l.script;
        m.region = m.region || l.region;
      }
      return new Locale(tagString(m));
    }
    minimize() {
      const r = brand(LocaleSlots, this, 'Locale', 'minimize');
      const max = parseTag(new Locale(baseName(r)).maximize().baseName);
      const m = Object.assign({}, r, { ext: Object.assign({}, r.ext), variants: r.variants.slice() });
      for (const trial of [{ script: undefined, region: undefined }, { script: undefined }, { region: undefined }]) {
        const t = Object.assign({}, max, trial, { variants: [], ext: {}, private: '' });
        if (parseTag(new Locale(baseName(t)).maximize().baseName).script === max.script && parseTag(new Locale(baseName(t)).maximize().baseName).region === max.region) {
          m.script = t.script;
          m.region = t.region;
          break;
        }
      }
      return new Locale(tagString(m));
    }
    toString() { return tagString(brand(LocaleSlots, this, 'Locale', 'toString')); }
    toJSON() { return this.toString(); }
    get baseName() { return baseName(brand(LocaleSlots, this, 'Locale', 'baseName')); }
    get language() { return brand(LocaleSlots, this, 'Locale', 'language').language; }
    get script() { return brand(LocaleSlots, this, 'Locale', 'script').script; }
    get region() { return brand(LocaleSlots, this, 'Locale', 'region').region; }
    get calendar() { return brand(LocaleSlots, this, 'Locale', 'calendar').ext.ca; }
    get collation() { return brand(LocaleSlots, this, 'Locale', 'collation').ext.co; }
    get hourCycle() { return brand(LocaleSlots, this, 'Locale', 'hourCycle').ext.hc; }
    get caseFirst() { return brand(LocaleSlots, this, 'Locale', 'caseFirst').ext.kf; }
    get numeric() { const v = brand(LocaleSlots, this, 'Locale', 'numeric').ext.kn; return v === '' || v === 'true'; }
    get numberingSystem() { return brand(LocaleSlots, this, 'Locale', 'numberingSystem').ext.nu; }
  }
  tag(Locale.prototype, 'Intl.Locale');

  // ---- decimal numbers ------------------------------------------------------
  // A finite number as decimal digits: value = 0.<digits> × 10^exp, with no
  // leading or trailing zeros in `digits` ("" for zero). Formatting rounds
  // these digits, not the binary double, as ICU does (1.005 → "1.01").
  function decFromDigits(neg, int, frac, e) {
    let digits = (int + frac).replace(/^0+/, '');
    const lead = (int + frac).length - digits.length;
    let exp = int.length + e - lead;
    digits = digits.replace(/0+$/, '');
    if (!digits) exp = 0;
    return { neg, digits, exp, kind: 'finite' };
  }
  function toDecimal(x) {
    if (typeof x === 'bigint') return decFromDigits(x < 0n, (x < 0n ? -x : x).toString(), '', 0);
    if (typeof x === 'string') {
      const m = /^\s*([+-])?(?:(\d+)(?:\.(\d*))?|\.(\d+))(?:[eE]([+-]?\d+))?\s*$/.exec(x);
      if (m) return decFromDigits(m[1] === '-', m[2] || '', m[3] || m[4] || '', Number(m[5] || 0));
      const n = Number(x);
      return toDecimal(n);
    }
    const n = Number(x);
    if (Number.isNaN(n)) return { kind: 'nan', neg: false };
    if (!Number.isFinite(n)) return { kind: 'inf', neg: n < 0 };
    const neg = n < 0 || Object.is(n, -0);
    const m = /^(\d+)(?:\.(\d+))?(?:e([+-]\d+))?$/.exec(String(Math.abs(n)));
    return decFromDigits(neg, m[1], m[2] || '', Number(m[3] || 0));
  }
  const isZero = (d) => d.digits === '';
  // Rounds to `keep` digits from the start of `d.digits` (fewer or
  // negative: everything rounds into units of a higher place).
  function roundKeep(d, keep, mode) {
    if (isZero(d) || keep >= d.digits.length) return d;
    let digits = d.digits;
    let exp = d.exp;
    if (keep < 0) {
      digits = '0'.repeat(-keep) + digits;
      exp -= keep;
      keep = 0;
    }
    const kept = digits.slice(0, keep);
    const rest = digits.slice(keep);
    const nonzero = /[1-9]/.test(rest);
    const half = rest[0] === '5' && !/[1-9]/.test(rest.slice(1));
    const above = rest[0] > '5' || (rest[0] === '5' && !half);
    const odd = kept.length > 0 && Number(kept[kept.length - 1]) % 2 === 1;
    const up = {
      ceil: !d.neg && nonzero, floor: d.neg && nonzero, expand: nonzero, trunc: false,
      halfCeil: above || (half && !d.neg), halfFloor: above || (half && d.neg), halfExpand: above || half,
      halfTrunc: above, halfEven: above || (half && odd),
    }[mode];
    let out = kept;
    if (up) {
      const a = out.padStart(1, '0').split('');
      let i = a.length - 1;
      while (i >= 0 && a[i] === '9') { a[i] = '0'; i--; }
      if (i < 0) { a.unshift('1'); exp++; } else a[i] = String(Number(a[i]) + 1);
      out = a.join('');
      if (kept === '') { exp += 1 - out.length + (out.length - 1); }
    }
    const r = decFromDigits(d.neg, out, '', exp - out.length);
    return r;
  }
  // Integer and fraction digit strings of a decimal.
  function intFrac(d) {
    if (isZero(d)) return ['0', ''];
    if (d.exp <= 0) return ['0', '0'.repeat(-d.exp) + d.digits];
    return [d.digits.slice(0, d.exp).padEnd(d.exp, '0'), d.digits.slice(d.exp)];
  }
  // Applies the digit options of a NumberFormat (or PluralRules):
  // rounding, minimum digits. Returns the rounded decimal and its digits.
  function applyDigits(d, o) {
    const byFraction = () => roundKeep(d, d.exp + o.mxfd, o.roundingMode);
    const bySignificant = () => roundKeep(d, o.mxsd, o.roundingMode);
    let r;
    let useSig;
    if (o.roundingType === 'significantDigits') { r = bySignificant(); useSig = true; } else if (o.roundingType === 'fractionDigits') { r = byFraction(); useSig = false; } else {
      const a = bySignificant();
      const b = byFraction();
      // morePrecision keeps the finer rounding position; lessPrecision the coarser.
      const posSig = isZero(d) ? 0 : d.exp - o.mxsd;
      const posFrac = -o.mxfd;
      const sigFiner = posSig <= posFrac;
      useSig = o.roundingType === 'morePrecision' ? sigFiner : !sigFiner;
      r = useSig ? a : b;
    }
    let [int, frac] = intFrac(r);
    if (useSig) {
      const sig = isZero(r) ? 1 : r.digits.length + (r.exp > r.digits.length ? r.exp - r.digits.length : 0);
      const shown = isZero(r) ? 1 : int.replace(/^0+/, '').length + frac.length - (int === '0' ? frac.length - frac.replace(/^0+/, '').length : 0);
      const want = Math.max(o.mnsd || 1, 0);
      if (shown < want) frac += '0'.repeat(want - shown);
      void sig;
    } else if (frac.length < o.mnfd) frac = frac.padEnd(o.mnfd, '0');
    if (o.trailingZeroDisplay === 'stripIfInteger' && /^0*$/.test(frac)) frac = '';
    if (int.length < o.mnid) int = int.padStart(o.mnid, '0');
    return { r, int, frac };
  }
  function group(int, how) {
    if (!how) return int;
    if (how === 'min2' ? int.length < 5 : int.length < 4) return int;
    return int.replace(/\B(?=(\d{3})+$)/g, ',');
  }

  // ---- shared tables ----------------------------------------------------------
  // Currencies: [symbol, narrow symbol, digits, name (one), name (other), display name].
  const CURRENCIES = {
    USD: ['$', '$', 2, 'US dollar', 'US dollars', 'US Dollar'], EUR: ['€', '€', 2, 'euro', 'euros', 'Euro'],
    GBP: ['£', '£', 2, 'British pound', 'British pounds', 'British Pound'], JPY: ['¥', '¥', 0, 'Japanese yen', 'Japanese yen', 'Japanese Yen'],
    CNY: ['CN¥', '¥', 2, 'Chinese yuan', 'Chinese yuan', 'Chinese Yuan'], CAD: ['CA$', '$', 2, 'Canadian dollar', 'Canadian dollars', 'Canadian Dollar'],
    AUD: ['A$', '$', 2, 'Australian dollar', 'Australian dollars', 'Australian Dollar'], CHF: ['CHF', 'CHF', 2, 'Swiss franc', 'Swiss francs', 'Swiss Franc'],
    HKD: ['HK$', '$', 2, 'Hong Kong dollar', 'Hong Kong dollars', 'Hong Kong Dollar'], INR: ['₹', '₹', 2, 'Indian rupee', 'Indian rupees', 'Indian Rupee'],
    KRW: ['₩', '₩', 0, 'South Korean won', 'South Korean won', 'South Korean Won'], MXN: ['MX$', '$', 2, 'Mexican peso', 'Mexican pesos', 'Mexican Peso'],
    NZD: ['NZ$', '$', 2, 'New Zealand dollar', 'New Zealand dollars', 'New Zealand Dollar'], SGD: ['SGD', '$', 2, 'Singapore dollar', 'Singapore dollars', 'Singapore Dollar'],
    SEK: ['SEK', 'kr', 2, 'Swedish krona', 'Swedish kronor', 'Swedish Krona'], NOK: ['NOK', 'kr', 2, 'Norwegian krone', 'Norwegian kroner', 'Norwegian Krone'],
    DKK: ['DKK', 'kr', 2, 'Danish krone', 'Danish kroner', 'Danish Krone'], BRL: ['R$', 'R$', 2, 'Brazilian real', 'Brazilian reals', 'Brazilian Real'],
    RUB: ['RUB', '₽', 2, 'Russian ruble', 'Russian rubles', 'Russian Ruble'], ZAR: ['ZAR', 'R', 2, 'South African rand', 'South African rand', 'South African Rand'],
    TRY: ['TRY', '₺', 2, 'Turkish Lira', 'Turkish Lira', 'Turkish Lira'], TWD: ['NT$', '$', 2, 'New Taiwan dollar', 'New Taiwan dollars', 'New Taiwan Dollar'],
    THB: ['THB', '฿', 2, 'Thai baht', 'Thai baht', 'Thai Baht'], ILS: ['₪', '₪', 2, 'Israeli new shekel', 'Israeli new shekels', 'Israeli New Shekel'],
    PLN: ['PLN', 'zł', 2, 'Polish zloty', 'Polish zlotys', 'Polish Zloty'], PHP: ['₱', '₱', 2, 'Philippine peso', 'Philippine pesos', 'Philippine Peso'],
    IDR: ['IDR', 'Rp', 0, 'Indonesian rupiah', 'Indonesian rupiahs', 'Indonesian Rupiah'], VND: ['₫', '₫', 0, 'Vietnamese dong', 'Vietnamese dong', 'Vietnamese Dong'],
    AED: ['AED', 'AED', 2, 'UAE dirham', 'UAE dirhams', 'United Arab Emirates Dirham'], SAR: ['SAR', 'SAR', 2, 'Saudi riyal', 'Saudi riyals', 'Saudi Riyal'],
    EGP: ['EGP', 'E£', 2, 'Egyptian pound', 'Egyptian pounds', 'Egyptian Pound'], NGN: ['NGN', '₦', 2, 'Nigerian naira', 'Nigerian nairas', 'Nigerian Naira'],
    ARS: ['ARS', '$', 2, 'Argentine peso', 'Argentine pesos', 'Argentine Peso'], CLP: ['CLP', '$', 0, 'Chilean peso', 'Chilean pesos', 'Chilean Peso'],
    COP: ['COP', '$', 0, 'Colombian peso', 'Colombian pesos', 'Colombian Peso'], CZK: ['CZK', 'Kč', 2, 'Czech koruna', 'Czech korunas', 'Czech Koruna'],
    HUF: ['HUF', 'Ft', 0, 'Hungarian forint', 'Hungarian forints', 'Hungarian Forint'], MYR: ['MYR', 'RM', 2, 'Malaysian ringgit', 'Malaysian ringgits', 'Malaysian Ringgit'],
    PKR: ['PKR', 'Rs', 0, 'Pakistani rupee', 'Pakistani rupees', 'Pakistani Rupee'], BDT: ['BDT', '৳', 2, 'Bangladeshi taka', 'Bangladeshi takas', 'Bangladeshi Taka'],
    UAH: ['UAH', '₴', 2, 'Ukrainian hryvnia', 'Ukrainian hryvnias', 'Ukrainian Hryvnia'], KWD: ['KWD', 'KWD', 3, 'Kuwaiti dinar', 'Kuwaiti dinars', 'Kuwaiti Dinar'],
    BHD: ['BHD', 'BHD', 3, 'Bahraini dinar', 'Bahraini dinars', 'Bahraini Dinar'], ISK: ['ISK', 'kr', 0, 'Icelandic króna', 'Icelandic krónur', 'Icelandic Króna'],
    XAF: ['FCFA', 'FCFA', 0, 'Central African CFA franc', 'Central African CFA francs', 'Central African CFA Franc'],
    XOF: ['F CFA', 'F CFA', 0, 'West African CFA franc', 'West African CFA francs', 'West African CFA Franc'],
    JOD: ['JOD', 'JOD', 3, 'Jordanian dinar', 'Jordanian dinars', 'Jordanian Dinar'], OMR: ['OMR', 'OMR', 3, 'Omani rial', 'Omani rials', 'Omani Rial'],
    TND: ['TND', 'TND', 3, 'Tunisian dinar', 'Tunisian dinars', 'Tunisian Dinar'], QAR: ['QAR', 'QAR', 2, 'Qatari riyal', 'Qatari riyals', 'Qatari Riyal'],
    KES: ['KES', 'KES', 2, 'Kenyan shilling', 'Kenyan shillings', 'Kenyan Shilling'], MAD: ['MAD', 'MAD', 2, 'Moroccan dirham', 'Moroccan dirhams', 'Moroccan Dirham'],
    RON: ['RON', 'lei', 2, 'Romanian leu', 'Romanian lei', 'Romanian Leu'], PEN: ['PEN', 'PEN', 2, 'Peruvian sol', 'Peruvian soles', 'Peruvian Sol'],
  };
  const currency = (code) => CURRENCIES[code] || [code, code, 2, code, code, code];

  // Units: "short one|short other|narrow one|narrow other|long one|long other", {0} = the number.
  const UNITS = {
    acre: '{0} ac|{0} ac|{0}ac|{0}ac|{0} acre|{0} acres', bit: '{0} bit|{0} bit|{0}bit|{0}bit|{0} bit|{0} bits',
    byte: '{0} byte|{0} byte|{0}B|{0}B|{0} byte|{0} bytes', celsius: '{0}°C|{0}°C|{0}°C|{0}°C|{0} degree Celsius|{0} degrees Celsius',
    centimeter: '{0} cm|{0} cm|{0}cm|{0}cm|{0} centimeter|{0} centimeters', day: '{0} day|{0} days|{0}d|{0}d|{0} day|{0} days',
    degree: '{0} deg|{0} deg|{0}°|{0}°|{0} degree|{0} degrees', fahrenheit: '{0}°F|{0}°F|{0}°|{0}°|{0} degree Fahrenheit|{0} degrees Fahrenheit',
    'fluid-ounce': '{0} fl oz|{0} fl oz|{0}fl oz|{0}fl oz|{0} fluid ounce|{0} fluid ounces', foot: '{0} ft|{0} ft|{0}′|{0}′|{0} foot|{0} feet',
    gallon: '{0} gal|{0} gal|{0}gal|{0}gal|{0} gallon|{0} gallons', gigabit: '{0} Gb|{0} Gb|{0}Gb|{0}Gb|{0} gigabit|{0} gigabits',
    gigabyte: '{0} GB|{0} GB|{0}GB|{0}GB|{0} gigabyte|{0} gigabytes', gram: '{0} g|{0} g|{0}g|{0}g|{0} gram|{0} grams',
    hectare: '{0} ha|{0} ha|{0}ha|{0}ha|{0} hectare|{0} hectares', hour: '{0} hr|{0} hr|{0}h|{0}h|{0} hour|{0} hours',
    inch: '{0} in|{0} in|{0}″|{0}″|{0} inch|{0} inches', kilobit: '{0} kb|{0} kb|{0}kb|{0}kb|{0} kilobit|{0} kilobits',
    kilobyte: '{0} kB|{0} kB|{0}kB|{0}kB|{0} kilobyte|{0} kilobytes', kilogram: '{0} kg|{0} kg|{0}kg|{0}kg|{0} kilogram|{0} kilograms',
    kilometer: '{0} km|{0} km|{0}km|{0}km|{0} kilometer|{0} kilometers', liter: '{0} L|{0} L|{0}L|{0}L|{0} liter|{0} liters',
    megabit: '{0} Mb|{0} Mb|{0}Mb|{0}Mb|{0} megabit|{0} megabits', megabyte: '{0} MB|{0} MB|{0}MB|{0}MB|{0} megabyte|{0} megabytes',
    meter: '{0} m|{0} m|{0}m|{0}m|{0} meter|{0} meters', microsecond: '{0} μs|{0} μs|{0}μs|{0}μs|{0} microsecond|{0} microseconds',
    mile: '{0} mi|{0} mi|{0}mi|{0}mi|{0} mile|{0} miles', 'mile-scandinavian': '{0} smi|{0} smi|{0}smi|{0}smi|{0} mile-scandinavian|{0} miles-scandinavian',
    milliliter: '{0} mL|{0} mL|{0}mL|{0}mL|{0} milliliter|{0} milliliters', millimeter: '{0} mm|{0} mm|{0}mm|{0}mm|{0} millimeter|{0} millimeters',
    millisecond: '{0} ms|{0} ms|{0}ms|{0}ms|{0} millisecond|{0} milliseconds', minute: '{0} min|{0} min|{0}m|{0}m|{0} minute|{0} minutes',
    month: '{0} mth|{0} mths|{0}m|{0}m|{0} month|{0} months', nanosecond: '{0} ns|{0} ns|{0}ns|{0}ns|{0} nanosecond|{0} nanoseconds',
    ounce: '{0} oz|{0} oz|{0}oz|{0}oz|{0} ounce|{0} ounces', percent: '{0}%|{0}%|{0}%|{0}%|{0} percent|{0} percent',
    petabyte: '{0} PB|{0} PB|{0}PB|{0}PB|{0} petabyte|{0} petabytes', pound: '{0} lb|{0} lb|{0}#|{0}#|{0} pound|{0} pounds',
    second: '{0} sec|{0} sec|{0}s|{0}s|{0} second|{0} seconds', stone: '{0} st|{0} st|{0}st|{0}st|{0} stone|{0} stones',
    terabit: '{0} Tb|{0} Tb|{0}Tb|{0}Tb|{0} terabit|{0} terabits', terabyte: '{0} TB|{0} TB|{0}TB|{0}TB|{0} terabyte|{0} terabytes',
    week: '{0} wk|{0} wks|{0}w|{0}w|{0} week|{0} weeks', yard: '{0} yd|{0} yd|{0}yd|{0}yd|{0} yard|{0} yards',
    year: '{0} yr|{0} yrs|{0}y|{0}y|{0} year|{0} years',
    'kilometer-per-hour': '{0} km/h|{0} km/h|{0}km/h|{0}km/h|{0} kilometer per hour|{0} kilometers per hour',
    'mile-per-hour': '{0} mph|{0} mph|{0}mph|{0}mph|{0} mile per hour|{0} miles per hour',
    'mile-per-gallon': '{0} mpg|{0} mpg|{0}mpg|{0}mpg|{0} mile per gallon|{0} miles per gallon',
    'liter-per-kilometer': '{0} L/km|{0} L/km|{0}L/km|{0}L/km|{0} liter per kilometer|{0} liters per kilometer',
  };
  const SIMPLE_UNITS = ['acre', 'bit', 'byte', 'celsius', 'centimeter', 'day', 'degree', 'fahrenheit', 'fluid-ounce', 'foot', 'gallon', 'gigabit',
    'gigabyte', 'gram', 'hectare', 'hour', 'inch', 'kilobit', 'kilobyte', 'kilogram', 'kilometer', 'liter', 'megabit', 'megabyte', 'meter',
    'microsecond', 'mile', 'mile-scandinavian', 'milliliter', 'millimeter', 'millisecond', 'minute', 'month', 'nanosecond', 'ounce', 'percent',
    'petabyte', 'pound', 'second', 'stone', 'terabit', 'terabyte', 'week', 'yard', 'year'];
  function unitPatterns(unit) {
    if (UNITS[unit]) return UNITS[unit].split('|');
    const [a, b] = unit.split('-per-');
    const pa = UNITS[a].split('|');
    const pb = UNITS[b].split('|');
    const sym = (p) => p.replace('{0}', '').trim();
    // CLDR's per-unit patterns where they differ from the unit's own symbol.
    const per = { second: 's', hour: 'h', minute: 'min' };
    return [0, 1, 2, 3, 4, 5].map((i) => (i < 4 ? pa[i] + '/' + (i < 2 && per[b] ? per[b] : sym(pb[i & ~1])) : pa[i] + ' per ' + sym(pb[4])));
  }
  const isUnit = (u) => SIMPLE_UNITS.includes(u) || (/^[a-z-]+-per-[a-z-]+$/.test(u) && u.split('-per-').length === 2 && u.split('-per-').every((p) => SIMPLE_UNITS.includes(p)));

  // ---- Intl.NumberFormat ------------------------------------------------------
  const NF = new WeakMap();
  // SetNumberFormatDigitOptions (ECMA-402 §15.1.3).
  function digitOptions(o, mnfdDefault, mxfdDefault, notation) {
    const s = {};
    s.mnid = getNum(o, 'minimumIntegerDigits', 1, 21, 1);
    const mnfd = o.minimumFractionDigits;
    const mxfd = o.maximumFractionDigits;
    const mnsd = o.minimumSignificantDigits;
    const mxsd = o.maximumSignificantDigits;
    s.roundingIncrement = getNum(o, 'roundingIncrement', 1, 5000, 1);
    if (![1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 2500, 5000].includes(s.roundingIncrement)) throw new RangeError('roundingIncrement value is out of range.');
    s.roundingMode = getOpt(o, 'roundingMode', 'string', ['ceil', 'floor', 'expand', 'trunc', 'halfCeil', 'halfFloor', 'halfExpand', 'halfTrunc', 'halfEven'], 'halfExpand');
    s.roundingPriority = getOpt(o, 'roundingPriority', 'string', ['auto', 'morePrecision', 'lessPrecision'], 'auto');
    s.trailingZeroDisplay = getOpt(o, 'trailingZeroDisplay', 'string', ['auto', 'stripIfInteger'], 'auto');
    const hasSd = mnsd !== undefined || mxsd !== undefined;
    const hasFd = mnfd !== undefined || mxfd !== undefined;
    let needSd = true;
    let needFd = true;
    if (s.roundingPriority === 'auto') {
      needSd = hasSd;
      if (needSd || (!hasFd && notation === 'compact')) needFd = false;
    }
    if (needSd) {
      if (hasSd) {
        s.mnsd = getNum(o, 'minimumSignificantDigits', 1, 21, 1);
        s.mxsd = getNum(o, 'maximumSignificantDigits', s.mnsd, 21, 21);
      } else { s.mnsd = 1; s.mxsd = 21; }
    }
    if (needFd) {
      if (hasFd) {
        let a = getNum(o, 'minimumFractionDigits', 0, 100, undefined);
        let b = getNum(o, 'maximumFractionDigits', 0, 100, undefined);
        if (a === undefined) a = Math.min(mnfdDefault, b);
        else if (b === undefined) b = Math.max(mxfdDefault, a);
        else if (a > b) throw new RangeError('maximumFractionDigits value is out of range.');
        s.mnfd = a;
        s.mxfd = b;
      } else { s.mnfd = mnfdDefault; s.mxfd = mxfdDefault; }
    }
    if (!needSd && !needFd) {
      s.mnfd = 0; s.mxfd = 0; s.mnsd = 1; s.mxsd = 2;
      s.roundingType = 'morePrecision';
      s.roundingPriority = 'morePrecision';
    } else if (s.roundingPriority === 'auto') s.roundingType = needSd ? 'significantDigits' : 'fractionDigits';
    else {
      s.roundingType = s.roundingPriority;
      s.mnfd = s.mnfd ?? 0; s.mxfd = s.mxfd ?? 3; s.mnsd = s.mnsd ?? 1; s.mxsd = s.mxsd ?? 21;
    }
    return s;
  }
  function NumberFormat() {
    if (!new.target) return new NumberFormat(arguments[0], arguments[1]);
    const o = toOptions(arguments[1]);
    getOpt(o, 'localeMatcher', 'string', ['lookup', 'best fit'], 'best fit');
    const nu = getOpt(o, 'numberingSystem', 'string', null, undefined);
    if (nu !== undefined && !/^[a-z0-9]{3,8}(-[a-z0-9]{3,8})*$/i.test(nu)) throw new RangeError('Invalid numberingSystem : ' + nu);
    const { locale } = resolveLocale(arguments[0], {});
    const s = { locale };
    s.style = getOpt(o, 'style', 'string', ['decimal', 'percent', 'currency', 'unit'], 'decimal');
    let cur = getOpt(o, 'currency', 'string', null, undefined);
    if (cur !== undefined && !/^[A-Za-z]{3}$/.test(cur)) throw new RangeError('Invalid currency code : ' + cur);
    s.currencyDisplay = getOpt(o, 'currencyDisplay', 'string', ['code', 'symbol', 'narrowSymbol', 'name'], 'symbol');
    s.currencySign = getOpt(o, 'currencySign', 'string', ['standard', 'accounting'], 'standard');
    const unit = getOpt(o, 'unit', 'string', null, undefined);
    if (unit !== undefined && !isUnit(unit)) throw new RangeError('Invalid unit argument for Intl.NumberFormat() \'' + unit + '\'');
    s.unitDisplay = getOpt(o, 'unitDisplay', 'string', ['short', 'narrow', 'long'], 'short');
    if (s.style === 'currency') {
      if (cur === undefined) throw new TypeError('Currency code is required with currency style.');
      s.currency = cur.toUpperCase();
    }
    if (s.style === 'unit') {
      if (unit === undefined) throw new TypeError('Unit is required with unit style.');
      s.unit = unit;
    }
    s.notation = getOpt(o, 'notation', 'string', ['standard', 'scientific', 'engineering', 'compact'], 'standard');
    const cd = s.style === 'currency' ? currency(s.currency)[2] : 0;
    Object.assign(s, digitOptions(o, s.style === 'currency' && s.notation !== 'compact' ? cd : 0,
      s.style === 'currency' && s.notation !== 'compact' ? Math.max(cd, 0) : s.style === 'percent' ? 0 : 3, s.notation));
    if (s.style === 'currency' && s.notation !== 'compact' && s.roundingType === 'fractionDigits' && o.maximumFractionDigits === undefined) s.mxfd = Math.max(s.mxfd, s.mnfd);
    s.compactDisplay = getOpt(o, 'compactDisplay', 'string', ['short', 'long'], 'short');
    const defaultGrouping = s.notation === 'compact' ? 'min2' : 'auto';
    let ug = o.useGrouping;
    if (ug === undefined || ug === 'true' || ug === 'false') ug = defaultGrouping;
    else if (ug === true) ug = 'always';
    else if (ug === false || ug === null || ug === 0 || ug === '') ug = false;
    else {
      ug = String(ug);
      if (!['min2', 'auto', 'always'].includes(ug)) throw new RangeError(`Value ${ug} out of range for Intl.NumberFormat options property useGrouping`);
    }
    s.useGrouping = ug;
    s.signDisplay = getOpt(o, 'signDisplay', 'string', ['auto', 'never', 'always', 'exceptZero', 'negative'], 'auto');
    NF.set(this, s);
  }
  // The parts of a formatted number, without sign or affixes.
  function numberCore(s, d) {
    const parts = [];
    if (d.kind === 'nan') return { parts: [['nan', 'NaN']], zero: false };
    if (d.kind === 'inf') return { parts: [['infinity', '∞']], zero: false };
    let x = d;
    if (s.style === 'percent') x = isZero(x) ? x : Object.assign({}, x, { exp: x.exp + 2 });
    let exponent = null;
    let compact = '';
    if (s.notation === 'scientific' || s.notation === 'engineering') {
      if (isZero(x)) exponent = 0;
      else {
        const e0 = x.exp - 1;
        const e = s.notation === 'engineering' ? Math.floor(e0 / 3) * 3 : e0;
        let m = applyDigits(Object.assign({}, x, { exp: x.exp - e }), s);
        let ee = e;
        if (!isZero(m.r) && m.r.exp - 1 > (s.notation === 'engineering' ? 2 : 0)) {
          ee = s.notation === 'engineering' ? e + 3 : e + 1;
          m = applyDigits(Object.assign({}, x, { exp: x.exp - ee }), s);
        }
        exponent = ee;
        x = m;
      }
    } else if (s.notation === 'compact') {
      let mag = isZero(x) || x.exp < 4 ? 0 : Math.min(Math.floor((x.exp - 1) / 3) * 3, 12);
      let m = applyDigits(Object.assign({}, x, { exp: x.exp - mag }), s);
      if (mag < 12 && !isZero(m.r) && m.r.exp > 3) {
        mag += 3;
        m = applyDigits(Object.assign({}, x, { exp: x.exp - mag }), s);
      } else if (mag === 0 && !isZero(m.r) && m.r.exp > 3) {
        mag = 3;
        m = applyDigits(Object.assign({}, x, { exp: x.exp - mag }), s);
      }
      if (mag) compact = s.compactDisplay === 'long' ? ['', 'thousand', 'million', 'billion', 'trillion'][mag / 3] : ['', 'K', 'M', 'B', 'T'][mag / 3];
      x = m;
    }
    const m = x.int !== undefined ? x : applyDigits(x, s);
    const int = group(m.int, s.useGrouping);
    int.split(',').forEach((g2, i) => {
      if (i) parts.push(['group', ',']);
      parts.push(['integer', g2]);
    });
    if (m.frac) parts.push(['decimal', '.'], ['fraction', m.frac]);
    if (exponent !== null) {
      parts.push(['exponentSeparator', 'E']);
      if (exponent < 0) parts.push(['exponentMinusSign', '-']);
      parts.push(['exponentInteger', String(Math.abs(exponent))]);
    }
    if (compact) {
      if (s.compactDisplay === 'long') parts.push(['literal', ' ']);
      parts.push(['compact', compact]);
    }
    return { parts, zero: isZero(m.r), plain: m.int + (m.frac ? '.' + m.frac : '') };
  }
  function formatParts(s, x) {
    const d = toDecimal(x);
    const core = numberCore(s, d);
    const neg = d.neg;
    let sign = '';
    switch (s.signDisplay) {
      case 'auto': sign = neg ? '-' : ''; break;
      case 'always': sign = neg ? '-' : '+'; break;
      case 'exceptZero': sign = core.zero || d.kind === 'nan' ? '' : neg ? '-' : '+'; break;
      case 'negative': sign = neg && !core.zero ? '-' : ''; break;
      default: sign = '';
    }
    const signPart = sign ? [[sign === '-' ? 'minusSign' : 'plusSign', sign]] : [];
    let parts = core.parts;
    if (s.style === 'percent') parts = parts.concat([['percentSign', '%']]);
    if (s.style === 'currency') {
      const c = currency(s.currency);
      if (s.currencyDisplay === 'name') {
        const plural = core.plain === '1' ? c[3] : c[4];
        parts = signPart.concat(parts, [['literal', ' '], ['currency', plural]]);
        return parts;
      }
      const sym = s.currencyDisplay === 'code' ? s.currency : s.currencyDisplay === 'narrowSymbol' ? c[1] : c[0];
      const gap = /\p{L}$/u.test(sym) ? [['literal', ' ']] : [];
      if (s.currencySign === 'accounting' && sign === '-') return [['literal', '(']].concat([['currency', sym]], gap, parts, [['literal', ')']]);
      return signPart.concat([['currency', sym]], gap, parts);
    }
    if (s.style === 'unit') {
      const pats = unitPatterns(s.unit);
      const i = { short: 0, narrow: 2, long: 4 }[s.unitDisplay] + (core.plain === '1' ? 0 : 1);
      const [before, after] = pats[i].split('{0}');
      const affix = (text) => {
        const out = [];
        const m = /^(\s*)(.*?)(\s*)$/.exec(text);
        if (m[1]) out.push(['literal', m[1]]);
        if (m[2]) out.push(['unit', m[2]]);
        if (m[3]) out.push(['literal', m[3]]);
        return out;
      };
      return affix(before).concat(signPart, parts, affix(after));
    }
    return signPart.concat(parts);
  }
  const join = (parts) => parts.map((p) => p[1]).join('');
  const toObjects = (parts) => parts.map(([type, value]) => ({ type, value }));
  function nfFormat(s, x) {
    return join(formatParts(s, typeof x === 'bigint' ? x : typeof x === 'string' ? x : Number(x)));
  }
  function nfRange(s, a, b) {
    if (a === undefined || b === undefined) throw new TypeError('start or end is undefined');
    const pa = formatParts(s, a);
    const pb = formatParts(s, b);
    const ta = join(pa);
    const tb = join(pb);
    if (ta === tb) return '~' + ta;
    // A shared unit is written once, after the range.
    let suffix = '';
    let ca = pa;
    let cb = pb;
    if (s.style === 'unit') {
      const tail = (p) => { let i = p.length; while (i > 0 && (p[i - 1][0] === 'unit' || p[i - 1][0] === 'literal')) i--; return i; };
      const ia = tail(pa);
      const ib = tail(pb);
      if (join(pa.slice(ia)) === join(pb.slice(ib)) && ia < pa.length) { suffix = join(pa.slice(ia)); ca = pa.slice(0, ia); cb = pb.slice(0, ib); }
    }
    const plain = (p) => p.every(([t]) => t === 'integer' || t === 'group' || t === 'decimal' || t === 'fraction');
    const sep = plain(ca) && plain(cb) ? '–' : ' – ';
    return join(ca) + sep + join(cb) + suffix;
  }
  hidden(NumberFormat.prototype, {
    formatToParts(x) { return toObjects(formatParts(brand(NF, this, 'NumberFormat', 'formatToParts'), typeof x === 'bigint' || typeof x === 'string' ? x : Number(x))); },
    formatRange(a, b) { return nfRange(brand(NF, this, 'NumberFormat', 'formatRange'), a, b); },
    formatRangeToParts(a, b) { return [{ type: 'literal', value: nfRange(brand(NF, this, 'NumberFormat', 'formatRangeToParts'), a, b), source: 'shared' }]; },
    resolvedOptions() {
      const s = brand(NF, this, 'NumberFormat', 'resolvedOptions');
      const r = { locale: s.locale, numberingSystem: 'latn', style: s.style };
      if (s.style === 'currency') Object.assign(r, { currency: s.currency, currencyDisplay: s.currencyDisplay, currencySign: s.currencySign });
      if (s.style === 'unit') Object.assign(r, { unit: s.unit, unitDisplay: s.unitDisplay });
      r.minimumIntegerDigits = s.mnid;
      if (s.roundingType !== 'significantDigits') Object.assign(r, { minimumFractionDigits: s.mnfd, maximumFractionDigits: s.mxfd });
      if (s.roundingType !== 'fractionDigits') Object.assign(r, { minimumSignificantDigits: s.mnsd, maximumSignificantDigits: s.mxsd });
      Object.assign(r, { useGrouping: s.useGrouping, notation: s.notation });
      if (s.notation === 'compact') r.compactDisplay = s.compactDisplay;
      Object.assign(r, { signDisplay: s.signDisplay, roundingIncrement: s.roundingIncrement, roundingMode: s.roundingMode, roundingPriority: s.roundingPriority, trailingZeroDisplay: s.trailingZeroDisplay });
      return r;
    },
  });
  Object.defineProperty(NumberFormat.prototype, 'format', {
    configurable: true,
    get() {
      const s = brand(NF, this, 'NumberFormat', 'format');
      if (!s.bound) s.bound = (x) => nfFormat(s, x);
      return s.bound;
    },
  });
  tag(NumberFormat.prototype, 'Intl.NumberFormat');

  // ---- Intl.PluralRules --------------------------------------------------------
  const PR = new WeakMap();
  class PluralRules {
    constructor(locales, options) {
      if (!new.target) throw new TypeError("Constructor Intl.PluralRules requires 'new'");
      const o = toOptions(options);
      getOpt(o, 'localeMatcher', 'string', ['lookup', 'best fit'], 'best fit');
      const s = { locale: resolveLocale(locales, {}).locale };
      s.type = getOpt(o, 'type', 'string', ['cardinal', 'ordinal'], 'cardinal');
      s.notation = getOpt(o, 'notation', 'string', ['standard', 'scientific', 'engineering', 'compact'], 'standard');
      Object.assign(s, digitOptions(o, 0, 3, s.notation));
      s.useGrouping = false;
      s.style = 'decimal';
      s.signDisplay = 'auto';
      PR.set(this, s);
    }
    select(n) { return pluralOf(brand(PR, this, 'PluralRules', 'select'), Number(n)); }
    selectRange(a, b) {
      const s = brand(PR, this, 'PluralRules', 'selectRange');
      if (a === undefined || b === undefined) throw new TypeError('start or end is undefined');
      return pluralOf(s, Number(b));
    }
    resolvedOptions() {
      const s = brand(PR, this, 'PluralRules', 'resolvedOptions');
      const r = { locale: s.locale, type: s.type, notation: s.notation, minimumIntegerDigits: s.mnid };
      if (s.roundingType !== 'significantDigits') Object.assign(r, { minimumFractionDigits: s.mnfd, maximumFractionDigits: s.mxfd });
      if (s.roundingType !== 'fractionDigits') Object.assign(r, { minimumSignificantDigits: s.mnsd, maximumSignificantDigits: s.mxsd });
      r.pluralCategories = s.type === 'ordinal' ? ['few', 'one', 'two', 'other'] : ['one', 'other'];
      Object.assign(r, { roundingIncrement: s.roundingIncrement, roundingMode: s.roundingMode, roundingPriority: s.roundingPriority, trailingZeroDisplay: s.trailingZeroDisplay });
      return r;
    }
  }
  // CLDR English plural rules on the number as it would be displayed.
  function pluralOf(s, n) {
    if (!Number.isFinite(n)) return 'other';
    const shown = join(numberCore(s, toDecimal(Math.abs(n))).parts).replace(/,/g, '');
    if (s.type === 'ordinal') {
      if (shown.includes('.')) return 'other';
      const i = Number(shown);
      if (i % 10 === 1 && i % 100 !== 11) return 'one';
      if (i % 10 === 2 && i % 100 !== 12) return 'two';
      if (i % 10 === 3 && i % 100 !== 13) return 'few';
      return 'other';
    }
    return shown === '1' ? 'one' : 'other';
  }
  tag(PluralRules.prototype, 'Intl.PluralRules');

  g.__intlCore = { toOptions, getOpt, getNum, brand, resolveLocale, supportedLocalesOf, canonicalList, canonicalTag, parseTag, tag, hidden, NumberFormat, NF, nfFormat, formatParts, join, toObjects, PluralRules, pluralOf, Locale, CURRENCIES, currency, SIMPLE_UNITS, H };
})(globalThis);

// ---- second part: dates, collation, text services, the namespace ----------
(function (g) {
  'use strict';
  const [$$input, $$s] = [Symbol.for('chrominos.input'), Symbol.for('chrominos.s')];
  const C = g.__intlCore;
  delete g.__intlCore;
  const { toOptions, getOpt, getNum, brand, resolveLocale, supportedLocalesOf, canonicalList, canonicalTag, parseTag, tag, hidden, NumberFormat, nfFormat, formatParts, join, toObjects, PluralRules, pluralOf, Locale, CURRENCIES, SIMPLE_UNITS, H } = C;

  // ---- time zones -------------------------------------------------------------
  const UTC_NAMES = ['utc', 'etc/utc', 'etc/gmt', 'gmt', 'etc/uct', 'uct', 'etc/universal', 'universal', 'etc/zulu', 'zulu', 'etc/gmt0', 'gmt0',
    'etc/greenwich', 'greenwich', 'etc/gmt+0', 'etc/gmt-0', 'gmt+0', 'gmt-0'];
  // ICU keeps these older ids as canonical.
  const LEGACY = {
    'Europe/Kyiv': 'Europe/Kiev', 'Asia/Kolkata': 'Asia/Calcutta', 'Asia/Ho_Chi_Minh': 'Asia/Saigon', 'Asia/Kathmandu': 'Asia/Katmandu',
    'America/Argentina/Buenos_Aires': 'America/Buenos_Aires', 'Asia/Yangon': 'Asia/Rangoon', 'Atlantic/Faroe': 'Atlantic/Faeroe',
    'Pacific/Chuuk': 'Pacific/Truk', 'Pacific/Pohnpei': 'Pacific/Ponape', 'America/Nuuk': 'America/Godthab',
    'America/Indiana/Indianapolis': 'America/Indianapolis', 'America/Kentucky/Louisville': 'America/Louisville', 'Asia/Thimphu': 'Asia/Thimbu',
    'Asia/Dhaka': 'Asia/Dhaka', 'America/Atikokan': 'America/Coral_Harbour', 'Asia/Ulaanbaatar': 'Asia/Ulaanbaatar',
  };
  // Legacy name (lower case) -> the modern name the tz database is sure to have.
  const MODERN = {};
  for (const k in LEGACY) if (LEGACY[k] !== k) MODERN[LEGACY[k].toLowerCase()] = k;
  const OFFSET_ZONE = /^([+-])(\d{2})(?::?(\d{2}))?$/;
  function canonicalZone(tz) {
    const s = String(tz);
    const m = OFFSET_ZONE.exec(s);
    if (m) {
      if (Number(m[2]) > 23 || Number(m[3] || 0) > 59) throw new RangeError(`Invalid time zone specified: ${s}`);
      return `${m[1]}${m[2]}:${m[3] || '00'}`;
    }
    if (UTC_NAMES.includes(s.toLowerCase())) return 'UTC';
    let name = H('tzCanon', s);
    // A legacy name the database lacks (Debian and Ubuntu ship the
    // backward links separately, in tzdata-legacy): look up the modern one.
    if (typeof name !== 'string' && MODERN[s.toLowerCase()]) name = H('tzCanon', MODERN[s.toLowerCase()]);
    if (typeof name !== 'string') throw new RangeError(`Invalid time zone specified: ${s}`);
    if (UTC_NAMES.includes(name.toLowerCase())) return 'UTC';
    return LEGACY[name] || name;
  }
  let defaultZone = null;
  function systemZone() {
    if (defaultZone === null) {
      try { defaultZone = canonicalZone(H('tzDefault')); } catch (e) { defaultZone = 'UTC'; }
    }
    return defaultZone;
  }
  // [offset minutes, is DST] of `zone` at epoch milliseconds `t`.
  function zoneInfo(zone, t) {
    if (zone === 'UTC') return [0, false];
    const m = OFFSET_ZONE.exec(zone);
    if (m) return [(m[1] === '-' ? -1 : 1) * (Number(m[2]) * 60 + Number(m[3])), false];
    const r = H('tzInfo', MODERN[zone.toLowerCase()] || zone, t);
    return [Math.round(r[0] / 60), !!r[1]];
  }
  // Metazones: [standard, daylight, generic, short standard, short daylight, short generic].
  const META = {
    Eastern: ['Eastern Standard Time', 'Eastern Daylight Time', 'Eastern Time', 'EST', 'EDT', 'ET'],
    Central: ['Central Standard Time', 'Central Daylight Time', 'Central Time', 'CST', 'CDT', 'CT'],
    Mountain: ['Mountain Standard Time', 'Mountain Daylight Time', 'Mountain Time', 'MST', 'MDT', 'MT'],
    Pacific: ['Pacific Standard Time', 'Pacific Daylight Time', 'Pacific Time', 'PST', 'PDT', 'PT'],
    Alaska: ['Alaska Standard Time', 'Alaska Daylight Time', 'Alaska Time', 'AKST', 'AKDT', 'AKT'],
    Hawaii: ['Hawaii-Aleutian Standard Time', 'Hawaii-Aleutian Daylight Time', 'Hawaii-Aleutian Time', 'HST', 'HDT', 'HST'],
    Atlantic: ['Atlantic Standard Time', 'Atlantic Daylight Time', 'Atlantic Time', 'AST', 'ADT', 'AT'],
    Newfoundland: ['Newfoundland Standard Time', 'Newfoundland Daylight Time', 'Newfoundland Time'],
    GMT: ['Greenwich Mean Time', null, null, 'GMT'],
    WET: ['Western European Standard Time', 'Western European Summer Time', 'Western European Time'],
    CET: ['Central European Standard Time', 'Central European Summer Time', 'Central European Time'],
    EET: ['Eastern European Standard Time', 'Eastern European Summer Time', 'Eastern European Time'],
    Turkey: ['Türkiye Standard Time', 'Türkiye Summer Time', 'Türkiye Time'],
    Moscow: ['Moscow Standard Time', 'Moscow Summer Time', 'Moscow Time'],
    EAT: ['East Africa Time'], WAT: ['West Africa Time'], SAST: ['South Africa Standard Time'],
    Gulf: ['Gulf Standard Time'], Pakistan: ['Pakistan Standard Time', 'Pakistan Summer Time', 'Pakistan Time'],
    India: ['India Standard Time'], Bangladesh: ['Bangladesh Standard Time', 'Bangladesh Summer Time', 'Bangladesh Time'],
    Indochina: ['Indochina Time'], WIB: ['Western Indonesia Time'], China: ['China Standard Time', 'China Daylight Time', 'China Time'],
    HongKong: ['Hong Kong Standard Time', 'Hong Kong Summer Time', 'Hong Kong Time'], Taipei: ['Taiwan Standard Time', 'Taiwan Daylight Time', 'Taiwan Time'],
    Singapore: ['Singapore Standard Time'], Malaysia: ['Malaysia Time'], Philippines: ['Philippine Standard Time', 'Philippine Summer Time', 'Philippine Time'],
    Korea: ['Korean Standard Time', 'Korean Daylight Time', 'Korean Time'], Japan: ['Japan Standard Time', 'Japan Daylight Time', 'Japan Time'],
    Israel: ['Israel Standard Time', 'Israel Daylight Time', 'Israel Time'], Iran: ['Iran Standard Time', 'Iran Daylight Time', 'Iran Time'],
    Nepal: ['Nepal Time'], AusEastern: ['Australian Eastern Standard Time', 'Australian Eastern Daylight Time', 'Australian Eastern Time'],
    AusCentral: ['Australian Central Standard Time', 'Australian Central Daylight Time', 'Australian Central Time'],
    AusWestern: ['Australian Western Standard Time', 'Australian Western Daylight Time', 'Australian Western Time'],
    NewZealand: ['New Zealand Standard Time', 'New Zealand Daylight Time', 'New Zealand Time'],
    Brasilia: ['Brasilia Standard Time', 'Brasilia Summer Time', 'Brasilia Time'], Argentina: ['Argentina Standard Time', 'Argentina Summer Time', 'Argentina Time'],
    Colombia: ['Colombia Standard Time', 'Colombia Summer Time', 'Colombia Time'], Peru: ['Peru Standard Time', 'Peru Summer Time', 'Peru Time'],
    Chile: ['Chile Standard Time', 'Chile Summer Time', 'Chile Time'],
  };
  // Zone → [metazone, location label for generic names, daylight-name override].
  const ZONES = {
    'America/New_York': ['Eastern'], 'America/Detroit': ['Eastern'], 'America/Toronto': ['Eastern'], 'America/Chicago': ['Central'],
    'America/Denver': ['Mountain'], 'America/Phoenix': ['Mountain'], 'America/Los_Angeles': ['Pacific'], 'America/Vancouver': ['Pacific'],
    'America/Anchorage': ['Alaska'], 'Pacific/Honolulu': ['Hawaii'], 'America/Halifax': ['Atlantic'], 'America/St_Johns': ['Newfoundland', 'St Johns'],
    'America/Mexico_City': ['Central'], 'America/Winnipeg': ['Central'], 'America/Edmonton': ['Mountain'], 'America/Puerto_Rico': ['Atlantic'],
    'America/Sao_Paulo': ['Brasilia', 'Sao Paulo'], 'America/Buenos_Aires': ['Argentina', 'Buenos Aires'], 'America/Bogota': ['Colombia', 'Colombia'],
    'America/Lima': ['Peru', 'Peru'], 'America/Santiago': ['Chile', 'Chile'],
    'Europe/London': ['GMT', 'United Kingdom', 'British Summer Time'], 'Europe/Dublin': ['GMT', 'Ireland', 'Irish Standard Time'],
    'Europe/Lisbon': ['WET', 'Portugal'], 'Europe/Paris': ['CET', 'France'], 'Europe/Berlin': ['CET', 'Germany'], 'Europe/Madrid': ['CET', 'Spain'],
    'Europe/Rome': ['CET', 'Italy'], 'Europe/Amsterdam': ['CET', 'Netherlands'], 'Europe/Brussels': ['CET', 'Belgium'], 'Europe/Vienna': ['CET', 'Austria'],
    'Europe/Zurich': ['CET', 'Switzerland'], 'Europe/Stockholm': ['CET', 'Sweden'], 'Europe/Oslo': ['CET', 'Norway'], 'Europe/Copenhagen': ['CET', 'Denmark'],
    'Europe/Warsaw': ['CET', 'Poland'], 'Europe/Prague': ['CET', 'Czechia'], 'Europe/Budapest': ['CET', 'Hungary'], 'Europe/Athens': ['EET', 'Greece'],
    'Europe/Helsinki': ['EET', 'Finland'], 'Europe/Kiev': ['EET', 'Ukraine'], 'Europe/Bucharest': ['EET', 'Romania'], 'Europe/Istanbul': ['Turkey', 'Türkiye'],
    'Europe/Moscow': ['Moscow', 'Moscow'], 'Africa/Cairo': ['EET', 'Egypt'], 'Africa/Johannesburg': ['SAST', 'South Africa'], 'Africa/Lagos': ['WAT', 'Nigeria'],
    'Africa/Nairobi': ['EAT', 'Kenya'], 'Asia/Dubai': ['Gulf', 'United Arab Emirates'], 'Asia/Karachi': ['Pakistan', 'Pakistan'], 'Asia/Calcutta': ['India', 'India'],
    'Asia/Dhaka': ['Bangladesh', 'Bangladesh'], 'Asia/Bangkok': ['Indochina', 'Thailand'], 'Asia/Jakarta': ['WIB', 'Jakarta'], 'Asia/Saigon': ['Indochina', 'Vietnam'],
    'Asia/Shanghai': ['China', 'China'], 'Asia/Hong_Kong': ['HongKong', 'Hong Kong'], 'Asia/Taipei': ['Taipei', 'Taiwan'], 'Asia/Singapore': ['Singapore', 'Singapore'],
    'Asia/Kuala_Lumpur': ['Malaysia', 'Malaysia'], 'Asia/Manila': ['Philippines', 'Philippines'], 'Asia/Seoul': ['Korea', 'South Korea'], 'Asia/Tokyo': ['Japan', 'Japan'],
    'Asia/Jerusalem': ['Israel', 'Israel'], 'Asia/Tehran': ['Iran', 'Iran'], 'Asia/Katmandu': ['Nepal', 'Nepal'], 'Australia/Sydney': ['AusEastern', 'Sydney'],
    'Australia/Melbourne': ['AusEastern', 'Melbourne'], 'Australia/Brisbane': ['AusEastern', 'Brisbane'], 'Australia/Adelaide': ['AusCentral', 'Adelaide'],
    'Australia/Perth': ['AusWestern', 'Perth'], 'Pacific/Auckland': ['NewZealand', 'New Zealand'],
  };
  function offsetName(min, long) {
    const sign = min < 0 ? '-' : '+';
    const h = Math.floor(Math.abs(min) / 60);
    const m = Math.abs(min) % 60;
    if (long) return `GMT${sign}${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}`;
    return `GMT${sign}${h}${m ? ':' + String(m).padStart(2, '0') : ''}`;
  }
  const DAY = 86400000;
  function zoneName(zone, t, style) {
    const [off, dst] = zoneInfo(zone, t);
    if (style === 'shortOffset') return offsetName(off, false);
    if (style === 'longOffset') return offsetName(off, true);
    if (zone === 'UTC') return style === 'short' ? 'UTC' : style === 'long' ? 'Coordinated Universal Time' : offsetName(0, style === 'longGeneric');
    const z = ZONES[zone];
    const meta = z && META[z[0]];
    if (!meta) return offsetName(off, style === 'long' || style === 'longGeneric');
    const location = z[1] ? `${z[1]} Time` : null;
    // A zone with no daylight saving around this date is named by its
    // standard name even where a generic one is asked for (ICU).
    const steady = () => !dst && [t - 184 * DAY, t + 184 * DAY].every((u) => { const [o, d] = zoneInfo(zone, u); return o === off && !d; });
    switch (style) {
      case 'short':
        if (meta[3]) return dst ? (meta[4] || offsetName(off, false)) : z[0] === 'GMT' && off !== 0 ? offsetName(off, false) : meta[3];
        return offsetName(off, false);
      case 'long':
        if (dst) return z[2] || meta[1] || meta[0];
        return meta[0];
      case 'shortGeneric':
        if (meta[5]) return steady() ? meta[3] : meta[5];
        return location || offsetName(off, false);
      default: // longGeneric
        if (!meta[2]) return steady() ? meta[0] : location || meta[0];
        return steady() ? meta[0] : meta[2];
    }
  }

  // ---- calendar fields ------------------------------------------------------------
  const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
  const WEEKDAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
  function fieldsAt(t, zone) {
    const [off] = zoneInfo(zone, t);
    const d = new Date(t + off * 60000);
    return {
      year: d.getUTCFullYear(), month: d.getUTCMonth(), day: d.getUTCDate(), weekday: d.getUTCDay(), hour: d.getUTCHours(),
      minute: d.getUTCMinutes(), second: d.getUTCSeconds(), ms: d.getUTCMilliseconds(), t,
    };
  }
  function dayPeriodName(f, minuteShown) {
    const h = f.hour;
    if (h === 12 && (!minuteShown || (f.minute === 0 && f.second === 0))) return 'noon';
    if (h >= 21) return 'at night';
    if (h >= 18) return 'in the evening';
    if (h >= 12) return 'in the afternoon';
    return 'in the morning';
  }

  // ---- Intl.DateTimeFormat --------------------------------------------------------
  const DTF = new WeakMap();
  const COMPONENTS = [
    ['weekday', ['narrow', 'short', 'long']], ['era', ['narrow', 'short', 'long']], ['year', ['2-digit', 'numeric']],
    ['month', ['2-digit', 'numeric', 'narrow', 'short', 'long']], ['day', ['2-digit', 'numeric']], ['dayPeriod', ['narrow', 'short', 'long']],
    ['hour', ['2-digit', 'numeric']], ['minute', ['2-digit', 'numeric']], ['second', ['2-digit', 'numeric']],
    ['fractionalSecondDigits', null], ['timeZoneName', ['short', 'long', 'shortOffset', 'longOffset', 'shortGeneric', 'longGeneric']],
  ];
  function createDTF(self, locales, options, required, defaults) {
    const o = toOptions(options);
    const { locale, ext } = resolveLocale(locales, { hc: (v) => ['h11', 'h12', 'h23', 'h24'].includes(v) });
    getOpt(o, 'localeMatcher', 'string', ['lookup', 'best fit'], 'best fit');
    const cal = getOpt(o, 'calendar', 'string', null, undefined);
    if (cal !== undefined && !/^[a-z0-9]{3,8}(-[a-z0-9]{3,8})*$/i.test(cal)) throw new RangeError('Invalid calendar : ' + cal);
    const nu = getOpt(o, 'numberingSystem', 'string', null, undefined);
    if (nu !== undefined && !/^[a-z0-9]{3,8}(-[a-z0-9]{3,8})*$/i.test(nu)) throw new RangeError('Invalid numberingSystem : ' + nu);
    const hour12 = getOpt(o, 'hour12', 'boolean', null, undefined);
    let hc = getOpt(o, 'hourCycle', 'string', ['h11', 'h12', 'h23', 'h24'], undefined);
    if (hour12 !== undefined) hc = hour12 ? 'h12' : 'h23';
    else if (hc === undefined) hc = ext.hc || 'h12';
    const s = { locale: ext.hc && hour12 === undefined && o.hourCycle === undefined ? locale : locale.replace(/-u-.*$/, ''), hc };
    const tz = o.timeZone;
    s.timeZone = tz === undefined ? systemZone() : canonicalZone(tz);
    const f = {};
    for (const [name, values] of COMPONENTS) {
      if (name === 'fractionalSecondDigits') f[name] = getNum(o, name, 1, 3, undefined);
      else f[name] = getOpt(o, name, 'string', values, undefined);
    }
    getOpt(o, 'formatMatcher', 'string', ['basic', 'best fit'], 'best fit');
    s.dateStyle = getOpt(o, 'dateStyle', 'string', ['full', 'long', 'medium', 'short'], undefined);
    s.timeStyle = getOpt(o, 'timeStyle', 'string', ['full', 'long', 'medium', 'short'], undefined);
    if (s.dateStyle || s.timeStyle) {
      for (const [name] of COMPONENTS) if (f[name] !== undefined) throw new TypeError(`Can't set option ${name} when ${s.dateStyle ? 'dateStyle' : 'timeStyle'} is used`);
      if (required === 'date' && !s.dateStyle) throw new TypeError("Invalid option : timeStyle");
      if (required === 'time' && !s.timeStyle) throw new TypeError("Invalid option : dateStyle");
      Object.assign(f, {
        full: { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' }, long: { month: 'long', day: 'numeric', year: 'numeric' },
        medium: { month: 'short', day: 'numeric', year: 'numeric' }, short: { month: 'numeric', day: 'numeric', year: '2-digit' },
      }[s.dateStyle] || {}, {
        full: { hour: 'numeric', minute: '2-digit', second: '2-digit', timeZoneName: 'long' }, long: { hour: 'numeric', minute: '2-digit', second: '2-digit', timeZoneName: 'short' },
        medium: { hour: 'numeric', minute: '2-digit', second: '2-digit' }, short: { hour: 'numeric', minute: '2-digit' },
      }[s.timeStyle] || {});
    } else {
      const dateKeys = ['weekday', 'year', 'month', 'day'];
      const timeKeys = ['dayPeriod', 'hour', 'minute', 'second', 'fractionalSecondDigits'];
      let need = true;
      if (required !== 'time' && dateKeys.some((k) => f[k] !== undefined)) need = false;
      if (required !== 'date' && timeKeys.some((k) => f[k] !== undefined)) need = false;
      if (need && (defaults === 'date' || defaults === 'all')) Object.assign(f, { year: 'numeric', month: 'numeric', day: 'numeric' });
      if (need && (defaults === 'time' || defaults === 'all')) Object.assign(f, { hour: 'numeric', minute: 'numeric', second: 'numeric' });
    }
    // The pattern's actual widths (as resolvedOptions reports them).
    if (f.hour) {
      if (s.hc === 'h23' || s.hc === 'h24') f.hour = s.hc === 'h23' ? '2-digit' : f.hour;
      if (f.minute) f.minute = '2-digit';
      if (f.second && f.minute) f.second = '2-digit';
    } else if (f.minute && f.second) {
      f.minute = '2-digit';
      f.second = '2-digit';
    }
    if (f.second && f.hour && !f.minute) f.minute = '2-digit';
    s.f = f;
    DTF.set(self, s);
    return self;
  }
  // The tokens of the pattern for fields `f`: strings are literals, arrays
  // are [field type, width].
  function pattern(s, f) {
    const textMonth = ['narrow', 'short', 'long'].includes(f.month);
    const date = [];
    const ymd = [f.year && ['year', f.year], f.month && ['month', f.month], f.day && ['day', f.day]];
    const [y, M, d] = ymd;
    const era = f.era && ['era', f.era];
    if (textMonth) {
      if (M && d && y) date.push(M, ' ', d, ', ', y);
      else if (M && d) date.push(M, ' ', d);
      else if (M && y) date.push(M, ' ', y);
      else if (M) date.push(M);
    } else {
      const seq = [M, d, y].filter(Boolean);
      seq.forEach((x, i) => { if (i) date.push('/'); date.push(x); });
    }
    if (!textMonth && !M) {
      date.length = 0;
      if (d) date.push(d);
      if (y) { if (date.length) date.push(' '); date.push(y); }
    }
    if (era) { if (date.length) date.push(' '); date.push(era); }
    if (f.weekday) {
      if (date.length) date.unshift(['weekday', f.weekday], ', ');
      else date.push(['weekday', f.weekday]);
    }
    const time = [];
    const h12 = s.hc === 'h12' || s.hc === 'h11';
    if (f.hour) {
      time.push(['hour', f.hour]);
      if (f.minute) time.push(':', ['minute', '2-digit']);
      if (f.second) time.push(':', ['second', '2-digit']);
      if (f.fractionalSecondDigits) time.push('.', ['fractionalSecond', f.fractionalSecondDigits]);
      if (f.dayPeriod) time.push(' ', ['dayPeriod', 'flexible']);
      else if (h12) time.push(' ', ['dayPeriod', 'ampm']);
    } else {
      if (f.minute) time.push(['minute', f.minute]);
      if (f.second) { if (time.length) time.push(':'); time.push(['second', f.second]); }
      if (f.fractionalSecondDigits) { if (time.length) time.push('.'); time.push(['fractionalSecond', f.fractionalSecondDigits]); }
      if (f.dayPeriod) { if (time.length) time.push(' '); time.push(['dayPeriod', 'flexible']); }
    }
    if (f.timeZoneName) {
      const tzp = ['timeZoneName', f.timeZoneName];
      if (time.length) time.push(' ', tzp);
      else if (date.length) date.push(', ', tzp);
      else date.push(tzp);
    }
    if (!date.length) return time;
    if (!time.length) return date;
    const weekdayOnly = !y && !M && !d && f.weekday && !f.timeZoneName;
    const glue = weekdayOnly ? ' ' : (s.dateStyle === 'full' || s.dateStyle === 'long' || (!s.dateStyle && f.month === 'long')) ? ' at ' : ', ';
    return date.concat([glue], time);
  }
  function fieldText(s, f, tok, fields, minuteShown) {
    const [type, w] = tok;
    const pad2 = (n) => String(n).padStart(2, '0');
    switch (type) {
      case 'weekday': { const n = WEEKDAYS[fields.weekday]; return w === 'long' ? n : w === 'short' ? n.slice(0, 3) : n[0]; }
      case 'era': { const ad = fields.year > 0; return w === 'long' ? (ad ? 'Anno Domini' : 'Before Christ') : w === 'short' ? (ad ? 'AD' : 'BC') : (ad ? 'A' : 'B'); }
      case 'year': { const y = fields.year > 0 ? fields.year : 1 - fields.year; return w === '2-digit' ? pad2(y % 100) : String(y); }
      case 'month': {
        const n = MONTHS[fields.month];
        return w === 'long' ? n : w === 'short' ? n.slice(0, 3) : w === 'narrow' ? n[0] : w === '2-digit' ? pad2(fields.month + 1) : String(fields.month + 1);
      }
      case 'day': return w === '2-digit' ? pad2(fields.day) : String(fields.day);
      case 'hour': {
        const h = fields.hour;
        const v = s.hc === 'h12' ? (h % 12 || 12) : s.hc === 'h11' ? h % 12 : s.hc === 'h24' ? (h || 24) : h;
        return w === '2-digit' || s.hc === 'h23' ? pad2(v) : String(v);
      }
      case 'minute': return w === '2-digit' ? pad2(fields.minute) : String(fields.minute);
      case 'second': return w === '2-digit' ? pad2(fields.second) : String(fields.second);
      case 'fractionalSecond': return String(fields.ms).padStart(3, '0').slice(0, w);
      case 'dayPeriod': {
        if (w === 'ampm') return fields.hour < 12 ? 'AM' : 'PM';
        const n = dayPeriodName(fields, minuteShown);
        return n === 'noon' && f.dayPeriod === 'narrow' && f.hour ? 'n' : n;
      }
      case 'timeZoneName': return zoneName(s.timeZone, fields.t, w);
      default: return '';
    }
  }
  function timeValue(x) {
    const t = x === undefined ? Date.now() : x instanceof Date ? x.getTime() : Number(x);
    if (!Number.isFinite(t) || Math.abs(t) > 8.64e15) throw new RangeError('Invalid time value');
    return Math.trunc(t);
  }
  function dtfParts(s, t, f) {
    f = f || s.f;
    const fields = fieldsAt(t, s.timeZone);
    const toks = pattern(s, f);
    const minuteShown = !!f.minute;
    return toks.map((tok) => (typeof tok === 'string' ? ['literal', tok] : [tok[0] === 'fractionalSecond' ? 'fractionalSecond' : tok[0], fieldText(s, f, tok, fields, minuteShown)]));
  }
  function dtfRange(s, a, b) {
    if (a === undefined || b === undefined) throw new TypeError('startDate or endDate is undefined');
    const ta = timeValue(a);
    const tb = timeValue(b);
    const fa = fieldsAt(ta, s.timeZone);
    const fb = fieldsAt(tb, s.timeZone);
    let f = s.f;
    const order = ['year', 'month', 'day', 'ampm', 'hour', 'minute', 'second'];
    const val = (x, k) => (k === 'ampm' ? x.hour < 12 : x[k]);
    const diff = order.find((k) => val(fa, k) !== val(fb, k));
    const hasDate = f.year || f.month || f.day || f.weekday;
    const shown = { year: f.year, month: f.month, day: f.day || f.weekday, ampm: f.hour, hour: f.hour, minute: f.minute, second: f.second };
    const pa = () => join(dtfParts(s, ta, f));
    const pb = () => join(dtfParts(s, tb, f));
    // Dates that differ only in fields not shown format once; a time-only
    // format shows the dates when they differ.
    if (!diff) return pa();
    // A different year is always shown.
    if (diff !== 'year' && !(['year', 'month', 'day'].includes(diff) && !hasDate && f.hour) && (!shown[diff] || pa() === pb())) return pa();
    const dateDiff = ['year', 'month', 'day'].includes(diff);
    if (dateDiff && !hasDate) f = Object.assign({}, f, { year: 'numeric', month: 'numeric', day: 'numeric' });
    else if (diff === 'year' && !f.year) f = Object.assign({}, f, { year: 'numeric' });
    if (dateDiff) {
      const textMonth = ['narrow', 'short', 'long'].includes(f.month);
      if (textMonth && !f.hour && !f.weekday && !f.era) {
        const M = (x) => fieldText(s, f, ['month', f.month], x);
        const D = (x) => fieldText(s, f, ['day', f.day], x);
        const Y = (x) => fieldText(s, f, ['year', f.year], x);
        if (diff !== 'year') {
          if (f.day && f.year) return diff === 'month' ? `${M(fa)} ${D(fa)} – ${M(fb)} ${D(fb)}, ${Y(fa)}` : `${M(fa)} ${D(fa)} – ${D(fb)}, ${Y(fa)}`;
          if (f.day) return diff === 'month' ? `${M(fa)} ${D(fa)} – ${M(fb)} ${D(fb)}` : `${M(fa)} ${D(fa)} – ${D(fb)}`;
          if (f.year) return `${M(fa)} – ${M(fb)} ${Y(fa)}`;
        }
      }
      return `${join(dtfParts(s, ta, f))} – ${join(dtfParts(s, tb, f))}`;
    }
    // Same day: the date once, then the time range.
    const timeOnly = Object.assign({}, f, { weekday: undefined, era: undefined, year: undefined, month: undefined, day: undefined, timeZoneName: undefined });
    const dateOnly = { weekday: f.weekday, era: f.era, year: f.year, month: f.month, day: f.day };
    const datePart = hasDate ? join(dtfParts(s, ta, dateOnly)) : '';
    const tParts = (t) => dtfParts(s, t, timeOnly);
    const ra = tParts(ta);
    const rb = tParts(tb);
    let range;
    if (diff !== 'ampm' && ra.length > 2 && ra[ra.length - 1][0] === 'dayPeriod') range = `${join(ra.slice(0, -2))} – ${join(rb)}`;
    else range = `${join(ra)} – ${join(rb)}`;
    if (f.timeZoneName) range += ' ' + zoneName(s.timeZone, ta, f.timeZoneName);
    void pb;
    return datePart ? `${datePart}, ${range}` : range;
  }
  function DateTimeFormat() {
    if (!new.target) return new DateTimeFormat(arguments[0], arguments[1]);
    createDTF(this, arguments[0], arguments[1], 'any', 'date');
  }
  hidden(DateTimeFormat.prototype, {
    formatToParts(d) { const s = brand(DTF, this, 'DateTimeFormat', 'formatToParts'); return toObjects(dtfParts(s, timeValue(d))); },
    formatRange(a, b) { return dtfRange(brand(DTF, this, 'DateTimeFormat', 'formatRange'), a, b); },
    formatRangeToParts(a, b) { return [{ type: 'literal', value: dtfRange(brand(DTF, this, 'DateTimeFormat', 'formatRangeToParts'), a, b), source: 'shared' }]; },
    resolvedOptions() {
      const s = brand(DTF, this, 'DateTimeFormat', 'resolvedOptions');
      const r = { locale: s.locale, calendar: 'gregory', numberingSystem: 'latn', timeZone: s.timeZone };
      if (s.f.hour) { r.hourCycle = s.hc; r.hour12 = s.hc === 'h11' || s.hc === 'h12'; }
      if (s.dateStyle || s.timeStyle) {
        if (s.dateStyle) r.dateStyle = s.dateStyle;
        if (s.timeStyle) r.timeStyle = s.timeStyle;
        return r;
      }
      for (const [name] of COMPONENTS) if (s.f[name] !== undefined) r[name] = s.f[name];
      return r;
    },
  });
  Object.defineProperty(DateTimeFormat.prototype, 'format', {
    configurable: true,
    get() {
      const s = brand(DTF, this, 'DateTimeFormat', 'format');
      if (!s.bound) s.bound = (d) => join(dtfParts(s, timeValue(d)));
      return s.bound;
    },
  });
  tag(DateTimeFormat.prototype, 'Intl.DateTimeFormat');

  // ---- Intl.Collator -------------------------------------------------------------
  // A simplified Unicode Collation Algorithm for English: punctuation and
  // symbols, then digits, then letters (accents and case are secondary and
  // tertiary differences), then other scripts by code point.
  const PUNCT = ' \t\n\r\f\v _-,;:!?.\'"()[]{}@*/\\&#%`^+<=>|~$';
  const EXPAND = { ß: 'ss', æ: 'ae', œ: 'oe', ø: 'o̸', đ: 'd̵', ł: 'l̷', þ: 'th', ı: 'i' };
  function collationKey(str, numeric, ignorePunct) {
    const out = [];
    const s = String(str).normalize('NFD');
    for (let i = 0; i < s.length; i++) {
      let ch = s[i];
      const cp = s.codePointAt(i);
      if (cp > 0xffff) { ch = String.fromCodePoint(cp); i++; }
      if (/\p{M}/u.test(ch)) {
        if (out.length) out[out.length - 1].s += ch;
        continue;
      }
      const lower = ch.toLowerCase();
      const upper = ch !== lower ? 1 : 0;
      const pi = PUNCT.indexOf(ch);
      if (pi >= 0 || /[\s\p{P}\p{S}]/u.test(ch)) {
        if (ignorePunct) continue;
        out.push({ p: pi >= 0 ? 1 + pi : 100 + cp, s: '', t: 0 });
        continue;
      }
      if (/\d/.test(ch)) {
        if (numeric) {
          let j = i;
          while (j < s.length && /\d/.test(s[j])) j++;
          out.push({ p: 1000, n: s.slice(i, j).replace(/^0+(?=\d)/, ''), s: '', t: 0 });
          i = j - 1;
        } else out.push({ p: 1000 + Number(ch), s: '', t: 0 });
        continue;
      }
      const exp = EXPAND[lower];
      if (exp) {
        const base = exp.normalize('NFD').replace(/\p{M}/gu, '');
        const mark = exp.replace(/[a-z]/g, '');
        for (const b of base) out.push({ p: 2000 + b.charCodeAt(0), s: mark, t: upper });
        continue;
      }
      if (/[a-z]/.test(lower)) out.push({ p: 2000 + lower.charCodeAt(0), s: '', t: upper });
      else out.push({ p: 100000 + (lower.codePointAt(0) || 0), s: '', t: upper });
    }
    return out;
  }
  function comparePrimary(a, b) {
    if (a.p !== b.p) return a.p < b.p ? -1 : 1;
    if (a.n !== undefined && b.n !== undefined && a.n !== b.n) {
      if (a.n.length !== b.n.length) return a.n.length < b.n.length ? -1 : 1;
      return a.n < b.n ? -1 : 1;
    }
    return 0;
  }
  function collate(s, x, y) {
    const a = collationKey(x, s.numeric, s.ignorePunctuation);
    const b = collationKey(y, s.numeric, s.ignorePunctuation);
    const levels = { base: [0], accent: [0, 1], case: [0, 2], variant: [0, 1, 2] }[s.sensitivity];
    for (const level of levels) {
      const n = Math.min(a.length, b.length);
      for (let i = 0; i < n; i++) {
        let c;
        if (level === 0) c = comparePrimary(a[i], b[i]);
        else if (level === 1) c = a[i].s === b[i].s ? 0 : a[i].s < b[i].s ? -1 : 1;
        else {
          const ta = s.caseFirst === 'upper' ? 1 - a[i].t : a[i].t;
          const tb = s.caseFirst === 'upper' ? 1 - b[i].t : b[i].t;
          c = ta === tb ? 0 : ta < tb ? -1 : 1;
        }
        if (c) return c;
      }
      if (level === 0 && a.length !== b.length) return a.length < b.length ? -1 : 1;
    }
    return 0;
  }
  const CO = new WeakMap();
  function Collator() {
    if (!new.target) return new Collator(arguments[0], arguments[1]);
    const o = toOptions(arguments[1]);
    const s = {};
    s.usage = getOpt(o, 'usage', 'string', ['sort', 'search'], 'sort');
    getOpt(o, 'localeMatcher', 'string', ['lookup', 'best fit'], 'best fit');
    const co = getOpt(o, 'collation', 'string', null, undefined);
    if (co !== undefined && !/^[a-z0-9]{3,8}(-[a-z0-9]{3,8})*$/i.test(co)) throw new RangeError('Invalid collation : ' + co);
    const numeric = getOpt(o, 'numeric', 'boolean', null, undefined);
    const caseFirst = getOpt(o, 'caseFirst', 'string', ['upper', 'lower', 'false'], undefined);
    const { locale, ext } = resolveLocale(arguments[0], { kn: (v) => ['', 'true', 'false'].includes(v), kf: (v) => ['upper', 'lower', 'false'].includes(v) });
    s.locale = locale.replace(/-u-.*$/, '');
    s.numeric = numeric !== undefined ? numeric : ext.kn !== undefined ? ext.kn !== 'false' : false;
    s.caseFirst = caseFirst !== undefined ? caseFirst : ext.kf || 'false';
    s.sensitivity = getOpt(o, 'sensitivity', 'string', ['base', 'accent', 'case', 'variant'], 'variant');
    s.ignorePunctuation = getOpt(o, 'ignorePunctuation', 'boolean', null, false);
    CO.set(this, s);
  }
  hidden(Collator.prototype, {
    resolvedOptions() {
      const s = brand(CO, this, 'Collator', 'resolvedOptions');
      return { locale: s.locale, usage: s.usage, sensitivity: s.sensitivity, ignorePunctuation: s.ignorePunctuation, collation: 'default', numeric: s.numeric, caseFirst: s.caseFirst };
    },
  });
  Object.defineProperty(Collator.prototype, 'compare', {
    configurable: true,
    get() {
      const s = brand(CO, this, 'Collator', 'compare');
      if (!s.bound) s.bound = (x, y) => collate(s, String(x), String(y));
      return s.bound;
    },
  });
  tag(Collator.prototype, 'Intl.Collator');

  // ---- Intl.RelativeTimeFormat ------------------------------------------------------
  // Units: [long, short (one), short (other), narrow], and the numeric:'auto' phrases (long, short).
  const RT_UNITS = {
    year: ['year', 'yr.', 'yr.', 'y', ['last year', 'this year', 'next year'], ['last yr.', 'this yr.', 'next yr.']],
    quarter: ['quarter', 'qtr.', 'qtrs.', 'q', ['last quarter', 'this quarter', 'next quarter'], ['last qtr.', 'this qtr.', 'next qtr.']],
    month: ['month', 'mo.', 'mo.', 'mo', ['last month', 'this month', 'next month'], ['last mo.', 'this mo.', 'next mo.']],
    week: ['week', 'wk.', 'wk.', 'w', ['last week', 'this week', 'next week'], ['last wk.', 'this wk.', 'next wk.']],
    day: ['day', 'day', 'days', 'd', ['yesterday', 'today', 'tomorrow'], ['yesterday', 'today', 'tomorrow']],
    hour: ['hour', 'hr.', 'hr.', 'h', [null, 'this hour', null], [null, 'this hour', null]],
    minute: ['minute', 'min.', 'min.', 'm', [null, 'this minute', null], [null, 'this minute', null]],
    second: ['second', 'sec.', 'sec.', 's', [null, 'now', null], [null, 'now', null]],
  };
  const RTF = new WeakMap();
  class RelativeTimeFormat {
    constructor(locales, options) {
      if (!new.target) throw new TypeError("Constructor Intl.RelativeTimeFormat requires 'new'");
      const o = toOptions(options);
      getOpt(o, 'localeMatcher', 'string', ['lookup', 'best fit'], 'best fit');
      const s = { locale: resolveLocale(locales, {}).locale };
      s.style = getOpt(o, 'style', 'string', ['long', 'short', 'narrow'], 'long');
      s.numeric = getOpt(o, 'numeric', 'string', ['always', 'auto'], 'always');
      s.nf = new NumberFormat('en-US');
      RTF.set(this, s);
    }
    format(v, unit) { return join(rtfParts(brand(RTF, this, 'RelativeTimeFormat', 'format'), v, unit)); }
    formatToParts(v, unit) {
      const s = brand(RTF, this, 'RelativeTimeFormat', 'formatToParts');
      return rtfParts(s, v, unit).map(([type, value, u]) => (u ? { type, value, unit: u } : { type, value }));
    }
    resolvedOptions() {
      const s = brand(RTF, this, 'RelativeTimeFormat', 'resolvedOptions');
      return { locale: s.locale, style: s.style, numeric: s.numeric, numberingSystem: 'latn' };
    }
  }
  function rtfParts(s, v, unit) {
    v = Number(v);
    if (!Number.isFinite(v)) throw new RangeError('Invalid value');
    const u = String(unit).replace(/s$/, '');
    const t = RT_UNITS[u];
    if (!t) throw new RangeError(`Invalid unit argument for format() '${unit}'`);
    if (s.numeric === 'auto' && (v === -1 || v === 0 || v === 1)) {
      const phrase = (s.style === 'long' ? t[4] : t[5])[v + 1];
      if (phrase) return [['literal', phrase]];
    }
    const past = v < 0 || Object.is(v, -0);
    const numParts = formatParts({ style: 'decimal', mnid: 1, mnfd: 0, mxfd: 3, roundingType: 'fractionDigits', roundingMode: 'halfExpand', trailingZeroDisplay: 'auto', useGrouping: 'auto', signDisplay: 'never', notation: 'standard', compactDisplay: 'short' }, Math.abs(v)).map((p) => [p[0], p[1], u]);
    const one = join(numParts) === '1';
    let label;
    let gap = ' ';
    if (s.style === 'long') label = one ? t[0] : t[0] + 's';
    else if (s.style === 'short') label = one ? t[1] : t[2];
    else { label = t[3]; gap = ''; }
    if (s.style === 'short' && u === 'day') label = one ? 'day' : 'days';
    if (s.style === 'narrow' && u === 'day') label = 'd';
    return past ? numParts.concat([['literal', `${gap}${label} ago`]]) : [['literal', 'in ']].concat(numParts, [['literal', `${gap}${label}`]]);
  }
  tag(RelativeTimeFormat.prototype, 'Intl.RelativeTimeFormat');

  // ---- Intl.ListFormat -----------------------------------------------------------------
  const LF = new WeakMap();
  class ListFormat {
    constructor(locales, options) {
      if (!new.target) throw new TypeError("Constructor Intl.ListFormat requires 'new'");
      const o = toOptions(options);
      getOpt(o, 'localeMatcher', 'string', ['lookup', 'best fit'], 'best fit');
      const s = { locale: resolveLocale(locales, {}).locale };
      s.type = getOpt(o, 'type', 'string', ['conjunction', 'disjunction', 'unit'], 'conjunction');
      s.style = getOpt(o, 'style', 'string', ['long', 'short', 'narrow'], 'long');
      LF.set(this, s);
    }
    format(list) { return join(lfParts(brand(LF, this, 'ListFormat', 'format'), list)); }
    formatToParts(list) { return toObjects(lfParts(brand(LF, this, 'ListFormat', 'formatToParts'), list)); }
    resolvedOptions() { const s = brand(LF, this, 'ListFormat', 'resolvedOptions'); return { locale: s.locale, type: s.type, style: s.style }; }
  }
  function lfParts(s, list) {
    const items = [];
    if (list !== undefined) {
      for (const x of list) {
        if (typeof x !== 'string') throw new TypeError(`Iterable yielded ${String(x)} which is not a string`);
        items.push(x);
      }
    }
    // [separator, between the last two (2 items), between the last two (3+ items)]
    const p = {
      conjunction: { long: [', ', ' and ', ', and '], short: [', ', ' & ', ', & '], narrow: [', ', ', ', ', '] },
      disjunction: { long: [', ', ' or ', ', or '], short: [', ', ' or ', ', or '], narrow: [', ', ' or ', ', or '] },
      unit: { long: [', ', ', ', ', '], short: [', ', ', ', ', '], narrow: [' ', ' ', ' '] },
    }[s.type][s.style];
    const out = [];
    items.forEach((x, i) => {
      if (i) out.push(['literal', i < items.length - 1 ? p[0] : items.length === 2 ? p[1] : p[2]]);
      out.push(['element', x]);
    });
    return out;
  }
  tag(ListFormat.prototype, 'Intl.ListFormat');

  // ---- Intl.Segmenter --------------------------------------------------------------------
  const GRAPHEME = /\r\n|\p{RI}\p{RI}|(?:\p{Extended_Pictographic}(?:\p{EMod}|️|⃣)*(?:‍\p{Extended_Pictographic}(?:\p{EMod}|️)*)*|[ᄀ-ᅟ]+[ᅠ-ᆧ]*[ᆨ-ᇿ]*|[^])(?:[\p{M}‌‍︀-️]|\p{EMod})*/gsu;
  const WORD = /[\p{L}\p{N}\p{M}_]+(?:(?:['’.:](?=[\p{L}\p{N}])|(?<=\p{N})[,;](?=\p{N}))[\p{L}\p{N}\p{M}_]+)*|[ \t  - 　]+|\r\n|[^]/gsu;
  const SENTENCE = /[^.!?。！？]+(?:[.!?。！？]+['")\]»”’]*\s*|$)|[.!?。！？]+\s*/gsu;
  const SEG = new WeakMap();
  class Segmenter {
    constructor(locales, options) {
      if (!new.target) throw new TypeError("Constructor Intl.Segmenter requires 'new'");
      const o = toOptions(options);
      getOpt(o, 'localeMatcher', 'string', ['lookup', 'best fit'], 'best fit');
      SEG.set(this, { locale: resolveLocale(locales, {}).locale, granularity: getOpt(o, 'granularity', 'string', ['grapheme', 'word', 'sentence'], 'grapheme') });
    }
    segment(input) {
      const s = brand(SEG, this, 'Segmenter', 'segment');
      return new Segments(s, String(input));
    }
    resolvedOptions() { const s = brand(SEG, this, 'Segmenter', 'resolvedOptions'); return { locale: s.locale, granularity: s.granularity }; }
  }
  tag(Segmenter.prototype, 'Intl.Segmenter');
  function segmentList(s, input) {
    const re = new RegExp(s.granularity === 'grapheme' ? GRAPHEME : s.granularity === 'word' ? WORD : SENTENCE);
    const out = [];
    let m;
    re.lastIndex = 0;
    while ((m = re.exec(input)) && m[0] !== '') {
      const seg = { segment: m[0], index: m.index, input };
      if (s.granularity === 'word') seg.isWordLike = /[\p{L}\p{N}]/u.test(m[0]);
      out.push(seg);
    }
    return out;
  }
  class Segments {
    constructor(s, input) { this[$$s] = s; this[$$input] = input; }
    containing(i) {
      i = i === undefined ? 0 : Math.trunc(Number(i)) || 0;
      if (i < 0 || i >= this[$$input].length) return undefined;
      return segmentList(this[$$s], this[$$input]).find((x) => i >= x.index && i < x.index + x.segment.length);
    }
    [Symbol.iterator]() { return segmentList(this[$$s], this[$$input])[Symbol.iterator](); }
  }

  // ---- Intl.DisplayNames ----------------------------------------------------------------
  const REGIONS = {
    US: 'United States', GB: 'United Kingdom', CN: 'China', JP: 'Japan', DE: 'Germany', FR: 'France', IN: 'India', BR: 'Brazil', CA: 'Canada', AU: 'Australia',
    KR: 'South Korea', RU: 'Russia', IT: 'Italy', ES: 'Spain', MX: 'Mexico', ID: 'Indonesia', NL: 'Netherlands', SA: 'Saudi Arabia', TR: 'Türkiye',
    CH: 'Switzerland', TW: 'Taiwan', HK: 'Hong Kong', SG: 'Singapore', SE: 'Sweden', PL: 'Poland', BE: 'Belgium', AR: 'Argentina', NO: 'Norway',
    AT: 'Austria', IL: 'Israel', IE: 'Ireland', DK: 'Denmark', ZA: 'South Africa', EG: 'Egypt', NG: 'Nigeria', PH: 'Philippines', VN: 'Vietnam',
    TH: 'Thailand', MY: 'Malaysia', PK: 'Pakistan', BD: 'Bangladesh', UA: 'Ukraine', NZ: 'New Zealand', FI: 'Finland', PT: 'Portugal', GR: 'Greece',
    CZ: 'Czechia', RO: 'Romania', HU: 'Hungary', CL: 'Chile', CO: 'Colombia', PE: 'Peru', AE: 'United Arab Emirates', KE: 'Kenya', 419: 'Latin America',
    MO: 'Macao', KP: 'North Korea', IR: 'Iran', IQ: 'Iraq', SY: 'Syria', VE: 'Venezuela', CU: 'Cuba', QA: 'Qatar', KW: 'Kuwait', MA: 'Morocco',
    DZ: 'Algeria', ET: 'Ethiopia', LK: 'Sri Lanka', NP: 'Nepal', MM: 'Myanmar (Burma)', KH: 'Cambodia', LU: 'Luxembourg', IS: 'Iceland', EE: 'Estonia',
  };
  const LANGUAGES = {
    en: 'English', fr: 'French', de: 'German', es: 'Spanish', it: 'Italian', pt: 'Portuguese', ru: 'Russian', zh: 'Chinese', ja: 'Japanese', ko: 'Korean',
    ar: 'Arabic', hi: 'Hindi', bn: 'Bangla', pa: 'Punjabi', ur: 'Urdu', id: 'Indonesian', ms: 'Malay', th: 'Thai', vi: 'Vietnamese', tr: 'Turkish',
    nl: 'Dutch', sv: 'Swedish', no: 'Norwegian', nb: 'Norwegian Bokmål', da: 'Danish', fi: 'Finnish', pl: 'Polish', cs: 'Czech', hu: 'Hungarian',
    ro: 'Romanian', el: 'Greek', he: 'Hebrew', fa: 'Persian', uk: 'Ukrainian', sw: 'Swahili', ta: 'Tamil', te: 'Telugu', mr: 'Marathi', gu: 'Gujarati',
    kn: 'Kannada', ml: 'Malayalam', yue: 'Cantonese', tl: 'Tagalog', fil: 'Filipino', ca: 'Catalan', sk: 'Slovak', bg: 'Bulgarian', hr: 'Croatian',
    sr: 'Serbian', lt: 'Lithuanian', lv: 'Latvian', et: 'Estonian', is: 'Icelandic', ga: 'Irish', cy: 'Welsh', la: 'Latin',
    'en-US': 'American English', 'en-GB': 'British English', 'en-AU': 'Australian English', 'en-CA': 'Canadian English', 'fr-CA': 'Canadian French',
    'fr-CH': 'Swiss French', 'es-MX': 'Mexican Spanish', 'es-419': 'Latin American Spanish', 'es-ES': 'European Spanish', 'pt-BR': 'Brazilian Portuguese',
    'pt-PT': 'European Portuguese', 'zh-Hans': 'Simplified Chinese', 'zh-Hant': 'Traditional Chinese', 'de-AT': 'Austrian German',
    'de-CH': 'Swiss High German', 'nl-BE': 'Flemish',
  };
  const SCRIPTS = { Latn: 'Latin', Cyrl: 'Cyrillic', Arab: 'Arabic', Hans: 'Simplified', Hant: 'Traditional', Jpan: 'Japanese', Kore: 'Korean', Deva: 'Devanagari', Grek: 'Greek', Hebr: 'Hebrew', Thai: 'Thai', Hani: 'Han' };
  const CALENDARS = { gregory: 'Gregorian Calendar', buddhist: 'Buddhist Calendar', chinese: 'Chinese Calendar', islamic: 'Hijri Calendar', japanese: 'Japanese Calendar', hebrew: 'Hebrew Calendar', iso8601: 'ISO-8601 Calendar' };
  const FIELDS = { era: 'era', year: 'year', quarter: 'quarter', month: 'month', weekOfYear: 'week', weekday: 'day of the week', day: 'day', dayPeriod: 'AM/PM', hour: 'hour', minute: 'minute', second: 'second', timeZoneName: 'time zone' };
  const DN = new WeakMap();
  class DisplayNames {
    constructor(locales, options) {
      if (!new.target) throw new TypeError("Constructor Intl.DisplayNames requires 'new'");
      if (options === undefined) throw new TypeError('Required option type is missing');
      const o = toOptions(options);
      getOpt(o, 'localeMatcher', 'string', ['lookup', 'best fit'], 'best fit');
      const s = { locale: resolveLocale(locales, {}).locale };
      s.style = getOpt(o, 'style', 'string', ['narrow', 'short', 'long'], 'long');
      s.type = getOpt(o, 'type', 'string', ['language', 'region', 'script', 'currency', 'calendar', 'dateTimeField'], undefined);
      if (s.type === undefined) throw new TypeError('Required option type is missing');
      s.fallback = getOpt(o, 'fallback', 'string', ['code', 'none'], 'code');
      s.languageDisplay = getOpt(o, 'languageDisplay', 'string', ['dialect', 'standard'], 'dialect');
      DN.set(this, s);
    }
    of(code) {
      const s = brand(DN, this, 'DisplayNames', 'of');
      code = String(code);
      let canon = code;
      let name;
      switch (s.type) {
        case 'region':
          if (!/^(?:[a-z]{2}|\d{3})$/i.test(code)) throw new RangeError('invalid_argument');
          canon = code.toUpperCase();
          name = REGIONS[canon];
          break;
        case 'script':
          if (!/^[a-z]{4}$/i.test(code)) throw new RangeError('invalid_argument');
          canon = code[0].toUpperCase() + code.slice(1).toLowerCase();
          name = SCRIPTS[canon];
          break;
        case 'currency':
          if (!/^[a-z]{3}$/i.test(code)) throw new RangeError('invalid_argument');
          canon = code.toUpperCase();
          name = CURRENCIES[canon] && CURRENCIES[canon][5];
          break;
        case 'calendar': name = CALENDARS[code]; break;
        case 'dateTimeField':
          if (!(code in FIELDS)) throw new RangeError('invalid_argument');
          name = FIELDS[code];
          break;
        default: {
          canon = canonicalTag(code);
          const r = parseTag(canon);
          const base = [r.language, r.script, r.region].filter(Boolean).join('-');
          name = s.languageDisplay === 'dialect' && LANGUAGES[base];
          if (!name) {
            const lang = (s.languageDisplay === 'dialect' && r.script && LANGUAGES[r.language + '-' + r.script]) || LANGUAGES[r.language];
            const extra = [r.script && !(LANGUAGES[r.language + '-' + r.script] && s.languageDisplay === 'dialect') ? SCRIPTS[r.script] || r.script : null, r.region ? REGIONS[r.region] || r.region : null].filter(Boolean);
            name = lang ? (extra.length ? `${lang} (${extra.join(', ')})` : lang) : undefined;
          }
        }
      }
      if (name) return name;
      return s.fallback === 'code' ? canon : undefined;
    }
    resolvedOptions() {
      const s = brand(DN, this, 'DisplayNames', 'resolvedOptions');
      const r = { locale: s.locale, style: s.style, type: s.type, fallback: s.fallback };
      if (s.type === 'language') r.languageDisplay = s.languageDisplay;
      return r;
    }
  }
  tag(DisplayNames.prototype, 'Intl.DisplayNames');

  // ---- the namespace ----------------------------------------------------------------------
  const Intl = {};
  for (const [name, C2] of Object.entries({ Collator, DateTimeFormat, DisplayNames, ListFormat, Locale, NumberFormat, PluralRules, RelativeTimeFormat, Segmenter })) {
    if (name !== 'Locale') hidden(C2, { supportedLocalesOf(locales, options) { return supportedLocalesOf(locales, options); } });
    Object.defineProperty(C2, 'name', { value: name, configurable: true });
    hidden(Intl, { [name]: C2 });
  }
  hidden(Intl, {
    getCanonicalLocales(locales) { return canonicalList(locales); },
    supportedValuesOf(key) {
      switch (String(key)) {
        case 'calendar': return ['gregory'];
        case 'collation': return [];
        case 'currency': return Object.keys(CURRENCIES).sort();
        case 'numberingSystem': return ['latn'];
        case 'unit': return SIMPLE_UNITS.slice();
        case 'timeZone': {
          const list = (H('tzList') || []).filter((n) => /^(Africa|America|Antarctica|Arctic|Asia|Atlantic|Australia|Europe|Indian|Pacific)\//.test(n));
          return [...new Set(list.map((n) => LEGACY[n] || n).concat('UTC'))].sort();
        }
        default: throw new RangeError(`Invalid key : ${key}`);
      }
    },
  });
  tag(Intl, 'Intl');
  hidden(g, { Intl });

  // ---- locale-sensitive methods of the built-ins ------------------------------------------
  // The stub may ask for the methods instead of having them defined (V8:
  // each is a data property made when first read).
  const defer = g.__intlDefer;
  const install = defer ? (o, m) => { for (const k of Object.keys(m)) defer.push([o, k, m[k]]); } : hidden;
  const cache = new Map();
  const cached = (key, make) => { let v = cache.get(key); if (!v) { v = make(); cache.set(key, v); } return v; };
  const thisNumber = (v) => {
    if (typeof v === 'number') return v;
    if (v instanceof Number) return v.valueOf();
    throw new TypeError('Number.prototype.toLocaleString requires that \'this\' be a Number');
  };
  install(Number.prototype, {
    toLocaleString: function toLocaleString() {
      const x = thisNumber(this);
      if (arguments[0] === undefined && arguments[1] === undefined) return cached('n', () => new NumberFormat()).format(x);
      return new NumberFormat(arguments[0], arguments[1]).format(x);
    },
  });
  install(BigInt.prototype, {
    toLocaleString: function toLocaleString() {
      const x = BigInt.prototype.valueOf.call(this);
      return new NumberFormat(arguments[0], arguments[1]).format(x);
    },
  });
  install(String.prototype, {
    localeCompare: function localeCompare(that) {
      if (this === undefined || this === null) throw new TypeError('String.prototype.localeCompare called on null or undefined');
      const s = String(this);
      if (arguments[1] === undefined && arguments[2] === undefined) return cached('c', () => new Collator()).compare(s, String(that));
      return new Collator(arguments[1], arguments[2]).compare(s, String(that));
    },
  });
  const dateMethod = (name, required, defaults) => function () {
    if (!(this instanceof Date)) throw new TypeError(`this is not a Date object.`);
    const t = this.getTime();
    if (Number.isNaN(t)) return 'Invalid Date';
    const f = arguments[0] === undefined && arguments[1] === undefined
      ? cached('d' + name, () => createDTF(Object.create(DateTimeFormat.prototype), undefined, undefined, required, defaults))
      : createDTF(Object.create(DateTimeFormat.prototype), arguments[0], arguments[1], required, defaults);
    return f.format(t);
  };
  const methods = { toLocaleString: dateMethod('s', 'any', 'all'), toLocaleDateString: dateMethod('d', 'date', 'date'), toLocaleTimeString: dateMethod('t', 'time', 'time') };
  for (const [name, fn] of Object.entries(methods)) Object.defineProperty(fn, 'name', { value: name, configurable: true });
  install(Date.prototype, methods);
  void pluralOf; void PluralRules; void nfFormat;
})(globalThis);
