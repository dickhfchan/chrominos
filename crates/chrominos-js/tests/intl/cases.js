// Intl test cases (FR-JS-12). Each entry is an expression; its value (as
// JSON, or "throws <Name>") in Chrome is recorded in expected.json by
// scripts/js-oracle.py intl and must be reproduced by Chrominos
// (crates/chrominos-js/tests/intl.rs). Expressions that depend on the
// machine's time zone or locale are avoided: time zones are explicit.
const D = 'new Date(Date.UTC(2026, 11, 6, 15, 4, 5, 678))';
const D2 = 'new Date(Date.UTC(2026, 0, 2, 0, 9, 0))';
const D3 = 'new Date(Date.UTC(1999, 6, 15, 12, 0, 0))';
const NF = (n, o) => `new Intl.NumberFormat('en-US', ${JSON.stringify(o || {})}).format(${n})`;
const DF = (d, o) => `new Intl.DateTimeFormat('en-US', ${JSON.stringify(Object.assign({ timeZone: 'UTC' }, o || {}))}).format(${d})`;
const parts = (e) => `${e}.map(p => p.type + ':' + p.value).join('|')`;

const CASES = [
  // --- the namespace
  `typeof Intl`,
  `Object.prototype.toString.call(Intl)`,
  `Intl.getCanonicalLocales(['EN-us', 'de-de', 'zh-hant-tw'])`,
  `Intl.getCanonicalLocales('en')`,
  `(() => { try { Intl.getCanonicalLocales('en_US'); return 'ok'; } catch (e) { return e.name; } })()`,
  `Intl.NumberFormat.supportedLocalesOf(['en-US', 'en'])`,
  `typeof Intl.supportedValuesOf`,
  `Intl.supportedValuesOf('currency').includes('USD')`,
  `Intl.supportedValuesOf('timeZone').includes('America/New_York')`,
  `Intl.supportedValuesOf('unit').includes('kilometer-per-hour')`,

  // --- Intl.Locale
  `new Intl.Locale('en-Latn-US').language`,
  `new Intl.Locale('en-Latn-US').script`,
  `new Intl.Locale('en-Latn-US').region`,
  `new Intl.Locale('en-Latn-US').baseName`,
  `new Intl.Locale('EN-us').toString()`,
  `new Intl.Locale('en', { region: 'GB' }).toString()`,
  `new Intl.Locale('en-US-u-hc-h23').hourCycle`,
  `new Intl.Locale('en').maximize().toString()`,
  `new Intl.Locale('en-Latn-US').minimize().toString()`,

  // --- NumberFormat: decimal
  NF(0), NF(1), NF(-1), NF(1234.5), NF(1234567.891), NF(0.1 + 0.2), NF(1e21), NF(-0),
  NF(NaN), NF(Infinity), NF(-Infinity), NF(1.005, { maximumFractionDigits: 2 }), NF(2.5, { maximumFractionDigits: 0 }),
  NF(-2.5, { maximumFractionDigits: 0 }), NF(0.000001234), NF(123.456, { minimumFractionDigits: 4 }),
  NF(5, { minimumIntegerDigits: 3 }), NF(1234.5678, { maximumSignificantDigits: 3 }), NF(0.00012345, { maximumSignificantDigits: 2 }),
  NF(1, { minimumSignificantDigits: 3 }), NF(1234567, { useGrouping: false }), NF(1234, { useGrouping: 'min2' }),
  NF(12345, { useGrouping: 'min2' }), NF(42, { signDisplay: 'always' }), NF(0, { signDisplay: 'exceptZero' }),
  NF(-3, { signDisplay: 'never' }), NF(-0, { signDisplay: 'negative' }), NF(-1, { signDisplay: 'negative' }),
  NF('12345678901234567890'), NF('12345678901234567890n'), NF('1.5', { maximumFractionDigits: 0, roundingMode: 'floor' }),
  NF(1.25, { maximumFractionDigits: 1, roundingMode: 'halfEven' }), NF(1.35, { maximumFractionDigits: 1, roundingMode: 'halfEven' }),
  NF(-1.5, { maximumFractionDigits: 0, roundingMode: 'trunc' }), NF(1.01, { maximumFractionDigits: 0, roundingMode: 'ceil' }),
  NF(1.5, { minimumFractionDigits: 2, trailingZeroDisplay: 'stripIfInteger' }), NF(1, { minimumFractionDigits: 2, trailingZeroDisplay: 'stripIfInteger' }),
  `(1234.5).toLocaleString()`, `(1234.5).toLocaleString('en-US', { style: 'currency', currency: 'USD' })`,
  `(12345678901234567890n).toLocaleString()`, `(0).toLocaleString('de-DE') === (0).toLocaleString()`,
  `(() => { try { new Intl.NumberFormat('en', { style: 'currency' }); return 'ok'; } catch (e) { return e.name; } })()`,
  `(() => { try { new Intl.NumberFormat('en', { maximumFractionDigits: 101 }); return 'ok'; } catch (e) { return e.name; } })()`,

  // --- NumberFormat: percent, currency, unit
  NF(0.256, { style: 'percent' }), NF(0.25678, { style: 'percent', maximumFractionDigits: 1 }), NF(-0.5, { style: 'percent' }),
  NF(1234.5, { style: 'currency', currency: 'USD' }), NF(-1234.5, { style: 'currency', currency: 'USD' }),
  NF(1234.5, { style: 'currency', currency: 'EUR' }), NF(1234.5, { style: 'currency', currency: 'GBP' }),
  NF(1234.5, { style: 'currency', currency: 'JPY' }), NF(1234.5, { style: 'currency', currency: 'CNY' }),
  NF(1234.5, { style: 'currency', currency: 'CAD' }), NF(1234.5, { style: 'currency', currency: 'CHF' }),
  NF(1234.5, { style: 'currency', currency: 'INR' }), NF(1234.5, { style: 'currency', currency: 'KRW' }),
  NF(1234.5, { style: 'currency', currency: 'USD', currencyDisplay: 'code' }), NF(1234.5, { style: 'currency', currency: 'USD', currencyDisplay: 'name' }),
  NF(1, { style: 'currency', currency: 'USD', currencyDisplay: 'name' }), NF(1234.5, { style: 'currency', currency: 'EUR', currencyDisplay: 'name' }),
  NF(1234.5, { style: 'currency', currency: 'CAD', currencyDisplay: 'narrowSymbol' }), NF(-5, { style: 'currency', currency: 'USD', currencySign: 'accounting' }),
  NF(1234.5, { style: 'currency', currency: 'xyz' }), NF(3, { style: 'currency', currency: 'USD', minimumFractionDigits: 0 }),
  NF(16, { style: 'unit', unit: 'kilometer-per-hour' }), NF(16, { style: 'unit', unit: 'kilometer-per-hour', unitDisplay: 'long' }),
  NF(1, { style: 'unit', unit: 'liter', unitDisplay: 'long' }), NF(5, { style: 'unit', unit: 'megabyte' }),
  NF(5, { style: 'unit', unit: 'megabyte', unitDisplay: 'narrow' }), NF(72, { style: 'unit', unit: 'fahrenheit' }),
  NF(3, { style: 'unit', unit: 'hour', unitDisplay: 'long' }), NF(30, { style: 'unit', unit: 'second', unitDisplay: 'narrow' }),
  NF(50, { style: 'unit', unit: 'percent' }), NF(12, { style: 'unit', unit: 'inch' }), NF(2, { style: 'unit', unit: 'day', unitDisplay: 'long' }),

  // --- NumberFormat: notation
  NF(1234, { notation: 'compact' }), NF(1500000, { notation: 'compact' }), NF(1234567890, { notation: 'compact' }),
  NF(999999, { notation: 'compact' }), NF(1500, { notation: 'compact', compactDisplay: 'long' }), NF(2.5e12, { notation: 'compact', compactDisplay: 'long' }),
  NF(12, { notation: 'compact' }), NF(-45600, { notation: 'compact' }), NF(1234.5, { notation: 'scientific' }),
  NF(0.00123, { notation: 'scientific' }), NF(123456, { notation: 'engineering' }), NF(1500, { notation: 'compact', style: 'currency', currency: 'USD' }),

  // --- NumberFormat: parts, ranges, options
  parts(`new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD' }).formatToParts(-1234.56)`),
  parts(`new Intl.NumberFormat('en-US', { style: 'percent' }).formatToParts(0.5)`),
  parts(`new Intl.NumberFormat('en-US', { notation: 'compact' }).formatToParts(1500000)`),
  parts(`new Intl.NumberFormat('en-US', { style: 'unit', unit: 'kilometer' }).formatToParts(12.5)`),
  `new Intl.NumberFormat('en-US').formatRange(3, 5)`, `new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD' }).formatRange(3, 5)`,
  `JSON.stringify(new Intl.NumberFormat('en-US').resolvedOptions())`,
  `JSON.stringify(new Intl.NumberFormat('en-US', { style: 'currency', currency: 'eur' }).resolvedOptions())`,
  `JSON.stringify(new Intl.NumberFormat('en-US', { style: 'percent' }).resolvedOptions())`,
  `JSON.stringify(new Intl.NumberFormat('en-US', { maximumSignificantDigits: 3 }).resolvedOptions())`,
  `new Intl.NumberFormat().resolvedOptions().locale`,
  `typeof new Intl.NumberFormat().format`, `[1, 2, 3].map(new Intl.NumberFormat('en-US', { minimumFractionDigits: 1 }).format).join(';')`,
  `Intl.NumberFormat('en-US') instanceof Intl.NumberFormat`,

  // --- DateTimeFormat: defaults and styles
  DF(D), DF(D, { timeZone: 'America/New_York' }), DF(D, { timeZone: 'Asia/Shanghai' }), DF(D, { timeZone: 'Asia/Kolkata' }),
  DF(D, { dateStyle: 'full' }), DF(D, { dateStyle: 'long' }), DF(D, { dateStyle: 'medium' }), DF(D, { dateStyle: 'short' }),
  DF(D, { timeStyle: 'full' }), DF(D, { timeStyle: 'long' }), DF(D, { timeStyle: 'medium' }), DF(D, { timeStyle: 'short' }),
  DF(D, { dateStyle: 'medium', timeStyle: 'short' }), DF(D, { dateStyle: 'full', timeStyle: 'long' }), DF(D, { dateStyle: 'short', timeStyle: 'short' }),
  DF(D, { dateStyle: 'long', timeStyle: 'short', timeZone: 'America/Los_Angeles' }), DF(D3, { timeStyle: 'full', timeZone: 'America/Los_Angeles' }),
  DF(D, { timeStyle: 'long', timeZone: 'Europe/London' }), DF(D3, { timeStyle: 'long', timeZone: 'Europe/London' }),
  DF(D, { timeStyle: 'long', timeZone: 'Europe/Paris' }), DF(D, { timeStyle: 'long', timeZone: 'Asia/Tokyo' }),
  DF(D, { timeStyle: 'full', timeZone: 'Asia/Tokyo' }), DF(D, { timeStyle: 'full', timeZone: 'Europe/Berlin' }),

  // --- DateTimeFormat: components
  DF(D, { year: 'numeric', month: 'long', day: 'numeric' }), DF(D, { year: 'numeric', month: 'short', day: 'numeric' }),
  DF(D, { year: 'numeric', month: '2-digit', day: '2-digit' }), DF(D, { year: '2-digit', month: 'numeric', day: 'numeric' }),
  DF(D, { month: 'long' }), DF(D, { month: 'short' }), DF(D, { month: 'narrow' }), DF(D, { weekday: 'long' }), DF(D, { weekday: 'short' }),
  DF(D, { weekday: 'narrow' }), DF(D, { year: 'numeric' }), DF(D, { day: 'numeric' }), DF(D, { month: 'long', day: 'numeric' }),
  DF(D, { month: 'short', year: 'numeric' }), DF(D, { month: 'long', year: 'numeric' }), DF(D, { month: 'numeric', year: 'numeric' }),
  DF(D, { weekday: 'long', year: 'numeric', month: 'long', day: 'numeric' }), DF(D, { weekday: 'short', month: 'short', day: 'numeric' }),
  DF(D, { hour: 'numeric' }), DF(D, { hour: 'numeric', minute: '2-digit' }), DF(D, { hour: '2-digit', minute: '2-digit' }),
  DF(D, { hour: 'numeric', minute: 'numeric', second: 'numeric' }), DF(D, { hour: 'numeric', minute: '2-digit', hour12: false }),
  DF(D2, { hour: 'numeric', minute: '2-digit', hour12: false }), DF(D2, { hour: 'numeric', minute: '2-digit' }),
  DF(D2, { hour: 'numeric', minute: '2-digit', hourCycle: 'h23' }), DF(D2, { hour: 'numeric', minute: '2-digit', hourCycle: 'h11' }),
  DF(D2, { hour: 'numeric', hourCycle: 'h24' }), DF(D, { minute: '2-digit', second: '2-digit' }), DF(D, { second: 'numeric' }),
  DF(D, { hour: 'numeric', minute: '2-digit', second: '2-digit', fractionalSecondDigits: 3 }), DF(D, { second: 'numeric', fractionalSecondDigits: 2 }),
  DF(D, { hour: 'numeric', timeZoneName: 'short' }), DF(D, { hour: 'numeric', timeZoneName: 'long' }),
  DF(D, { hour: 'numeric', timeZoneName: 'short', timeZone: 'America/New_York' }), DF(D, { hour: 'numeric', timeZoneName: 'long', timeZone: 'America/New_York' }),
  DF(D, { hour: 'numeric', timeZoneName: 'shortOffset', timeZone: 'Asia/Kolkata' }), DF(D, { hour: 'numeric', timeZoneName: 'longOffset', timeZone: 'Asia/Kolkata' }),
  DF(D, { hour: 'numeric', timeZoneName: 'short', timeZone: 'Asia/Shanghai' }), DF(D, { hour: 'numeric', timeZoneName: 'long', timeZone: 'Asia/Shanghai' }),
  DF(D, { year: 'numeric', era: 'short' }), DF(D, { year: 'numeric', month: 'short', day: 'numeric', era: 'long' }),
  DF(D, { dayPeriod: 'short', hour: 'numeric' }), DF(D, { year: 'numeric', month: 'numeric', day: 'numeric', hour: 'numeric', minute: 'numeric' }),
  DF(D, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }), DF(D, { weekday: 'long', hour: 'numeric' }),
  DF('new Date(Date.UTC(-50, 0, 1))', { year: 'numeric' }), DF('new Date(Date.UTC(2026, 1, 3))', { month: '2-digit', day: '2-digit' }),
  `(() => { try { new Intl.DateTimeFormat('en-US', { timeZone: 'Mars/Base' }); return 'ok'; } catch (e) { return e.name; } })()`,
  `(() => { try { new Intl.DateTimeFormat('en-US', { dateStyle: 'short', hour: 'numeric' }); return 'ok'; } catch (e) { return e.name; } })()`,
  `(() => { try { new Intl.DateTimeFormat('en-US').format(new Date(NaN)); return 'ok'; } catch (e) { return e.name; } })()`,
  DF('Date.UTC(2026, 11, 6)'), DF('0'),

  // --- DateTimeFormat: parts, ranges, options
  parts(`new Intl.DateTimeFormat('en-US', { timeZone: 'UTC', dateStyle: 'medium', timeStyle: 'short' }).formatToParts(${D})`),
  parts(`new Intl.DateTimeFormat('en-US', { timeZone: 'UTC' }).formatToParts(${D})`),
  parts(`new Intl.DateTimeFormat('en-US', { timeZone: 'UTC', weekday: 'long', hour: 'numeric', timeZoneName: 'short' }).formatToParts(${D})`),
  `new Intl.DateTimeFormat('en-US', { timeZone: 'UTC' }).formatRange(${D2}, ${D})`,
  `new Intl.DateTimeFormat('en-US', { timeZone: 'UTC', dateStyle: 'medium' }).formatRange(${D2}, ${D})`,
  `JSON.stringify(new Intl.DateTimeFormat('en-US', { timeZone: 'UTC' }).resolvedOptions())`,
  `JSON.stringify(new Intl.DateTimeFormat('en-US', { timeZone: 'utc', hour: 'numeric', minute: 'numeric' }).resolvedOptions())`,
  `JSON.stringify(new Intl.DateTimeFormat('en-US', { timeZone: 'asia/shanghai', dateStyle: 'long', timeStyle: 'short' }).resolvedOptions())`,
  `JSON.stringify(new Intl.DateTimeFormat('en-US', { timeZone: 'UTC', hour: 'numeric', hour12: false }).resolvedOptions())`,
  `typeof new Intl.DateTimeFormat().resolvedOptions().timeZone`,
  `new Intl.DateTimeFormat().resolvedOptions().calendar`,

  // --- Date.prototype locale methods
  `${D}.toLocaleString('en-US', { timeZone: 'UTC' })`, `${D}.toLocaleDateString('en-US', { timeZone: 'UTC' })`,
  `${D}.toLocaleTimeString('en-US', { timeZone: 'UTC' })`, `${D}.toLocaleDateString('en-US', { timeZone: 'UTC', month: 'long' })`,
  `${D}.toLocaleTimeString('en-US', { timeZone: 'UTC', hour: '2-digit', minute: '2-digit' })`,
  `${D}.toLocaleString('en-US', { timeZone: 'America/Chicago', dateStyle: 'medium' })`,
  `new Date(NaN).toLocaleString()`, `new Date(NaN).toLocaleDateString()`,

  // --- Collator and localeCompare
  `['b', 'a', 'B', 'A', 'á', 'z', 'Z', '10', '9', '_x', 'ä'].sort(new Intl.Collator('en').compare).join(' ')`,
  `['item10', 'item9', 'item1', 'Item2'].sort(new Intl.Collator('en', { numeric: true }).compare).join(' ')`,
  `['résumé', 'resume', 'Resume', 'résume'].sort(new Intl.Collator('en').compare).join(' ')`,
  `new Intl.Collator('en', { sensitivity: 'base' }).compare('a', 'á')`, `new Intl.Collator('en', { sensitivity: 'base' }).compare('a', 'A')`,
  `new Intl.Collator('en', { sensitivity: 'accent' }).compare('a', 'á')`, `new Intl.Collator('en', { sensitivity: 'accent' }).compare('a', 'A')`,
  `new Intl.Collator('en', { sensitivity: 'case' }).compare('a', 'A')`, `new Intl.Collator('en', { sensitivity: 'case' }).compare('a', 'á')`,
  `new Intl.Collator('en').compare('a', 'b')`, `new Intl.Collator('en').compare('a', 'a')`, `new Intl.Collator('en').compare('A', 'a')`,
  `new Intl.Collator('en', { caseFirst: 'upper' }).compare('A', 'a')`, `new Intl.Collator('en', { ignorePunctuation: true }).compare('a-b', 'ab')`,
  `'a'.localeCompare('B')`, `'résumé'.localeCompare('resume', 'en', { sensitivity: 'base' })`, `'a'.localeCompare('a')`,
  `['Zebra', 'apple', 'Äpfel', 'banana', 'Ölig', 'zoo'].sort((a, b) => a.localeCompare(b)).join(' ')`,
  `['a b', 'ab', 'a-b', 'a_b', 'a.b'].sort(new Intl.Collator('en').compare).join('|')`,
  `JSON.stringify(new Intl.Collator('en').resolvedOptions())`,

  // --- PluralRules
  `[0, 1, 2, 1.5, -1, 1.0].map(n => new Intl.PluralRules('en').select(n)).join(' ')`,
  `[0, 1, 2, 3, 4, 11, 12, 13, 21, 22, 23, 101, 111, 112].map(n => new Intl.PluralRules('en', { type: 'ordinal' }).select(n)).join(' ')`,
  `new Intl.PluralRules('en', { minimumFractionDigits: 1 }).select(1)`,
  `JSON.stringify(new Intl.PluralRules('en').resolvedOptions())`,
  `new Intl.PluralRules('en').selectRange(1, 2)`,

  // --- RelativeTimeFormat
  `new Intl.RelativeTimeFormat('en').format(-1, 'day')`, `new Intl.RelativeTimeFormat('en').format(2, 'hours')`,
  `new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(-1, 'day')`, `new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(1, 'day')`,
  `new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(0, 'day')`, `new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(-1, 'week')`,
  `new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(0, 'second')`, `new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(1, 'year')`,
  `new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(-3, 'month')`, `new Intl.RelativeTimeFormat('en', { style: 'short' }).format(-5, 'minute')`,
  `new Intl.RelativeTimeFormat('en', { style: 'narrow' }).format(3, 'month')`, `new Intl.RelativeTimeFormat('en', { style: 'short' }).format(1, 'quarter')`,
  `new Intl.RelativeTimeFormat('en').format(1234.5, 'second')`, `new Intl.RelativeTimeFormat('en').format(-0, 'year')`,
  parts(`new Intl.RelativeTimeFormat('en').formatToParts(100, 'day')`),
  `(() => { try { new Intl.RelativeTimeFormat('en').format(1, 'fortnight'); return 'ok'; } catch (e) { return e.name; } })()`,

  // --- ListFormat
  `new Intl.ListFormat('en').format(['a', 'b', 'c'])`, `new Intl.ListFormat('en').format(['a', 'b'])`, `new Intl.ListFormat('en').format(['a'])`,
  `new Intl.ListFormat('en').format([])`, `new Intl.ListFormat('en', { type: 'disjunction' }).format(['a', 'b', 'c'])`,
  `new Intl.ListFormat('en', { style: 'short' }).format(['a', 'b', 'c'])`, `new Intl.ListFormat('en', { style: 'narrow', type: 'unit' }).format(['a', 'b', 'c'])`,
  `new Intl.ListFormat('en', { type: 'unit' }).format(['a', 'b', 'c'])`, `new Intl.ListFormat('en', { style: 'short', type: 'unit' }).format(['a', 'b'])`,
  parts(`new Intl.ListFormat('en').formatToParts(['x', 'y'])`),

  // --- Segmenter
  `[...new Intl.Segmenter('en', { granularity: 'grapheme' }).segment('héllo👍🏽!')].map(s => s.segment).join('|')`,
  `[...new Intl.Segmenter('en', { granularity: 'grapheme' }).segment('é👨‍👩‍👧')].length`,
  `[...new Intl.Segmenter('en', { granularity: 'word' }).segment("Hello, world! It's 3.5 o'clock.")].map(s => s.segment + (s.isWordLike ? '*' : '')).join('|')`,
  `[...new Intl.Segmenter('en', { granularity: 'sentence' }).segment('One. Two? Three!')].map(s => s.segment).join('|')`,
  `[...new Intl.Segmenter().segment('ab')].map(s => s.index + ':' + s.input).join(' ')`,
  `new Intl.Segmenter('en', { granularity: 'word' }).segment('foo bar').containing(5).segment`,
  `JSON.stringify(new Intl.Segmenter('en', { granularity: 'word' }).resolvedOptions())`,

  // --- DisplayNames
  `new Intl.DisplayNames('en', { type: 'region' }).of('US')`, `new Intl.DisplayNames('en', { type: 'region' }).of('CN')`,
  `new Intl.DisplayNames('en', { type: 'region' }).of('GB')`, `new Intl.DisplayNames('en', { type: 'language' }).of('fr')`,
  `new Intl.DisplayNames('en', { type: 'language' }).of('zh-Hans')`, `new Intl.DisplayNames('en', { type: 'language' }).of('en-US')`,
  `new Intl.DisplayNames('en', { type: 'currency' }).of('EUR')`, `new Intl.DisplayNames('en', { type: 'currency' }).of('JPY')`,
  `new Intl.DisplayNames('en', { type: 'script' }).of('Latn')`, `new Intl.DisplayNames('en', { type: 'region', fallback: 'none' }).of('XQ')`,
  `new Intl.DisplayNames('en', { type: 'region' }).of('XQ')`,
  `(() => { try { new Intl.DisplayNames('en'); return 'ok'; } catch (e) { return e.name; } })()`,

  // --- toStringTag and constructors
  `Object.prototype.toString.call(new Intl.NumberFormat())`, `Object.prototype.toString.call(new Intl.DateTimeFormat())`,
  `Object.prototype.toString.call(new Intl.Collator())`, `Object.prototype.toString.call(new Intl.Segmenter())`,
  `(() => { try { Intl.Collator.prototype.compare.call({}, 'a', 'b'); return 'ok'; } catch (e) { return e.name; } })()`,
  `(() => { try { Intl.PluralRules('en'); return 'ok'; } catch (e) { return e.name; } })()`,
  `Intl.DateTimeFormat.length + ',' + Intl.NumberFormat.length + ',' + Intl.Collator.length`,
];

