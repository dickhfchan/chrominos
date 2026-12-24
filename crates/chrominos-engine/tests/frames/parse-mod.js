import { dep } from './parse-dep.js';
window.modRan = dep;
window.modMeta = import.meta.url;
parent.flog.push('external module: ' + dep + ' p=' + document.querySelectorAll('p').length + ' cur=' + document.currentScript);
