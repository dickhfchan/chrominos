import { b } from './_wdep.js';
let imp;
try { importScripts('_wdep.js'); imp = 'imported'; } catch (e) { imp = e.name + ': ' + e.message; }
const m = await import('./_wdep.js');
postMessage([b, m.b === b, typeof window, typeof document, import.meta.url.split('/').pop(), imp, this === undefined, self.name].join(' / '));
