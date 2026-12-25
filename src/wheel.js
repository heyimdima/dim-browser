// Tells Dim what a mouse wheel does where the pointer is, so that `glide.rs`
// knows when to keep its hands off. Runs in every frame, out of sight of the
// page, and never holds a scroll up: all listeners are passive.
(() => {
  const port = webkit.messageHandlers.wheel, top = window === window.top;
  const WHOLE = 1, ACROSS = 2, DOWN = 4, TURNED = 8, FRESH = 16, ROOM = 32;
  // What came of the last wheel event over an element: did the page take it?
  const taken = new WeakMap();
  let sent, mouse = false, last = -1e3, timer, was = false;

  const tell = n => {
    sent = n % TURNED;
    // The answer is whether a wheel is in use at all. Only then is it worth
    // looking ahead, at what the pointer moves over.
    port.postMessage(n).then(yes => {
      if (!yes || mouse) return;
      mouse = true;
      addEventListener('mouseover', over, { capture: true, passive: true });
    }, () => {});
  };

  const slides = (how, full, seen) => full > seen + 1 && how !== 'hidden' && how !== 'clip';

  // How far something that scrolls along `ways` can still go as the wheel turns.
  const room = (e, s, ways, dx, dy) => {
    const down = Math.abs(dy) >= Math.abs(dx);
    if (!(ways & (down ? DOWN : ACROSS))) return 0;
    if (down) return dy < 0 ? e.scrollTop : e.scrollHeight - e.clientHeight - e.scrollTop;
    const far = e.scrollWidth - e.clientWidth, at = s.direction === 'rtl' ? far + e.scrollLeft : e.scrollLeft;
    return dx < 0 ? at : far - at;
  };

  const look = (path, wheel) => {
    const html = document.documentElement, body = document.body, root = document.scrollingElement || html;
    if (!html) return ACROSS | DOWN;
    let n = 0, whole, left = 0;
    // The first with room to go is what moves, and all that should: once it
    // is at its end the rest of the notch would move what is round it.
    const goes = (e, s, ways) => { if (wheel && !left) left = Math.max(0, Math.ceil(room(e, s, ways, wheel.deltaX, wheel.deltaY))); };
    const page = getComputedStyle(html), apart = page.overflowY !== 'visible';
    for (const e of path) {
      if (e.nodeType !== 1) continue;
      whole ??= taken.get(e);
      // A frame speaks for itself, a plug-in cannot: that would be a PDF.
      if (/^(iframe|frame|embed|object)$/i.test(e.tagName)) n |= ACROSS | DOWN;
      // The body's overflow is the window's, unless both have one.
      if (e === html || (e === body && !apart)) continue;
      const y = e.scrollHeight > e.clientHeight + 1, x = e.scrollWidth > e.clientWidth + 1;
      if (!x && !y) continue;
      const s = getComputedStyle(e);
      let ways = 0;
      if (y && s.overflowY !== 'visible' && slides(s.overflowY, e.scrollHeight, e.clientHeight)) ways |= DOWN;
      if (x && s.overflowX !== 'visible' && slides(s.overflowX, e.scrollWidth, e.clientWidth)) ways |= ACROSS;
      if (!ways) continue;
      n |= ways;
      // WebKit pulls these to their stops itself, notch by notch.
      if (s.scrollSnapType !== 'none') n |= WHOLE;
      goes(e, s, ways);
    }
    const s = apart || !body ? page : getComputedStyle(body);
    if (slides(s.overflowY, root.scrollHeight, root.clientHeight)) n |= DOWN;
    if (slides(s.overflowX, root.scrollWidth, root.clientWidth)) n |= ACROSS;
    if (page.scrollSnapType !== 'none') n |= WHOLE;
    // What a frame does not use goes to the page round it.
    if (!top) n ? goes(root, page, n) : n = ACROSS | DOWN;
    return (whole ? n | WHOLE : n) + left * ROOM;
  };

  const over = e => {
    // Back from another frame, which has spoken since.
    if (!e.relatedTarget || /^i?frame$/i.test(e.relatedTarget.tagName)) sent = undefined;
    const path = e.composedPath();
    clearTimeout(timer);
    timer = setTimeout(() => {
      const n = look(path);
      if (n !== sent) tell(n);
    }, 30);
  };

  addEventListener('wheel', e => {
    // (Dim's own events have no useful timeStamp.)
    const now = performance.now(), fresh = now - last > 150;
    last = now;
    // Of a trackpad's stream only the first is looked at. ⌃ and ⌘ mean
    // something else to a page.
    if (!e.isTrusted || e.ctrlKey || e.metaKey || !(fresh || mouse)) return;
    const path = e.composedPath();
    setTimeout(() => {
      const took = e.defaultPrevented;
      if (!fresh && took === was) return;
      was = took;
      for (const p of path) if (p.nodeType === 1) taken.set(p, took);
      const n = look(path, fresh && e);
      if (fresh || n !== sent) tell(n + TURNED);
    });
  }, { capture: true, passive: true });

  if (top) tell(FRESH);

  // Once the user has done something here, closing the page may lose that.
  let touched = false;
  const touch = e => {
    // (Not the shortcut that closes it.)
    if (!e.isTrusted || e.metaKey || touched) return;
    touched = true;
    port.postMessage(-1).catch(() => {});
  };
  for (const kind of ['pointerdown', 'keydown', 'input']) addEventListener(kind, touch, { capture: true, passive: true });
  // Back again as it was left.
  addEventListener('pageshow', e => { if (e.persisted && touched) port.postMessage(-1).catch(() => {}); });
})();
