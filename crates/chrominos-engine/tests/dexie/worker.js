// A classic worker loads Dexie's UMD build with importScripts().
self.onunhandledrejection = (e) => postMessage('unhandled ' + (e.reason && e.reason.stack || e.reason));
try {
  importScripts('dexie.js', 'suite.js');
  dexieSuite(Dexie, 'classic').then(postMessage, (e) => postMessage('failed ' + e));
} catch (e) {
  postMessage('threw ' + (e && e.stack || e));
}
