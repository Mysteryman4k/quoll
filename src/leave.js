(() => {
  // What it takes to bring this page back later. Runs in the same world as
  // touched.js. If that never ran here, the page is kept to be safe.
  let session = [];
  try { session = Object.entries(sessionStorage); } catch {}
  return JSON.stringify({
    touched: typeof quollTouched === 'undefined' || quollTouched,
    origin: location.origin, x: scrollX, y: scrollY, session,
  });
})()
