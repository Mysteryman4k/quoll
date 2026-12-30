// Small functions that filter rules can ask for by name, such as
// `example.com##+js(aopr, adsStart)`. They run before a page's own scripts.
//
// These are our own versions, written from the documented behaviour. Rules only
// choose a function and its text arguments. They cannot bring in code.
//
// `blocker.rs` splits this file at the lines starting with `///`, which give
// the name and the short name of the function below.

/// at-property.fn
// Finds a property such as `a.b.c`, waiting for `a` or `a.b` if a script has not
// made them yet, then calls act(owner, name).
function atProperty(owner, path, act) {
  const [name, ...rest] = path;
  if (!rest.length) return act(owner, name);
  let value = owner[name];
  if (value instanceof Object) return atProperty(value, rest, act);
  // Another rule may be waiting for the same object, so let it act as well.
  const other = Object.getOwnPropertyDescriptor(owner, name)?.set;
  Object.defineProperty(owner, name, {
    configurable: true,
    get: () => value,
    set(next) {
      value = next;
      other?.call(owner, next);
      if (next instanceof Object) atProperty(next, rest, act);
    },
  });
}

/// stopper.fn
// Returns a function that ends the calling script, without filling the console.
function stopper() {
  const token = Math.random().toString(36).slice(2);
  addEventListener('error', e => {
    if (String(e.message).includes(token)) {
      e.preventDefault();
      e.stopImmediatePropagation();
    }
  }, true);
  return () => { throw new ReferenceError(token); };
}

/// finder.fn
// Turns `text` or `/expression/` into a test. Empty matches everything.
function finder(pattern = '') {
  const parts = pattern.match(/^\/(.+)\/([a-z]*)$/);
  const expression = parts && new RegExp(parts[1], parts[2]);
  return text => expression ? expression.test(text) : text.includes(pattern);
}

/// cookies.fn
// Sets a cookie for the page's own site, unless it already has that value.
function putCookie(name, value, lasts = '', path = '/') {
  if (/[=;,\s]/.test(name) || /[;\s]/.test(value) || !/^\/?[\w/-]*$/.test(path)) return;
  if (document.cookie.split('; ').includes(name + '=' + value)) return;
  const seconds = { '1day': 86400, '1year': 31536000 }[lasts] ?? parseInt(lasts, 10);
  const age = seconds > 0 ? '; max-age=' + seconds : '';
  const secure = location.protocol === 'https:' ? '; secure' : '';
  document.cookie = name + '=' + value + '; path=' + (path || '/') + age + secure;
}

/// abort-on-property-read aopr
function abortOnPropertyRead(path) {
  const stop = stopper();
  atProperty(window, path.split('.'), (owner, name) =>
    Object.defineProperty(owner, name, { get: stop, set() {} }));
}

/// abort-on-property-write aopw
function abortOnPropertyWrite(path) {
  const stop = stopper();
  atProperty(window, path.split('.'), (owner, name) => {
    const value = owner[name];
    Object.defineProperty(owner, name, { get: () => value, set: stop });
  });
}

/// abort-current-script acs
// Ends only the inline scripts whose text matches.
function abortCurrentScript(path, text, source) {
  const stop = stopper(), textFits = finder(text), sourceFits = finder(source);
  const check = () => {
    const script = document.currentScript;
    if (script && sourceFits(script.src) && textFits(script.textContent)) stop();
  };
  atProperty(window, path.split('.'), (owner, name) => {
    let found, holder = owner;
    while (holder && !(found = Object.getOwnPropertyDescriptor(holder, name))) holder = Object.getPrototypeOf(holder);
    let value = found && !found.get ? found.value : undefined;
    Object.defineProperty(owner, name, {
      configurable: true,
      get() { check(); return found?.get ? found.get.call(owner) : value; },
      set(next) { check(); if (found?.set) found.set.call(owner, next); else value = next; },
    });
  });
}

