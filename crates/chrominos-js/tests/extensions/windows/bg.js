// The chrome.windows comparison (ADR-0066): run by `runCases()`, its
// answers one per line. Window and tab ids differ between browsers, so
// they are shown by what they equal.
const events = [];
chrome.windows.onCreated.addListener((w) => events.push('created:' + Object.keys(w).sort().join(',')));
chrome.windows.onRemoved.addListener((id) => events.push('removed:' + typeof id));
chrome.windows.onFocusChanged.addListener((id) => events.push('focus:' + (id === chrome.windows.WINDOW_ID_NONE ? 'none' : typeof id)));
chrome.windows.onBoundsChanged.addListener(() => events.push('bounds'));

const out = [];
async function runCases() {
  const log = (s) => out.push(s);
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  const err = async (f) => { try { const v = await Promise.race([f(), wait(3000).then(() => 'timeout')]); return '=' + JSON.stringify(v); } catch (e) { return '!' + e.constructor.name + ':' + e.message; } };
  log('consts=' + [chrome.windows.WINDOW_ID_NONE, chrome.windows.WINDOW_ID_CURRENT].join(','));
  log('types=' + JSON.stringify(chrome.windows.WindowType) + ' ' + JSON.stringify(chrome.windows.WindowState) + ' ' + JSON.stringify(chrome.windows.CreateType));
  log('api=' + Object.keys(chrome.windows).sort().join(','));
  const cur = await chrome.windows.getCurrent();
  log('current keys=' + Object.keys(cur).sort().join(',') + ' type=' + cur.type + ' state=' + cur.state + ' focused=' + cur.focused + ' incognito=' + cur.incognito + ' alwaysOnTop=' + cur.alwaysOnTop + ' tabs=' + typeof cur.tabs);
  const pop = await chrome.windows.getCurrent({ populate: true });
  log('populated tabs=' + pop.tabs.length + ' windowIds=' + pop.tabs.every((t) => t.windowId === cur.id) + ' tabkeys=' + Object.keys(pop.tabs[0]).sort().join(','));
  const last = await chrome.windows.getLastFocused();
  log('lastFocused same=' + (last.id === cur.id));
  const all = await chrome.windows.getAll();
  log('all=' + all.length + ' first=' + (all[0].id === cur.id) + ' tabs=' + typeof all[0].tabs);
  log('all-populate=' + (await chrome.windows.getAll({ populate: true }))[0].tabs.length);
  log('all-types-normal=' + (await chrome.windows.getAll({ windowTypes: ['normal'] })).length + ' popup=' + (await chrome.windows.getAll({ windowTypes: ['popup'] })).length);
  const got = await chrome.windows.get(cur.id);
  log('get same=' + (got.id === cur.id) + ' keys=' + Object.keys(got).sort().join(','));
  log('get-current-const same=' + ((await chrome.windows.get(chrome.windows.WINDOW_ID_CURRENT)).id === cur.id));
  log('get-bad' + await err(() => chrome.windows.get(987654)));
  log('get-none' + await err(() => chrome.windows.get(-1)));
  log('get-str' + await err(() => chrome.windows.get('x')));
  log('get-noarg' + await err(() => chrome.windows.get()));
  log('getAll-bad' + await err(() => chrome.windows.getAll({ populat: true })));
  log('cb-bad=' + await new Promise((r) => chrome.windows.get(987654, (w) => r(typeof w + ':' + (chrome.runtime.lastError && chrome.runtime.lastError.message)))));
  log('tabs-windowId=' + (await chrome.tabs.query({})).every((t) => t.windowId === cur.id));
  log('tabs-query-current=' + ((await chrome.tabs.query({ windowId: chrome.windows.WINDOW_ID_CURRENT })).length === pop.tabs.length) + ' bad=' + (await chrome.tabs.query({ windowId: 987654 })).length);
  log('update-focused' + await err(async () => { const w = await chrome.windows.update(cur.id, { focused: true }); return Object.keys(w).sort().join(',') + ' ' + (w.id === cur.id); }));
  log('update-bad' + await err(() => chrome.windows.update(987654, { focused: true })));
  log('update-badprop' + await err(() => chrome.windows.update(cur.id, { focus: true })));
  log('update-state' + await err(async () => (await chrome.windows.update(cur.id, { drawAttention: true })).state));
  log('remove-bad' + await err(() => chrome.windows.remove(987654)));
  events.length = 0;
  const w = await chrome.windows.create({ url: 'about:blank#w' });
  log('create keys=' + Object.keys(w).sort().join(',') + ' tabs=' + w.tabs.length + ' tabWindow=' + (w.tabs[0].windowId === w.id) + ' type=' + w.type + ' new=' + (w.id !== cur.id) + ' pendingUrl=' + w.tabs[0].pendingUrl + ' active=' + w.tabs[0].active + ' index=' + w.tabs[0].index);
  await wait(500);
  log('after-create all=' + (await chrome.windows.getAll()).length + ' events=' + events.join('|'));
  events.length = 0;
  log('create-badprop' + await err(() => chrome.windows.create({ urll: 'x' })));
  log('create-badtype' + await err(() => chrome.windows.create({ type: 'nope' })));
  log('remove' + await err(() => chrome.windows.remove(w.id)));
  await wait(500);
  log('after-remove all=' + (await chrome.windows.getAll()).length + ' events=' + events.join('|'));
  log(('remove-again' + await err(() => chrome.windows.remove(w.id))).replace(String(w.id), 'W'));
  events.length = 0;
  const t = await chrome.tabs.create({ url: 'about:blank#t', active: false });
  log('tabs.create windowId=' + (t.windowId === cur.id));
  await chrome.tabs.remove(t.id);
  log('tab-events=' + events.join('|'));
  return out.join('\n');
}

// Chrominos's test asks from an extension page; Chrome's is run directly.
chrome.runtime.onMessage.addListener((m, sender, reply) => {
  if (m === 'run') { runCases().then(reply); return true; }
  if (m === 'events') reply(events.join('|'));
  return undefined;
});
