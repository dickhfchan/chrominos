import { one } from './_cyc1.js';
export const two = 2;
log('cyc2 sees one ' + (() => { try { return one; } catch (e) { return e.name; } })());