/// set-constant set
function setConstant(path, text) {
  const known = {
    undefined: undefined, null: null, true: true, false: false, "''": '', '': '',
    '[]': [], emptyArr: [], '{}': {}, emptyObj: {},
    noopFunc() {}, trueFunc: () => true, falseFunc: () => false,
    noopPromiseResolve: () => Promise.resolve(new Response()),
  };
  const number = /^-?\d+$/.test(text) && Math.abs(text) <= 32767;
  if (!number && !Object.hasOwn(known, text)) return;
  const value = number ? Number(text) : known[text];
  atProperty(window, path.split('.'), (owner, name) => {
    const now = owner[name];
    if (now != null && value != null && typeof now !== typeof value) return;
    Object.defineProperty(owner, name, { get: () => value, set() {} });
  });
}

/// set-cookie
// Marks a cookie notice as answered. Only plain words and small numbers, so a
// rule cannot plant an identifier.
function setCookie(name, value, path) {
  const words = 'accept accepted reject rejected allow allowed deny denied decline declined ' +
    'essential necessary required functional granted all true false yes no y n t f on off ok ack enable enabled ' +
    'disable disabled hide hidden close closed dismiss dismissed approved checked unchecked done';
  const plain = words.split(' ').includes(value.toLowerCase()) || /^\d{1,2}$/.test(value);
  if (plain) putCookie(name, value, '', path);
}

/// trusted-set-cookie
function trustedSetCookie(name, value, lasts, path) {
  const now = new Date();
  const known = { $now$: Date.now(), $currentDate$: now.toUTCString(), $currentISODate$: now.toISOString() };
  putCookie(name, String(known[value] ?? value), lasts, path);
}

/// remove-node-text rmnt
// Empties inline scripts (or other elements) whose text matches, before they
// run. `excludes` and `condition` in the extra arguments narrow the match.
function removeNodeText(tag, text, ...extra) {
  const textFits = finder(text), tagFits = finder(tag);
  const at = extra.indexOf('excludes'), spared = at < 0 ? () => false : finder(extra[at + 1]);
  const needs = extra.indexOf('condition'), alsoFits = finder(needs < 0 ? '' : extra[needs + 1]);
  const exact = !tag.startsWith('/');
  const check = node => {
    const name = node.nodeName.toLowerCase();
    if (exact ? name !== tag.toLowerCase() : !tagFits(name)) return;
    const now = node.textContent;
    if (now && textFits(now) && alsoFits(now) && !spared(now)) try { node.textContent = ''; } catch {}
  };
  const observer = new MutationObserver(changes => {
    for (const change of changes) for (const node of change.addedNodes) check(node);
  });
  observer.observe(document, { childList: true, subtree: true });
  if (!extra.includes('stay')) addEventListener('DOMContentLoaded', () => observer.disconnect());
}

/// wanted.fn
// Reads conditions such as `/player? method:POST` into a test of a request.
function wantedRequest(conditions = '') {
  const tests = conditions.split(/\s+/).filter(Boolean).map(part => {
    const [, about, pattern] = part.match(/^(url|method):(.*)$/) ?? [null, 'url', part];
    return [about, finder(pattern)];
  });
  return request => tests.every(([about, fits]) => fits(String(request[about] ?? '')));
}

