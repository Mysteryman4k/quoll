(({ origin, login, password }) => {
  // The page may have changed while KeePassXC was asking the user.
  if (window !== top || location.origin !== origin) return 'moved';
  const usable = el => !el.disabled && !el.readOnly && el.getClientRects().length > 0
    && getComputedStyle(el).visibility !== 'hidden';
  const inputs = [...document.querySelectorAll('input')].filter(usable);
  const secret = inputs.find(el => el.type === 'password' && el.autocomplete !== 'new-password');
  const names = inputs.filter(el => ['text', 'email', 'tel'].includes(el.type)
    && !/search|one-time-code/i.test(`${el.autocomplete} ${el.name} ${el.id} ${el.getAttribute('role')}`));
  const before = secret && names.filter(el => el.form === secret.form
    && el.compareDocumentPosition(secret) & Node.DOCUMENT_POSITION_FOLLOWING).at(-1);
  // Some sites ask for the name first and the password on the next page.
  const looksRight = el => /user|email|login|account/i.test(`${el.autocomplete} ${el.name} ${el.id} ${el.type}`);
  // A page with only a new password box is for signing up, so leave it alone.
  const signUp = !secret && inputs.some(el => el.type === 'password');
  const name = secret ? before : signUp ? null : names.find(looksRight);
  const put = (el, text) => {
    el.focus();
    el.value = text;
    for (const kind of ['input', 'change']) el.dispatchEvent(new Event(kind, { bubbles: true }));
  };
  // touched.js only counts what the user does, and this page must now be kept.
  if (secret || name) quollTouched = true;
  if (name && login) put(name, login);
  if (secret) put(secret, password);
  return secret || name ? 'filled' : 'nothing';
})
