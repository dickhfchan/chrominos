log('tla start');
await new Promise((r) => setTimeout(r, 50));
log('tla end ' + document.readyState);
