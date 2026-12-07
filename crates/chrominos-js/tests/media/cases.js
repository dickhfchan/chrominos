// <video>/<audio> API cases for the Chrome oracle (scripts/js-oracle.py
// media): what a page sees synchronously. Chrominos decodes no media, so
// canPlayType is left out (Chrome answers "maybe"/"probably").

const V = () => document.createElement('video');
function err(f) { try { f(); return 'ok'; } catch (e) { return e.name; } }

const CASES = [
  "typeof HTMLMediaElement", "V() instanceof HTMLMediaElement", "document.createElement('audio') instanceof HTMLMediaElement", "typeof HTMLAudioElement",
  "new Audio() instanceof HTMLAudioElement", "new Audio().preload", "new Audio('x.mp3').getAttribute('src')", "typeof MediaError", "typeof TimeRanges",
  "HTMLMediaElement.NETWORK_NO_SOURCE + ' ' + HTMLMediaElement.HAVE_ENOUGH_DATA + ' ' + V().NETWORK_LOADING", "MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED",
  "typeof V().load", "typeof V().play", "typeof V().pause", "typeof V().canPlayType",
  "(() => { const v = V(); return [v.paused, v.ended, v.seeking, v.readyState, v.networkState, v.currentTime, v.error, v.volume, v.muted, v.playbackRate].join(); })()",
  "Number.isNaN(V().duration)", "V().src", "V().currentSrc", "V().preload", "V().crossOrigin", "V().autoplay", "V().videoWidth + 'x' + V().videoHeight",
  "V().buffered.length", "String(V().buffered)", "err(() => V().buffered.start(0))", "V().played.length + V().seekable.length",
  "(() => { const v = V(); v.setAttribute('src', 'a.mp4'); return v.src.endsWith('a.mp4'); })()",
  "(() => { const v = V(); v.src = 'a.mp4'; return v.networkState; })()", "(() => { const v = V(); v.src = 'a.mp4'; return v.currentSrc; })()",
  "(() => { const v = V(); v.load(); return v.networkState; })()",
  "(() => { const v = V(); v.loop = true; v.autoplay = true; v.controls = true; return v.outerHTML; })()",
  "(() => { const v = V(); v.muted = true; return v.muted + ' ' + v.hasAttribute('muted'); })()",
  "(() => { const v = V(); v.defaultMuted = true; return v.muted + ' ' + v.outerHTML; })()",
  "(() => { const v = document.createElement('div'); v.innerHTML = '<video muted></video>'; return v.firstChild.muted; })()",
  "(() => { const v = V(); v.playsInline = true; return v.outerHTML; })()", "(() => { const v = V(); v.preload = 'bogus'; return v.preload; })()",
  "(() => { const v = V(); v.preload = 'none'; return v.preload; })()", "(() => { const v = V(); v.crossOrigin = 'x'; return v.crossOrigin; })()",
  "(() => { const v = V(); v.volume = 0.25; return v.volume; })()", "err(() => { V().volume = 2; })", "err(() => { V().volume = NaN; })",
  "(() => { const v = V(); v.currentTime = 5; return v.currentTime; })()", "err(() => { V().currentTime = Infinity; })",
  "(() => { const v = V(); v.width = 320; return v.width + ' ' + v.getAttribute('width'); })()", "V().width",
  "(() => { const v = V(); v.poster = 'p.png'; return v.poster.endsWith('p.png'); })()",
  "(() => { const p = V().play(); p.catch(() => {}); return p instanceof Promise; })()", "(() => { const v = V(); v.play().catch(() => {}); return v.paused; })()",
  "(() => { const v = V(); v.src = 'a.mp4'; v.play().catch(() => {}); return v.paused; })()",
  "(() => { const v = V(); v.pause(); return v.paused + ' ' + v.networkState; })()",
  "String(V())", "String(new Audio())",
];

if (typeof module !== 'undefined') module.exports = CASES;
