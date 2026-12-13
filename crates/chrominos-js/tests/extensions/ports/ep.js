// A second receiver: an extension page with its own onConnect.
chrome.runtime.onConnect.addListener((port) => {
  if (port.name === 'multi') { port.onMessage.addListener((m) => port.postMessage('ep:' + m)); setTimeout(() => port.disconnect(), 400); }
  if (port.name === 'echo') port.onMessage.addListener((m) => port.postMessage('ep:' + JSON.stringify(m)));
});
