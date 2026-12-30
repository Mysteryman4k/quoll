// Notes whether the user has clicked or typed in this page. Runs beside the
// page, in a world of its own, so the page can neither see nor change it.
var quollTouched = false;
(() => {
  const note = event => { if (event.isTrusted) quollTouched = true; };
  for (const kind of ['pointerdown', 'keydown', 'input', 'drop', 'paste'])
    addEventListener(kind, note, { capture: true, passive: true });
  // A click inside a frame is not reported here, but it takes the focus.
  addEventListener('blur', () => setTimeout(() => {
    if (/^(iframe|frame|object|embed)$/i.test(document.activeElement?.tagName)) quollTouched = true;
  }), true);
})();