/// replacer.fn
// Turns a pattern and its replacement into a function that changes text.
function replacer(pattern, replacement = '') {
  const bare = text => text.replace(/^(['"])(.*)\1$/s, (all, quote, inside) => quote === "'" ? inside : all);
  const from = bare(pattern), to = bare(replacement);
  if (from === '*') return () => to;
  const parts = from.match(/^\/(.+)\/([a-z]*)$/s);
  const search = parts ? new RegExp(parts[1], parts[2]) : from;
  return text => text.replace(search, to);
}

/// pruner.fn
// Removes properties, such as `a.b` or `list.[].ad`, from data. `list.[-].ad`
// removes the whole item that has it. Does nothing unless all `needles` exist.
function pruner(paths = '', needles = '') {
  const split = text => text.split(/\s+/).filter(Boolean).map(path => path.split('.'));
  const each = value => Array.isArray(value) ? [...value.keys()] : Object.keys(value);
  const walk = (value, [name, ...rest], remove) => {
    if (!(value instanceof Object)) return false;
    if (name === '[-]') {
      if (!Array.isArray(value)) return false;
      let found = false;
      for (let i = value.length - 1; i >= 0; i--) {
        if (!walk(value[i], rest, false)) continue;
        found = true;
        if (remove) value.splice(i, 1);
      }
      return found;
    }
    if (name === '[]' || name === '{}' || name === '*') {
      return each(value).map(key => walk(value[key], rest, remove)).includes(true);
    }
    if (!Object.hasOwn(value, name)) return false;
    if (rest.length) return walk(value[name], rest, remove);
    if (remove) delete value[name];
    return true;
  };
  const targets = split(paths), needed = split(needles);
  return data => {
    if (needed.every(path => walk(data, path, false))) for (const path of targets) walk(data, path, true);
    return data;
  };
}

/// wrap.fn
// Puts our function around a built-in one. A Proxy still looks like the original.
function wrap(owner, name, apply) {
  if (typeof owner?.[name] === 'function') owner[name] = new Proxy(owner[name], { apply });
}

/// change-fetch.fn
// Changes the text of the answers to matching fetch() calls.
function changeFetch(conditions, change) {
  const wanted = wantedRequest(conditions);
  wrap(window, 'fetch', (target, self, args) => {
    const answer = Reflect.apply(target, self, args);
    const [what, options] = args, asked = what instanceof Request ? what : { url: String(what) };
    if (!wanted({ url: asked.url, method: options?.method ?? asked.method ?? 'GET' })) return answer;
    return answer.then(async response => {
      try {
        const before = await response.clone().text(), after = change(before);
        if (after === before) return response;
        const { status, statusText, headers, url, type } = response;
        const changed = new Response(after, { status, statusText, headers });
        Object.defineProperties(changed, { url: { value: url }, type: { value: type } });
        return changed;
      } catch { return response; }
    });
  });
}

/// change-xhr.fn
// Changes the text of the answers to matching XMLHttpRequests.
function changeXhr(conditions, change) {
  const wanted = wantedRequest(conditions), matching = new WeakSet(), done = new WeakMap();
  const type = XMLHttpRequest.prototype;
  wrap(type, 'open', (target, self, args) => {
    matching.delete(self); done.delete(self);
    if (wanted({ method: args[0], url: args[1] })) matching.add(self);
    return Reflect.apply(target, self, args);
  });
  for (const name of ['response', 'responseText']) {
    const { get } = Object.getOwnPropertyDescriptor(type, name);
    Object.defineProperty(type, name, {
      configurable: true, enumerable: true,
      get: new Proxy(get, { apply(target, self) {
        const before = Reflect.apply(target, self, []);
        if (!matching.has(self) || self.readyState !== 4) return before;
        const json = self.responseType === 'json' && before instanceof Object;
        if (typeof before !== 'string' && !json) return before;
        if (!done.has(self)) try {
          done.set(self, json ? JSON.parse(change(JSON.stringify(before))) : change(before));
        } catch { done.set(self, before); }
        return done.get(self);
      } }),
    });
  }
}

/// json-prune
function jsonPrune(paths, needles) {
  const prune = pruner(paths, needles);
  wrap(JSON, 'parse', (target, self, args) => prune(Reflect.apply(target, self, args)));
  wrap(Response.prototype, 'json', (target, self, args) => Reflect.apply(target, self, args).then(prune));
}

/// json-prune-fetch-response
function jsonPruneFetchResponse(paths, needles, ...extra) {
  const at = extra.indexOf('propsToMatch'), prune = pruner(paths, needles);
  changeFetch(at < 0 ? '' : extra[at + 1], text => {
    const before = JSON.stringify(JSON.parse(text)), after = JSON.stringify(prune(JSON.parse(text)));
    return after === before ? text : after;
  });
}

/// json-prune-xhr-response
function jsonPruneXhrResponse(paths, needles, ...extra) {
  const at = extra.indexOf('propsToMatch'), prune = pruner(paths, needles);
  changeXhr(at < 0 ? '' : extra[at + 1], text => JSON.stringify(prune(JSON.parse(text))));
}

/// trusted-replace-fetch-response trusted-rpfr
function trustedReplaceFetchResponse(pattern, replacement, conditions) {
  if (pattern) changeFetch(conditions, replacer(pattern, replacement));
}

/// trusted-replace-xhr-response
function trustedReplaceXhrResponse(pattern, replacement, conditions) {
  if (pattern) changeXhr(conditions, replacer(pattern, replacement));
}