// --- CLDR tables, generated so every entry is checked
for (const style of ['long', 'short', 'narrow']) {
  for (const unit of ['year', 'quarter', 'month', 'week', 'day', 'hour', 'minute', 'second']) {
    CASES.push(`[-2, -1, 1, 2].map(n => new Intl.RelativeTimeFormat('en', { style: '${style}' }).format(n, '${unit}')).join('|')`);
    CASES.push(`[-1, 0, 1].map(n => new Intl.RelativeTimeFormat('en', { style: '${style}', numeric: 'auto' }).format(n, '${unit}')).join('|')`);
  }
  for (const type of ['conjunction', 'disjunction', 'unit']) {
    CASES.push(`[['a', 'b'], ['a', 'b', 'c', 'd']].map(l => new Intl.ListFormat('en', { style: '${style}', type: '${type}' }).format(l)).join('|')`);
  }
}
const UNITS = ['acre', 'bit', 'byte', 'celsius', 'centimeter', 'day', 'degree', 'fahrenheit', 'fluid-ounce', 'foot', 'gallon', 'gigabit',
  'gigabyte', 'gram', 'hectare', 'hour', 'inch', 'kilobit', 'kilobyte', 'kilogram', 'kilometer', 'liter', 'megabit', 'megabyte', 'meter',
  'microsecond', 'mile', 'mile-scandinavian', 'milliliter', 'millimeter', 'millisecond', 'minute', 'month', 'nanosecond', 'ounce', 'percent',
  'petabyte', 'pound', 'second', 'stone', 'terabit', 'terabyte', 'week', 'yard', 'year', 'kilometer-per-hour', 'mile-per-hour',
  'meter-per-second', 'liter-per-kilometer', 'mile-per-gallon', 'kilobyte-per-second', 'gram-per-liter'];
