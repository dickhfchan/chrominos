// A module worker imports Dexie's ES module build.
import Dexie from './dexie.mjs';
import './suite.js';
self.onunhandledrejection = (e) => postMessage('unhandled ' + (e.reason && e.reason.stack || e.reason));
dexieSuite(Dexie, 'module').then(postMessage, (e) => postMessage('failed ' + e));
