// The worker's lifetime comparison (ADR-0066): each start has an id of its
// own, so a page can tell whether the worker it reaches is the one it
// reached before.
const startId = Math.random().toString(36).slice(2);
chrome.runtime.onMessage.addListener((m, sender, reply) => {
  if (m === 'ping') reply(startId);
  if (m === 'hang') return true;
  return undefined;
});
chrome.runtime.onConnect.addListener((port) => {
  if (port.name === 'chat') port.onMessage.addListener((m) => port.postMessage('re:' + m));
});
