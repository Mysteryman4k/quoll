(({ origin, x, y, session }) => {
  if (window !== top || location.origin !== origin) return;
  try { for (const [name, value] of session) sessionStorage.setItem(name, value); } catch {}
  if (!x && !y) return;
  // The page grows as it loads, so keep trying until it is tall enough. Stop as
  // soon as the user scrolls.
  const end = performance.now() + 8000;
  let stop = false;
  for (const kind of ['wheel', 'keydown', 'pointerdown', 'touchstart'])
    addEventListener(kind, () => { stop = true; }, { capture: true, once: true, passive: true });
  const step = () => {
    if (stop || performance.now() > end) return;
    scrollTo({ left: x, top: y, behavior: 'instant' });
    if (Math.abs(scrollY - y) < 2 && document.readyState === 'complete') return;
    setTimeout(step, 100);
  };
  addEventListener('DOMContentLoaded', step);
})
