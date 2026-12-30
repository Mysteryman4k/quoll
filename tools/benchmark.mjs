// Compares the memory and page load times of Quoll and Brave.
//
//   node tools/benchmark.mjs --quoll target/release/quoll.exe --runs 5
//   node tools/benchmark.mjs --quoll target/release/quoll.exe --runs 7 --test speed
//
// The first measures memory with ten sites open. The second only loads pages, one
// at a time and always in front, so tabs do not slow each other down.
//
// Needs Windows and Node 22 or newer. Add --only brave or --only quoll to run
// one of them, and --out results.json to keep every number.
//
// How it is kept fair:
//   * Both browsers use throwaway profiles with the settings they ship with. Your
//     own Brave is never touched, and only processes started here are measured
//     or closed.
//   * Both get the same sites, order, timing, window size and scrolling, with
//     sound off. Tabs are opened the same way in both.
//   * Every process a browser starts is counted, found by its parent process.
//   * Filter lists are downloaded beforehand, so both block ads from the start.
//   * The browsers take turns going first.
//   * Each run is measured twice: with every tab awake, and with every tab except
//     the one in front asleep. Quoll does the second by itself after 5 minutes.
//     Brave can too, but its Memory Saver is off when installed and waits at
//     least 2 hours. So here Quoll's wait is shortened, and Brave is told to
//     sleep its tabs through its own brave://discards page.
//   * After 30 minutes asleep, Quoll closes a page too, unless the user has
//     clicked or typed in it. Nothing here is clicked, so this is its best case.
//   * The two kinds of sleep differ. Brave throws the page away and loads it
//     again when you return. Quoll pauses it and keeps it in memory. This
//     script does not measure how long coming back takes.

import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const SITES = [
  ['YouTube', 'https://www.youtube.com/watch?v=aqz-KE-bpKQ'],
  ['Google Maps', 'https://www.google.com/maps/@51.5072,-0.1276,14z'],
  ['Photopea', 'https://www.photopea.com/'],
  ['Twitch', 'https://www.twitch.tv/directory'],
  ['Pinterest', 'https://www.pinterest.com/ideas/', 'scroll'],
  ['Daily Mail', 'https://www.dailymail.co.uk/home/index.html', 'scroll'],
  ['CNN', 'https://edition.cnn.com/', 'scroll'],
  ['Spotify', 'https://open.spotify.com/'],
  ['Flickr', 'https://www.flickr.com/explore', 'scroll'],
  ['Excalidraw', 'https://excalidraw.com/'],
];
// For --test speed. The browser starts again for each round, so every page is new to it.
const PAGES = {
  Wikipedia: 'https://en.wikipedia.org/wiki/Quoll',
  Flickr: 'https://www.flickr.com/explore',
  CNN: 'https://edition.cnn.com/',
  'Daily Mail': 'https://www.dailymail.com/home/index.html',
  BBC: 'https://www.bbc.com/',
};
const TYPING = 1000;      // ms between opening a tab and going to the page
const BEFORE_TYPING = 500; // ms between opening a tab and going to the site
const EACH_SITE = 4000;   // ms in front before the next site opens
const SETTLE = 30000;     // ms of quiet before measuring, awake and asleep
const SLEEP_AFTER = 100;  // seconds: late enough to measure Quoll awake first
const LET_GO_AFTER = 110; // seconds asleep: late enough to measure paused tabs first
const PORT = 9555;
// Brave swaps some ad scripts for harmless copies, so use one it just blocks.
const AD = 'https://static.criteo.net/js/ld/publishertag.js';

const option = (name, fallback) => {
  const i = process.argv.indexOf('--' + name);
  return i < 0 ? fallback : process.argv[i + 1];
};
const RUNS = Number(option('runs', 5));
const QUOLL = path.resolve(option('quoll', 'target/release/quoll.exe'));
const BRAVE = option('brave', [process.env.LOCALAPPDATA, process.env.ProgramFiles]
  .map(d => path.join(d, 'BraveSoftware/Brave-Browser/Application/brave.exe')).find(fs.existsSync));
