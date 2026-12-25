// Web Animations cases for the Chrome oracle (scripts/js-oracle.py
// animation): the object model and the timing model as scripts see them
// (Web Animations 1; FR-JS-39). Each case is synchronous: what a pending
// task or the clock would change is not looked at.

document.body.insertAdjacentHTML('beforeend', '<div id=box></div><div id=other><span id=inner></span></div>');
const $ = (id) => document.getElementById(id);
const sorted = (o) => Object.keys(o).sort().map((k) => k + '=' + (typeof o[k] === 'number' && Number.isFinite(o[k]) ? Number(o[k].toFixed(3)) : o[k])).join(' ');
const state = (a) => [a.playState, a.pending, a.currentTime, a.startTime === null ? null : typeof a.startTime, a.playbackRate].join(',');
const fresh = (kf, o) => { const a = $('box').animate(kf === undefined ? { opacity: [0, 1] } : kf, o === undefined ? 1000 : o); return a; };
const done = (a) => { a.cancel(); return a; };
const tryName = (f) => { try { f(); return 'ok'; } catch (e) { return e.name; } };

const CASES = [
  // The interfaces.
  "['Animation','AnimationEffect','AnimationPlaybackEvent','AnimationTimeline','DocumentTimeline','KeyframeEffect','CSSAnimation','CSSTransition'].map((n) => typeof window[n]).join()",
  "[Object.getPrototypeOf(Animation.prototype) === EventTarget.prototype, Object.getPrototypeOf(KeyframeEffect.prototype) === AnimationEffect.prototype, Object.getPrototypeOf(DocumentTimeline.prototype) === AnimationTimeline.prototype, Object.getPrototypeOf(CSSAnimation.prototype) === Animation.prototype, Object.getPrototypeOf(AnimationPlaybackEvent.prototype) === Event.prototype].join()",
  "[tryName(() => new AnimationTimeline()), tryName(() => new AnimationEffect()), tryName(() => new CSSAnimation()), tryName(() => new CSSTransition()), tryName(() => new DocumentTimeline()), tryName(() => new Animation()), tryName(() => new KeyframeEffect()), tryName(() => new KeyframeEffect(null, null))].join()",
  "[String(new Animation()), String(document.timeline), String(new KeyframeEffect(null, null)), String(new AnimationPlaybackEvent('finish'))].join()",
  "[document.timeline instanceof DocumentTimeline, document.timeline === document.timeline, typeof document.timeline.currentTime, document.timeline.duration].join()",
  "[tryName(() => new Animation(1)), tryName(() => new Animation(null, 1)), tryName(() => new KeyframeEffect(1, null)), tryName(() => new KeyframeEffect({}, null)), tryName(() => new DocumentTimeline({ originTime: NaN }))].join()",
  // A new animation.
  "(() => { const a = new Animation(); return state(a) + '|' + [a.effect, a.timeline === document.timeline, a.id, a.replaceState, a.onfinish, a.oncancel, a.onremove, a.ready instanceof Promise, a.finished instanceof Promise].join(); })()",
  "(() => { const a = new Animation(null, null); return [a.timeline, a.playState, a.currentTime].join(); })()",
  "(() => { const e = new KeyframeEffect($('box'), { opacity: [0, 1] }, 500); const a = new Animation(e); return [a.effect === e, state(a), e.target === $('box')].join('|'); })()",
  // animate().
  "(() => { const a = fresh(); const r = [a instanceof Animation, a.effect instanceof KeyframeEffect, a.effect.target === $('box'), a.timeline === document.timeline, state(a)].join('|'); done(a); return r; })()",
  "(() => { const a = fresh({ opacity: [0, 1] }, { duration: 300, id: 'fade' }); const r = a.id; done(a); return r; })()",
  "(() => { const a = fresh(); const r = [$('box').getAnimations().length, $('box').getAnimations()[0] === a, document.getAnimations().includes(a), $('other').getAnimations().length]; done(a); return r.concat($('box').getAnimations().length).join(); })()",
  "(() => { const a = $('inner').animate(null, 1000); const r = [$('other').getAnimations().length, $('other').getAnimations({ subtree: true }).length, $('inner').getAnimations().length].join(); done(a); return r; })()",
  "[tryName(() => $('box').animate({ opacity: [0, 1] }, { duration: -1 })), tryName(() => $('box').animate({ opacity: [0, 1] }, { duration: 'slow' })), tryName(() => $('box').animate({ opacity: [0, 1] }, { iterations: -1 })), tryName(() => $('box').animate({ opacity: [0, 1] }, { fill: 'sideways' })), tryName(() => $('box').animate({ opacity: [0, 1] }, { direction: 'up' })), tryName(() => $('box').animate({ opacity: [0, 1] }, { iterationStart: -1 })), tryName(() => $('box').animate(5, 100))].join()",
  // Timing.
  "sorted(new KeyframeEffect(null, null).getTiming())",
  "sorted(new KeyframeEffect(null, null, 250).getTiming())",
  "sorted(new KeyframeEffect(null, null, { duration: 200, iterations: 3, delay: 50, endDelay: 10, fill: 'both', direction: 'alternate', easing: 'ease-in', iterationStart: 0.5 }).getTiming())",
  "sorted(new KeyframeEffect(null, null).getComputedTiming())",
  "sorted(new KeyframeEffect(null, null, { duration: 200, iterations: 3, delay: 50, endDelay: 10, fill: 'both' }).getComputedTiming())",
  "sorted(new KeyframeEffect(null, null, { duration: 200, iterations: Infinity }).getComputedTiming())",
  "(() => { const e = new KeyframeEffect(null, null, 100); e.updateTiming({ duration: 400, fill: 'forwards' }); return sorted(e.getTiming()); })()",
  "(() => { const e = new KeyframeEffect(null, null, 100); return [tryName(() => e.updateTiming({ duration: -5 })), tryName(() => e.updateTiming({ iterations: -1 })), tryName(() => e.updateTiming({ fill: 'x' })), e.getTiming().duration].join(); })()",
  "(() => { const a = fresh({ opacity: [0, 1] }, { duration: 200, iterations: 2, fill: 'both' }); a.pause(); a.currentTime = 50; const r = sorted(a.effect.getComputedTiming()); done(a); return r; })()",
  "(() => { const a = fresh({ opacity: [0, 1] }, { duration: 200, iterations: 2, fill: 'both', direction: 'alternate' }); a.pause(); a.currentTime = 250; const r = sorted(a.effect.getComputedTiming()); done(a); return r; })()",
  "(() => { const a = fresh({ opacity: [0, 1] }, { duration: 200, iterations: 2, fill: 'both' }); a.finish(); const r = sorted(a.effect.getComputedTiming()); done(a); return r; })()",
  "(() => { const a = fresh({ opacity: [0, 1] }, { duration: 200, delay: 100 }); a.pause(); a.currentTime = 40; const r = sorted(a.effect.getComputedTiming()); done(a); return r; })()",
  "(() => { const a = fresh({ opacity: [0, 1] }, { duration: 200, delay: 100, fill: 'backwards' }); a.pause(); a.currentTime = 40; const r = sorted(a.effect.getComputedTiming()); done(a); return r; })()",
  "(() => { const a = fresh({ opacity: [0, 1] }, { duration: 200 }); a.finish(); const r = sorted(a.effect.getComputedTiming()); done(a); return r; })()",
  // Keyframes.
  "new KeyframeEffect(null, null).getKeyframes().length",
  "new KeyframeEffect(null, { opacity: [0, 1] }).getKeyframes().map(sorted).join('|')",
  "new KeyframeEffect(null, { opacity: [0, 0.5, 1], left: ['0px', '10px'] }).getKeyframes().map(sorted).join('|')",
  "new KeyframeEffect(null, { opacity: 1 }).getKeyframes().map(sorted).join('|')",
  "new KeyframeEffect(null, [{ opacity: 0 }, { opacity: 0.2 }, { opacity: 0.4 }, { opacity: 1 }]).getKeyframes().map(sorted).join('|')",
  "new KeyframeEffect(null, [{ opacity: 0 }, { opacity: 0.2, offset: 0.1 }, { opacity: 0.4 }, { opacity: 0.6 }, { opacity: 1 }]).getKeyframes().map(sorted).join('|')",
  "new KeyframeEffect(null, [{ opacity: 0, easing: 'ease-in' }, { opacity: 1, composite: 'add' }]).getKeyframes().map(sorted).join('|')",
  "new KeyframeEffect(null, { opacity: [0, 1], easing: ['ease-in', 'ease-out'], offset: [0, 0.8] }).getKeyframes().map(sorted).join('|')",
  "new KeyframeEffect(null, [{ opacity: 1 }]).getKeyframes().map(sorted).join('|')",
  "[tryName(() => new KeyframeEffect(null, [{ opacity: 0, offset: 0.8 }, { opacity: 1, offset: 0.2 }])), tryName(() => new KeyframeEffect(null, [{ opacity: 0, offset: 2 }])), tryName(() => new KeyframeEffect(null, 7)), tryName(() => new KeyframeEffect(null, [1]))].join()",
  "(() => { const e = new KeyframeEffect(null, { opacity: [0, 1] }); e.setKeyframes([{ left: '0px' }, { left: '5px' }, { left: '9px' }]); return e.getKeyframes().map(sorted).join('|'); })()",
  "(() => { const e = new KeyframeEffect($('box'), { opacity: [0, 1] }, { duration: 300, composite: 'add', pseudoElement: '::before' }); const c = new KeyframeEffect(e); return [c !== e, c.target === $('box'), c.composite, c.pseudoElement, sorted(c.getTiming()), c.getKeyframes().length].join('|'); })()",
  "(() => { const e = new KeyframeEffect($('box'), null); const r = [e.composite, e.pseudoElement]; e.composite = 'accumulate'; e.target = null; e.pseudoElement = '::after'; return r.concat(e.composite, e.target, e.pseudoElement).join(); })()",
  // Playing, pausing, finishing, cancelling.
  "(() => { const a = fresh(); a.pause(); const r = state(a); done(a); return r; })()",
  "(() => { const a = fresh(); a.finish(); const r = state(a) + '|' + a.overallProgress; done(a); return r; })()",
  "(() => { const a = fresh(); a.cancel(); return state(a) + '|' + a.overallProgress; })()",
  "(() => { const a = fresh(); a.finish(); a.play(); const r = state(a); done(a); return r; })()",
  "(() => { const a = fresh(); a.currentTime = 400; const r = state(a) + '|' + a.overallProgress; done(a); return r; })()",
  "(() => { const a = fresh(); a.pause(); a.currentTime = 400; const r = state(a); a.play(); const s = state(a); done(a); return r + '|' + s; })()",
  "(() => { const a = fresh(); a.currentTime = 5000; const r = state(a); done(a); return r; })()",
  "(() => { const a = fresh(); a.currentTime = -100; const r = state(a); done(a); return r; })()",
  "(() => { const a = fresh(); a.startTime = document.timeline.currentTime - 250; const r = [a.playState, a.pending, Math.round(a.currentTime / 50)].join(); done(a); return r; })()",
  "(() => { const a = fresh(); a.startTime = null; const r = state(a); done(a); return r; })()",
  "(() => { const a = fresh(); a.reverse(); const r = state(a); done(a); return r; })()",
  "(() => { const a = fresh(); a.finish(); a.reverse(); const r = state(a); done(a); return r; })()",
  "(() => { const a = fresh(); a.playbackRate = 2; a.finish(); const r = state(a); done(a); return r; })()",
  "(() => { const a = fresh(); a.playbackRate = -1; a.finish(); const r = state(a); done(a); return r; })()",
  "(() => { const a = fresh(); a.pause(); a.updatePlaybackRate(3); const r = state(a); done(a); return r; })()",
  "(() => { const a = fresh(); a.finish(); a.updatePlaybackRate(0.5); const r = state(a); done(a); return r; })()",
  "(() => { const a = fresh(); a.playbackRate = 0; const r = tryName(() => a.finish()); done(a); return r; })()",
  "(() => { const a = fresh({ opacity: [0, 1] }, { duration: 100, iterations: Infinity }); const r = [tryName(() => a.finish()), tryName(() => a.reverse()), state(a)].join('|'); done(a); return r; })()",
  "(() => { const a = new Animation(new KeyframeEffect(null, null, 100), null); return [tryName(() => a.reverse()), tryName(() => a.play()), state(a)].join('|'); })()",
  "(() => { const a = new Animation(new KeyframeEffect(null, null, 100)); a.finish(); return state(a); })()",
  "(() => { const a = new Animation(new KeyframeEffect(null, null, 100)); a.pause(); return state(a); })()",
  "(() => { const a = new Animation(new KeyframeEffect(null, null, 100)); a.currentTime = 30; const r = state(a); a.cancel(); return r; })()",
  "(() => { const a = fresh(); const r = tryName(() => { a.currentTime = null; }); done(a); return r; })()",
  "(() => { const a = new Animation(); a.currentTime = null; return state(a); })()",
  "(() => { const a = fresh(); const [p, f] = [a.ready, a.finished]; a.pause(); const r = [a.ready === p, a.finished === f]; a.finish(); r.push(a.finished === f); a.play(); r.push(a.finished === f); done(a); return r.join(); })()",
  "(() => { const a = fresh(); const e = new KeyframeEffect(null, null, 50); a.effect = e; const r = [a.effect === e, state(a)]; a.effect = null; r.push(a.effect, state(a)); done(a); return r.join('|'); })()",
  "(() => { const e = new KeyframeEffect(null, null, 50); const a = new Animation(e), b = new Animation(); b.effect = e; return [a.effect, b.effect === e].join(); })()",
  "(() => { const a = fresh(); a.persist(); const r = [a.replaceState, a.rangeStart, a.rangeEnd, typeof a.commitStyles].join(); done(a); return r; })()",
  "(() => { const a = fresh(); let n = 0; a.onfinish = () => n++; const r = [typeof a.onfinish, a.oncancel]; a.onfinish = 5; r.push(a.onfinish); done(a); return r.join(); })()",
  "(() => { const e = new AnimationPlaybackEvent('finish', { currentTime: 12, timelineTime: 40 }); const d = new AnimationPlaybackEvent('cancel'); return [e.type, e.currentTime, e.timelineTime, d.currentTime, d.timelineTime, e.bubbles].join(); })()",
  "(() => { const t = new DocumentTimeline({ originTime: 500 }); return [typeof t.currentTime, Math.round((document.timeline.currentTime - t.currentTime) / 100)].join(); })()",
];