for (const unit of UNITS) {
  CASES.push(`['short', 'narrow', 'long'].flatMap(d => [1, 2.5].map(n => new Intl.NumberFormat('en-US', { style: 'unit', unit: '${unit}', unitDisplay: d }).format(n))).join('|')`);
}
const ZONES = ['UTC', 'America/New_York', 'America/Chicago', 'America/Denver', 'America/Phoenix', 'America/Los_Angeles', 'America/Anchorage',
  'Pacific/Honolulu', 'America/Toronto', 'America/Halifax', 'America/St_Johns', 'America/Mexico_City', 'America/Sao_Paulo',
  'America/Argentina/Buenos_Aires', 'America/Bogota', 'America/Lima', 'America/Santiago', 'Europe/London', 'Europe/Dublin', 'Europe/Lisbon',
  'Europe/Paris', 'Europe/Berlin', 'Europe/Madrid', 'Europe/Rome', 'Europe/Amsterdam', 'Europe/Stockholm', 'Europe/Warsaw', 'Europe/Athens',
  'Europe/Helsinki', 'Europe/Kyiv', 'Europe/Moscow', 'Africa/Cairo', 'Africa/Johannesburg', 'Africa/Lagos', 'Africa/Nairobi',
  'Asia/Dubai', 'Asia/Karachi', 'Asia/Kolkata', 'Asia/Dhaka', 'Asia/Bangkok', 'Asia/Jakarta', 'Asia/Ho_Chi_Minh', 'Asia/Shanghai', 'Asia/Hong_Kong',
  'Asia/Taipei', 'Asia/Singapore', 'Asia/Kuala_Lumpur', 'Asia/Manila', 'Asia/Seoul', 'Asia/Tokyo', 'Asia/Jerusalem', 'Asia/Tehran', 'Asia/Kathmandu',
  'Australia/Sydney', 'Australia/Melbourne', 'Australia/Brisbane', 'Australia/Adelaide', 'Australia/Perth', 'Pacific/Auckland', 'Etc/GMT+5', 'GMT', 'Etc/UTC'];