const ONLY = option('only', 'brave,quoll').split(',');
const OUT = option('out', '');
const SPEED = option('test', 'memory') === 'speed';
const WORK = fs.mkdtempSync(path.join(os.tmpdir(), 'quoll-benchmark-'));

const sleep = ms => new Promise(done => setTimeout(done, ms));
const powershell = script => execFileSync('powershell', ['-NoProfile', '-Command', script],
  { encoding: 'utf8', maxBuffer: 1e8 }).trim();

// ---- talking to the browsers ---------------------------------------------

const targets = async () => (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).filter(t => t.type === 'page');

async function connect(url) {
  const socket = new WebSocket(url);
  await new Promise((ok, fail) => { socket.onopen = ok; socket.onerror = () => fail(new Error('no connection')); });
  let last = 0;
  const waiting = new Map();
  socket.onmessage = m => { const d = JSON.parse(m.data); waiting.get(d.id)?.(d); waiting.delete(d.id); };
  const call = (method, params = {}) => new Promise((ok, fail) => {
    const id = ++last;
    const timer = setTimeout(() => fail(new Error('timed out: ' + method)), 8000);
    waiting.set(id, d => { clearTimeout(timer); d.error ? fail(new Error(d.error.message)) : ok(d.result); });
    socket.send(JSON.stringify({ id, method, params }));
  });
  const js = async expression => (await call('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true })).result.value;
  return { call, js, close: () => socket.close() };
}

async function inPage(address, expression) {
  // Compare the site's name only, because sites move people around, such as from
  // dailymail.co.uk to dailymail.com or from www.pinterest.com to au.pinterest.com.
  const parts = url => { try { return new URL(url).hostname.split('.'); } catch { return []; } };
  const site = parts(address).find(part => !['www', 'edition', 'open'].includes(part));
  const target = (await targets()).find(t => parts(t.url).includes(site));
  if (!target) return null;
  const page = await connect(target.webSocketDebuggerUrl);
  try { return await page.js(expression); } finally { page.close(); }
}

/** For brave://discards: sleeps every tab but one, and counts those asleep. */
const discardAllBut = address => `(async () => {
  const table = document.querySelector('discards-main').shadowRoot.querySelector('discards-tab').shadowRoot;
  const rows = () => [...table.querySelectorAll('tbody tr')].filter(row => !/chrome:\\/\\/|brave:\\/\\//.test(row.textContent) && !row.textContent.includes('${new URL(address).hostname}'));
  for (const row of rows()) [...row.querySelectorAll('[is=action-link]')].find(link => link.textContent.includes('Urgent Discard'))?.click();
  await new Promise(done => setTimeout(done, 4000));
  return rows().filter(row => /discarded/i.test(row.textContent.replace(/Discard(able| Count)/g, ''))).length;
})()`;

async function start(kind, profile) {
  const shared = [`--remote-debugging-port=${PORT}`, '--mute-audio'];
  let child;
  if (kind === 'brave') {
    // Without the last switch, Brave treats its window as covered when another
    // window is in front, and then stops hiding its background tabs.
    child = spawn(BRAVE, [`--user-data-dir=${profile}`, ...shared, '--no-first-run', '--no-default-browser-check',
      '--window-size=1200,800', '--disable-features=CalculateNativeWinOcclusion', 'about:blank'], { stdio: 'ignore' });
  } else {
    child = spawn(QUOLL, [], { stdio: 'ignore', env: { ...process.env, LOCALAPPDATA: profile,
      QUOLL_SLEEP_AFTER: String(SLEEP_AFTER), QUOLL_LET_GO_AFTER: String(LET_GO_AFTER),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: shared.join(' ') } });
  }
  for (let i = 0; ; i++) {
    try { if ((await targets()).length) break; } catch { /* not up yet */ }
    if (i > 80) throw new Error(kind + ' did not start');
    await sleep(250);
  }
  const browser = { kind, pid: child.pid, opened: 0 };
  if (kind === 'brave') {
    const { webSocketDebuggerUrl } = await (await fetch(`http://127.0.0.1:${PORT}/json/version`)).json();
    const control = await connect(webSocketDebuggerUrl);
    let front = (await targets())[0].id;
    browser.open = async (url, typing = BEFORE_TYPING) => {
      if (browser.opened++) front = (await control.call('Target.createTarget', { url: 'about:blank' })).targetId;
      await sleep(typing);
      const tab = await connect((await targets()).find(t => t.id === front).webSocketDebuggerUrl);
      const at = Date.now();
      await tab.call('Page.navigate', { url });
      tab.close();
      return at;
    };
    browser.putToSleep = async () => {
      const { targetId } = await control.call('Target.createTarget', { url: 'chrome://discards/discards', background: true });
      await sleep(2000);
      const page = await connect((await targets()).find(t => t.id === targetId).webSocketDebuggerUrl);
      const count = await page.js(discardAllBut(SITES.at(-1)[1]));
      page.close();
      await control.call('Target.closeTarget', { targetId });
      return count;
    };
  } else {
    let toolbar;
    for (let i = 0; !toolbar && i < 40; i++) {
      for (const t of await targets()) {
        const page = await connect(t.webSocketDebuggerUrl);
        if (await page.js('typeof window.render') === 'function') { toolbar = page; break; }
        page.close();
      }
      await sleep(250);
    }
    browser.open = async (url, typing = BEFORE_TYPING) => {
      if (browser.opened++) await toolbar.js("send('new_tab')");
      await sleep(typing);
      const at = Date.now();
      await toolbar.js(`send('navigate', { input: ${JSON.stringify(url)} })`);
      return at;
    };
    browser.asleep = () => toolbar.js('state.tabs.filter(t => t.asleep).length');
    // Quoll does it by itself, once the last tab has waited long enough.
    browser.putToSleep = async () => {
      for (let i = 0; i < 120 && await browser.asleep() < SITES.length - 1; i++) await sleep(1000);
      return browser.asleep();
    };
  }
  return browser;
}

async function stop(browser) {
  try { execFileSync('taskkill', ['/PID', String(browser.pid), '/T', '/F'], { stdio: 'ignore' }); } catch { /* already gone */ }
  await sleep(2500);
}

// ---- measuring -----------------------------------------------------------

/** Adds up a process and everything it started. */
function measure(root) {
  return JSON.parse(powershell(`
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, CreationDate, KernelModeTime, UserModeTime
    $kids = $all | Group-Object ParentProcessId -AsHashTable
    $mine = @{}; $todo = @($all | Where-Object ProcessId -eq ${root})
    while ($todo) { $next = @(); foreach ($p in $todo) { $mine[[int]$p.ProcessId] = $p
      foreach ($k in $kids[$p.ProcessId]) { if (-not $mine.ContainsKey([int]$k.ProcessId) -and $k.CreationDate -ge $p.CreationDate) { $next += $k } } }; $todo = $next }
    $m = Get-CimInstance Win32_PerfRawData_PerfProc_Process | Where-Object { $mine.ContainsKey([int]$_.IDProcess) }
    $cpu = 0; foreach ($p in $mine.Values) { $cpu += ($p.KernelModeTime + $p.UserModeTime) / 1e7 }
    @{ processes = $mine.Count; ram = ($m | Measure-Object WorkingSetPrivate -Sum).Sum / 1MB
       committed = ($m | Measure-Object PrivateBytes -Sum).Sum / 1MB; cpu = $cpu; at = (Get-Date).Ticks / 1e7 } | ConvertTo-Json -Compress`));
}

const LOAD = `(() => { const n = performance.getEntriesByType('navigation')[0];
  const paint = performance.getEntriesByName('first-contentful-paint')[0];
  return { start: performance.timeOrigin, seen: paint ? paint.startTime : null, load: n && n.loadEventEnd > 0 ? n.loadEventEnd : null, title: document.title.slice(0, 50), text: document.body ? document.body.innerText.length : 0, hidden: performance.getEntriesByType('visibility-state').at(-1)?.name === 'hidden' }; })()`;

/** Memory now, and processor use over the next 8 seconds. */
async function sample(pid) {
  const first = measure(pid);
  await sleep(8000);
  const second = measure(pid);
  const middle = key => (first[key] + second[key]) / 2;
  return { ram: middle('ram'), committed: middle('committed'), processes: second.processes,
    cpu: 100 * (second.cpu - first.cpu) / (second.at - first.at) };
}

async function run(kind, template) {
  const profile = path.join(WORK, 'run');
  fs.rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
  fs.cpSync(template, profile, { recursive: true });
  const browser = await start(kind, profile);
  try {
    await sleep(6000);
    const empty = await sample(browser.pid);
    const opened = {};
    for (const [name, url, scroll] of SITES) {
      opened[name] = await browser.open(url);
      await sleep(scroll ? EACH_SITE - 1000 : EACH_SITE);
      if (scroll) {
        await inPage(url, "(async () => { for (let i = 0; i < 4; i++) { scrollBy(0, 1500); await new Promise(r => setTimeout(r, 250)); } })()").catch(() => {});
      }
    }
    await sleep(SETTLE);
    const awake = await sample(browser.pid);
    if (kind === 'quoll' && await browser.asleep()) throw new Error('some tabs were already asleep');
    const pages = {};
    for (const [name, url] of SITES) {
      const page = pages[name] = await inPage(url, LOAD).catch(e => ({ load: null, title: e.message }));
      // Count from the moment the address was entered, not from when the engine began.
      if (page?.load) for (const key of ['seen', 'load']) if (page[key] !== null) page[key] += page.start - opened[name];
    }
    const showing = Object.values(pages).filter(p => p && p.hidden === false).length;
    // Either of these would make the comparison unfair, so the run does not count.
    if (showing !== 1) throw new Error(`${showing} tabs were visible, not 1`);
    const sleeping = await browser.putToSleep();
    if (sleeping !== SITES.length - 1) throw new Error(`only ${sleeping} tabs went to sleep`);
    await sleep(SETTLE);
    const asleep = await sample(browser.pid);
    // Quoll closes pages that have been asleep for long, as Brave does at once.
    let closed = asleep;
    if (kind === 'quoll') {
      const open = async () => (await targets()).filter(t => t.url.startsWith('http')).length;
      if (await open() !== SITES.length) throw new Error('some pages closed too early');
      for (let i = 0; i < 180 && await open() > 1; i++) await sleep(1000);
      if (await open() !== 1) throw new Error(`${await open()} pages were still open`);
      await sleep(SETTLE);
      closed = await sample(browser.pid);
    }
    return { kind, empty, awake, asleep, closed, sleeping, showing, pages };
  } finally { await stop(browser); }
}

/** Loads each page in a new tab, and waits for one before starting the next. */
async function loadPages(kind, template) {
  const profile = path.join(WORK, 'run');
  fs.rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
  fs.cpSync(template, profile, { recursive: true });
  const browser = await start(kind, profile);
  try {
    await sleep(3000);
    browser.opened = 1; // so the first page gets a new tab too
    const pages = {};
    for (const [name, url] of Object.entries(PAGES)) {
      const at = await browser.open(url, TYPING);
      // A tab may show the new address while the page before it is still there.
      const isDone = page => page?.load && page.seen !== null && page.start > at - 50;
      let page = null;
      for (let i = 0; i < 100 && !isDone(page); i++) {
        await sleep(300);
        page = await inPage(url, LOAD).catch(() => null);
      }
      // Count from the moment the address was entered, not from when the engine began.
      pages[name] = isDone(page) ? { seen: page.seen + page.start - at, load: page.load + page.start - at } : null;
      await sleep(700);
    }
    return { kind, pages };
  } finally { await stop(browser); }
}

/** Opens a browser once so it can fetch its filter lists, and checks it blocks. */
async function prepare(kind) {
  const profile = path.join(WORK, 'template-' + kind);
  fs.mkdirSync(profile, { recursive: true });
  const browser = await start(kind, profile);
  let blocking = false;
  await browser.open('https://example.com/');
  for (let i = 0; i < 30 && !blocking; i++) {
    await sleep(3000);
    blocking = await inPage('https://example.com/', `new Promise(done => {
      const script = document.createElement('script');
      script.src = '${AD}?' + Math.random();
      script.onload = () => done(false);
      script.onerror = () => done(true);
      document.head.append(script);
    })`).catch(() => false);
  }
  await sleep(5000);
  await stop(browser);
  console.log(`${kind}: ad blocking ${blocking ? 'is working' : 'DID NOT START, so this comparison is not fair'}`);
  return profile;
}

// ---- results -------------------------------------------------------------

const sorted = list => [...list].sort((a, b) => a - b);
const median = list => { const s = sorted(list), m = s.length >> 1; return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2; };
const mean = list => list.reduce((a, b) => a + b, 0) / list.length;
const show = (list, digits = 0) => list.length
  ? `${median(list).toFixed(digits)} (mean ${mean(list).toFixed(digits)}, ${sorted(list)[0].toFixed(digits)} to ${sorted(list).at(-1).toFixed(digits)})` : 'none';

const results = [];
try {
  const kinds = ONLY.filter(kind => kind !== 'brave' || BRAVE);
  const templates = {};
  if (kinds.includes('brave')) templates.brave = await prepare('brave');
  if (kinds.includes('quoll')) templates.quoll = await prepare('quoll');
  for (let i = 0; i < RUNS; i++) {
    // Start with a different browser each round.
    for (const kind of kinds.map((_, k) => kinds[(k + i) % kinds.length])) {
      const result = await (SPEED ? loadPages : run)(kind, templates[kind]).catch(e => ({ kind, error: e.message }));
      results.push({ round: i + 1, ...result });
      console.log(`round ${i + 1} ${kind.padEnd(5)}`, result.error ?? (SPEED ? Object.entries(result.pages).map(([name, page]) => `${name} ${page ? (page.load / 1000).toFixed(1) + ' s' : 'did not finish'}`).join(', ') : ['empty', 'awake', 'asleep', 'closed'].map(when => `${when} ${result[when].ram.toFixed(0)} MB, ${result[when].cpu.toFixed(1)}% CPU`).join(' | ') + ` | ${result.sleeping} of ${SITES.length - 1} asleep, ${result.showing} say they are showing`));
      if (OUT) fs.writeFileSync(OUT, JSON.stringify(results, null, 1));
    }
  }
  const good = kind => results.filter(r => r.kind === kind && !r.error);
  console.log('\nMedian (mean, lowest to highest)');
  if (!SPEED) for (const [title, when] of [['One empty tab', 'empty'], ['All sites open, every tab awake', 'awake'], ['All sites open, background tabs asleep', 'asleep']]) {
    console.log('\n' + title);
    for (const [label, key, digits] of [['RAM, MB', 'ram'], ['Committed, MB', 'committed'], ['Processes', 'processes'], ['CPU, % of one core', 'cpu', 1]]) {
      for (const kind of kinds) console.log('  ' + label.padEnd(20), kind.padEnd(6), show(good(kind).map(r => r[when][key]), digits));
    }
  }
  console.log('\nPage load, seconds from entering the address');
  for (const name of SPEED ? Object.keys(PAGES) : SITES.map(site => site[0])) for (const [label, key] of [['first content', 'seen'], ['finished', 'load']]) for (const kind of kinds) {
    const times = good(kind).map(r => r.pages[name]).filter(page => page?.load && page[key] !== null).map(page => page[key] / 1000);
    console.log('  ' + name.padEnd(12), label.padEnd(14), kind.padEnd(6), show(times, 2), `[${times.length} runs]`);
  }
} finally {
  fs.rmSync(WORK, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
}
process.exit();
