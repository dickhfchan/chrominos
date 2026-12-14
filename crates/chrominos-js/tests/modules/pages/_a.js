import { b } from './_b.js';
import def, { counter } from './_c.js';
log('a runs, b=' + b + ' def=' + def + ' counter=' + counter() + ' this=' + (this === undefined) + ' cur=' + document.currentScript);
export const a = 'A';