for (const tz of ZONES) {
  CASES.push(`[${D}, ${D3}].flatMap(d => ['short', 'long', 'shortOffset', 'longOffset', 'shortGeneric', 'longGeneric'].map(n => new Intl.DateTimeFormat('en-US', { timeZone: '${tz}', timeZoneName: n }).formatToParts(d).find(p => p.type === 'timeZoneName').value)).join('|') + '|' + new Intl.DateTimeFormat('en-US', { timeZone: '${tz}' }).resolvedOptions().timeZone`);
}
const CURRENCIES = ['USD', 'EUR', 'GBP', 'JPY', 'CNY', 'CAD', 'AUD', 'CHF', 'HKD', 'INR', 'KRW', 'MXN', 'NZD', 'SGD', 'SEK', 'NOK', 'DKK',
  'BRL', 'RUB', 'ZAR', 'TRY', 'TWD', 'THB', 'ILS', 'PLN', 'PHP', 'IDR', 'VND', 'AED', 'SAR', 'EGP', 'NGN', 'ARS', 'CLP', 'COP', 'CZK',
  'HUF', 'MYR', 'PKR', 'BDT', 'UAH', 'KWD', 'BHD', 'ISK', 'XAF', 'XOF', 'BTC'];
for (const c of CURRENCIES) {
  CASES.push(`['symbol', 'narrowSymbol', 'code', 'name'].flatMap(d => [1, -1234.5].map(n => new Intl.NumberFormat('en-US', { style: 'currency', currency: '${c}', currencyDisplay: d }).format(n))).join('|') + '|' + new Intl.DisplayNames('en', { type: 'currency' }).of('${c}')`);
}
for (const [type, codes] of [
  ['region', 'US GB CN JP DE FR IN BR CA AU KR RU IT ES MX ID NL SA TR CH TW HK SG SE PL BE AR NO AT IL IE DK ZA EG NG PH VN TH MY PK BD UA NZ FI PT GR CZ RO HU CL CO PE AE KE 419 001 150'],
  ['language', 'en fr de es it pt ru zh ja ko ar hi bn pa ur id ms th vi tr nl sv no da fi pl cs hu ro el he fa uk sw ta te mr gu kn ml en-US en-GB en-AU en-CA fr-CA es-MX es-419 pt-BR pt-PT zh-Hans zh-Hant zh-TW de-AT de-CH nl-BE'],
  ['script', 'Latn Cyrl Arab Hans Hant Jpan Kore Deva Grek Hebr Thai'],
  ['calendar', 'gregory buddhist chinese islamic japanese'],
  ['dateTimeField', 'era year quarter month weekOfYear weekday day dayPeriod hour minute second timeZoneName'],
]) {
  CASES.push(`'${codes}'.split(' ').map(c => new Intl.DisplayNames('en', { type: '${type}' }).of(c)).join('|')`);
}
for (const n of [0, 1, 6, 11, 12, 13, 17, 18, 21, 23]) {
  CASES.push(`['narrow', 'short', 'long'].map(p => new Intl.DateTimeFormat('en-US', { timeZone: 'UTC', hour: 'numeric', dayPeriod: p }).format(Date.UTC(2026, 0, 1, ${n}, 30))).join('|') + '|' + new Intl.DateTimeFormat('en-US', { timeZone: 'UTC', dayPeriod: 'long' }).format(Date.UTC(2026, 0, 1, ${n}))`);
}
CASES.push(`new Intl.DateTimeFormat('en-US', { timeZone: 'UTC', hour: 'numeric', dayPeriod: 'short' }).format(Date.UTC(2026, 0, 1, 12, 0))`);
CASES.push(`new Intl.DateTimeFormat('en-US', { timeZone: 'UTC', hour: 'numeric', dayPeriod: 'short' }).format(Date.UTC(2026, 0, 1, 0, 0))`);
for (const n of [1e3, 1.5e4, 9.99e5, 1e6, 2.345e7, 1e9, 1e12, 1.234e15, 1e18, 0.5]) {
  CASES.push(`['short', 'long'].map(c => new Intl.NumberFormat('en-US', { notation: 'compact', compactDisplay: c }).format(${n})).join('|')`);
}
for (const o of [{}, { minimumFractionDigits: 2 }, { maximumSignificantDigits: 2 }]) {
  CASES.push(`[1, 2, 3, 4, 11, 12, 1.5].map(n => new Intl.PluralRules('en', ${JSON.stringify(o)}).select(n)).join(' ')`);
}
for (const [a, b] of [[`${D2}`, `${D}`], [`${D}`, `new Date(Date.UTC(2026, 11, 9, 1))`], [`${D}`, `new Date(Date.UTC(2026, 11, 6, 17, 30))`], [`${D}`, `${D}`], [`${D3}`, `${D}`]]) {
  for (const o of [{}, { dateStyle: 'long' }, { dateStyle: 'medium', timeStyle: 'short' }, { hour: 'numeric', minute: 'numeric' }, { month: 'short', day: 'numeric' }, { year: 'numeric', month: 'long' }]) {
    CASES.push(`new Intl.DateTimeFormat('en-US', ${JSON.stringify(Object.assign({ timeZone: 'UTC' }, o))}).formatRange(${a}, ${b})`);
  }
}
for (const [a, b] of [[3, 5], [3, 3], [1000, 5000], [-5, 3], [0.5, 1.5]]) {
  for (const o of [{}, { style: 'currency', currency: 'USD' }, { style: 'percent' }, { notation: 'compact' }, { style: 'unit', unit: 'kilometer' }]) {
    CASES.push(`new Intl.NumberFormat('en-US', ${JSON.stringify(o)}).formatRange(${a}, ${b})`);
  }
}

if (typeof module !== 'undefined') module.exports = CASES;
