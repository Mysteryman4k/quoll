// Lists the class and id names a page uses, so Rust can pick the hiding rules
// that matter. It only reads. The page gets no way to send us anything.
(() => {
  const classes = new Set(), ids = new Set();
  for (const element of document.querySelectorAll('[class], [id]')) {
    for (const name of element.classList) classes.add(name);
    if (element.id) ids.add(String(element.id));
  }
  return [[...classes].slice(0, 20000), [...ids].slice(0, 20000)];
})()
