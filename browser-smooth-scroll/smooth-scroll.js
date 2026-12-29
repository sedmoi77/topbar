(() => {
  "use strict";
  if (window.top !== window) return;

  const STEP = 1.0;
  const EASE = 0.19;
  const MAX_FRAME = 48;
  const states = new WeakMap();
  let frame = 0;

  function canScroll(el, dx, dy) {
    if (!(el instanceof Element)) return false;
    const style = getComputedStyle(el);
    const overflowY = style.overflowY;
    const overflowX = style.overflowX;
    const vertical = dy !== 0 && /(auto|scroll|overlay)/.test(overflowY) &&
      el.scrollHeight > el.clientHeight + 1 &&
      (dy < 0 ? el.scrollTop > 0 : el.scrollTop + el.clientHeight < el.scrollHeight - 1);
    const horizontal = dx !== 0 && /(auto|scroll|overlay)/.test(overflowX) &&
      el.scrollWidth > el.clientWidth + 1 &&
      (dx < 0 ? el.scrollLeft > 0 : el.scrollLeft + el.clientWidth < el.scrollWidth - 1);
    return vertical || horizontal;
  }

  function scrollTarget(event) {
    for (const node of event.composedPath()) {
      if (node instanceof Element && canScroll(node, event.deltaX, event.deltaY)) return node;
    }
    return document.scrollingElement || document.documentElement;
  }

  function animate(target, dx, dy) {
    let state = states.get(target);
    if (!state) {
      state = { x: 0, y: 0, raf: 0 };
      states.set(target, state);
    }
    state.x += dx;
    state.y += dy;
    if (state.raf) return;

    const tick = () => {
      const x = state.x;
      const y = state.y;
      const moveX = Math.abs(x) < 0.5 ? x : x * EASE;
      const moveY = Math.abs(y) < 0.5 ? y : y * EASE;
      state.x -= moveX;
      state.y -= moveY;

      if (target === document.scrollingElement || target === document.documentElement || target === document.body) {
        window.scrollBy(moveX, moveY);
      } else {
        target.scrollBy(moveX, moveY);
      }

      if (Math.abs(state.x) < 0.5 && Math.abs(state.y) < 0.5) {
        if (state.x || state.y) {
          if (target === document.scrollingElement || target === document.documentElement || target === document.body) window.scrollBy(state.x, state.y);
          else target.scrollBy(state.x, state.y);
        }
        state.x = 0;
        state.y = 0;
        state.raf = 0;
      } else {
        state.raf = requestAnimationFrame(tick);
      }
    };
    state.raf = requestAnimationFrame(tick);
  }

  document.addEventListener("wheel", event => {
    if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.deltaMode === 2) return;
    if (event.target instanceof Element && event.target.closest("input, textarea, select, [contenteditable=''], [contenteditable='true']")) return;
    const target = scrollTarget(event);
    if (!target || (event.deltaX === 0 && event.deltaY === 0)) return;

    const scale = event.deltaMode === 1 ? 16 : 1;
    const dx = event.deltaX * scale * STEP;
    const dy = event.deltaY * scale * STEP;
    if (!dx && !dy) return;

    event.preventDefault();
    animate(target, dx, dy);
  }, { capture: true, passive: false });
})();
