# How Quoll works

Quoll is a small Windows browser, built as a learning project. Pages run on
Chromium through Microsoft WebView2. Everything around the engine (tabs, address
bar, ad blocking, memory management) is ours, written in Rust.

- Use plain language. Say what was and was not tested.
- `../CONTRIBUTING.md` says how changes get in. The comparison with Brave is in the README.

## Still to check on a real PC

- Two KeePassXC databases open at once.
- Tabs falling asleep while the window is minimised.
- Typing after Alt+Tab, since 0.16.

## Commands

    cargo run                 # debug build
    cargo test                # all tests
    cargo clippy              # lint, keep it clean
    cargo fmt
    cargo build --release     # target\release\quoll.exe

## Layout

| File | Job |
|---|---|
| `src/main.rs` | One window: tabs, events. Everything goes through `App::handle`. |
| `src/browser.rs` | All windows, and events that are not about one of them |
| `src/ui.html` | Toolbar and start page |
| `src/blocker.rs` | Which requests to stop and which boxes to hide |
| `src/lists.rs` | Downloads and saves the filter lists |
| `src/extra_rules.txt` | Our own filter rules |
| `src/scriptlets.js` | Functions that filter rules can run inside a page |
| `src/shields.rs` | Ad blocking state shared by tabs, per-site switch |
| `installer/` | A separate small program that installs and removes Quoll |
| `build.rs`, `assets/` | Puts the icon in `quoll.exe` |
| `src/keepassxc.rs` | Asks KeePassXC for logins |
| `src/store.rs` | Tabs, bookmarks and settings, in SQLite |
| `src/hide_names.js` | Lists a page's class and id names |
| `src/address.rs` | Address or search? |
| `src/shortcuts.rs` | Key combinations, no Windows code |
| `src/platform/windows.rs` | Direct WebView2 calls |
| `src/platform/linux.rs` | Only for testing on Linux |
| `tools/benchmark.mjs` | Memory and load times against Brave |
| `tools/hidden.ps1` | Runs a test on a hidden desktop, so its windows do not show |

Design rules:

- Web view callbacks only post a `UserEvent`. The work happens in `App::handle`,
  on one thread. Creating a web view inside a WebView2 callback can deadlock.
  The one exception is `hook_blocker`, which must answer on the spot.
- Each window is an `App`, and `Browser` owns them. What they share is in `Common`
  (store, shields) and `Shared`. Settings and bookmarks are copies: after a change,
  `tell_others` makes the other windows read them again.
- Events go through a `Sender`. Each tab has its own, and `move_to` points it at
  another window. Give a tab's callbacks `tab.sender`, never the window's, or
  they stop working when the tab moves.
- An `App` must have a tab before it handles anything. After `App::new` or
  `take_tab`, give it one or close it in the same step.
- `refresh()` only marks the toolbar as out of date. `draw()` runs once per turn
  of the event loop.
- The toolbar sends `UiCommand` JSON. Rust replies with the whole state, and
  `render()` in `ui.html` draws it.
- `Tab.view` is `None` for blank tabs and for restored tabs not opened yet. A blank
  tab gets a hidden `ready_view` shortly after it opens, so the engine is already
  running when an address is typed. That saves about 80 ms.
- Never make a web view inside `MainEventsCleared`. It handles other window
  messages while it waits, and tao crashes if its timer goes off then. Send a
  `UserEvent` and make it there, as `PrepareTab` does.
- Set `control_flow` only in `MainEventsCleared`. Setting it on every event lost
  the timer, so an idle Quoll was late putting tabs to sleep.
- `TOOLBAR_HEIGHT` in `main.rs` must match the CSS heights in `ui.html`.
- `webview2-com` and `windows` must stay on the versions that `wry` uses.

## Security rules: do not undo these

- Keep SmartScreen on. wry disables it by default. `ENGINE_ARGS` in
  `platform/windows.rs` replaces wry's arguments to prevent that.
- Only the toolbar gets an IPC handler. Pages never do.
- The toolbar never loads a website, and shows page titles with `textContent`.
- `javascript:`, `file:` and `data:` text in the address bar becomes a search.
- Pages cannot flood new tabs (`PAGE_TAB_INTERVAL`).
- No built-in password manager, sync or extensions before 1.0. Quoll never
  stores passwords. Filling a login from KeePassXC (0.4) is the one exception.

## Decisions already made

- **WebView2 is the only engine.** Forking Brave, rewriting Chromium in Rust and
  a second lite engine (Blitz) were all considered and dropped.
- The aim is not to beat Brave or Chrome at everything. It is good memory
  behaviour with many tabs, simplicity, and honest published measurements.

## Roadmap

| Version | Adds | Done when |
|---|---|---|
| 0.2 | Ad blocking | Ads are gone on 10 test sites and nothing breaks |
| 0.2.1 | Advanced ad blocking: hide empty ad boxes. Stretch goal: YouTube ads | Empty ad boxes are gone on the 10 test sites and nothing breaks |
| 0.3 | Tab sleeping, memory display, benchmark script | Fair numbers against Brave |
| 0.4 | Bookmarks, settings, restore tabs on start (SQLite), KeePassXC login filling | Usable for everyday reading |
| 1.0 | Installer, README, published results | Someone else can install it and repeat the tests |

### 0.2 and 0.2.1: how ad blocking works

- `lists.rs` downloads seven lists (EasyList, EasyPrivacy, three from uBlock Origin
  and two for cookie notices) to `platform::data_dir()/Filters` on a background
  thread and refreshes them weekly. `rules.dat` is the compiled
  copy: it loads in about 20 ms, against about 370 ms for the text. Do not put
  the lists in the repository (GPL-3.0-or-later or CC BY-SA).
- `extra_rules.txt` holds our own rules, for boxes EasyList misses. Editing it is
  enough: `lists.rs` notices the change and rebuilds `rules.dat`.
- `blocker.rs` wraps the `adblock` crate. `shields.rs` adds the per-site switch.
- `hook_blocker` in `platform/windows.rs` answers blocked requests with a 403.
- `hide_names.js` lists a page's class and id names, and Rust sends back only the
  hiding rules that match. The page never gets an IPC handler.

- `scriptlets.js` has our own versions of the functions that `##+js(...)` rules name.
  Rules pick a function and its text arguments, and cannot bring in code. Rules
  that need a function we lack are skipped. We leave out the ones that click
  "accept" on cookie notices, because that would agree to tracking for the user.

Found by testing, so do not undo:

- Page scripts go in with the developer tools call
  `Page.addScriptToEvaluateOnNewDocument`, after `Page.enable`. WebView2's own
  `AddScriptToExecuteOnDocumentCreated` is confirmed only after the page starts,
  which misses the first visit. Holding the page's request until it is confirmed
  hangs the page.

- Use ONE request filter with `CONTEXT_ALL`. With one filter per kind, requests
  inside iframes from other sites were not reported.
- Add the hooks before loading the page (`build_page` calls `load_url` last), as
  Microsoft's documentation asks.
- Switching blocking on or off needs `hard_reload`. A normal reload reuses
  scripts from memory without asking us.
- EasyList turns general hiding rules off on `localhost`. Test hiding on a name
  like `news.localhost`.

Measured on one Windows 11 PC, 29 December 2026, release build:

- One `should_block` call takes about 4 microseconds in a tight loop. Our whole
  callback takes about 35 in the running app.
- 1,000 tiny local images took about 2.4 s with the hook and 1.7 s without, so
  WebView2 handing requests over costs roughly 0.6 ms each. Almost none of that
  is our code. This test sends everything at once, so it is not a page load time.

Left to do:

- Hiding only covers the main page, not the inside of iframes.
- Requests inside an iframe are checked against the main page's address.
- The Linux versions of the new functions have not been compiled.
- YouTube ads are blocked by the lists' own rules plus two in `extra_rules.txt`,
  through the functions in `scriptlets.js`. YouTube keeps changing, so fixes keep
  breaking. Check both ways of opening a video: by address, and by clicking on from
  another one, because they load the ads differently.
- With an ad blocked, YouTube often waits up to 15 seconds. Brave gets this too.

### 0.3: sleeping tabs

A tab hidden for five minutes (`SLEEP_AFTER`)
is paused with WebView2's `TrySuspend`, unless it is loading or playing audio.
Form text and scroll position survived in a test. Showing the tab wakes it.

Measured 29 December 2026 with six news and weather sites, three runs each, with
the delay cut to 12 seconds. Memory is the total for all WebView2 processes:

| | Private working set | Committed |
|---|---|---|
| Awake | 1,102 to 1,138 MB | 1,859 to 1,906 MB |
| Five asleep, one still busy (2 runs) | 773 and 879 MB | 1,903 and 1,939 MB |
| All six asleep (1 run) | 439 MB | 1,562 MB |

Working set is memory in RAM. Committed fell much less, so part of the gain is
Windows moving memory out of RAM, not pages giving it up. Setting the engine's
low-memory hint as well made no clear difference, so it was left out.

A page asleep for 30 minutes (`LET_GO_AFTER`) is closed, and opened again when the
user returns, with its scroll position, session data and Back history. Rules:

- Never let go of a page the user has clicked or typed in, or one that answered a
  submitted form. If unsure, keep it. `touched.js` notes this.
- Do not use `navigator.userActivation` for that. It is already true on pages
  nobody has touched.
- Our own page scripts run in an isolated world (`OUR_WORLD`), so pages cannot see
  them. Session data is put back once only: twice could undo a sign-out.

Downloads carry on when their tab sleeps or is let go. A tab with a live call stays
awake (`check_call`), but calls inside frames are not noticed. Web chat was not checked.

### 0.3 notes

- Compare two ways to sleep a tab: WebView2's `TrySuspend`, and dropping the web
  view and reloading the page on return. Dropping saves more memory but loses
  form text and scroll position. Do not sleep tabs that are playing audio.
- When driving Brave for a test, start it with
  `--disable-features=CalculateNativeWinOcclusion`. Without it, Brave treats a
  window behind others as covered and its background tabs stay "visible", which
  made an earlier set of numbers wrong. Do not trust `document.hidden` there
  either: read the `visibility-state` performance entries.
- Benchmark: the same 10 pages in each browser with Brave's Shields on. Add up
  the memory of every process, including WebView2's. Run it five times, report
  the median, and publish the tests Quoll loses too.

### 0.4 notes: KeePassXC

- Connect to the KeePassXC app through its browser protocol. Do not copy its
  code: it is GPL, so Quoll would have to be released under the GPL too.
- Fill a login only when the user clicks, never on page load.
- Match the site address exactly, so a fake site cannot get a password.
- Pages still get no IPC handler. Rust asks KeePassXC, not the page.
- KeePassXC does the matching, from the exact site we send it. It may also offer an
  entry saved for `example.com` on `login.example.com`. We cannot see which address
  an entry is for, so we cannot check that ourselves.
- `fill.js` checks the site again just before filling, only fills the main page,
  and leaves sign-up forms alone. Only `https` and this PC (`login_site`).
- Passwords never go to the toolbar, a log or the disk.
- Open KeePassXC's pipe with `platform::open_pipe`, or a fake KeePassXC could act as
  the user.

### 0.9 notes: history, private tabs, tracking codes

- Remove tracking codes by answering the page's own request with a redirect
  (`hook_blocker`). Do not cancel and reopen it: the engine would treat a link on a
  bad site like a typed address, and send cookies marked `SameSite=Strict`.
- A private tab must never reach the history, the saved tabs or the closed tabs, and
  is never let go. Pages it opens in a new tab are private too.
- The list under the address bar is the toolbar's own web view made taller and put
  on top (`bring_to_front`). `SUGGESTION_HEIGHT` must match the CSS in `ui.html`.
- The engine already tries `https` first, and falls back to `http`.
- First content (when a page first shows something): Brave is still sooner on CNN and
  Flickr. By how much changes a lot from test to test (CNN 75 to 400 ms, Flickr level
  to 350 ms). Our own Rust code takes under 2 ms there, so look elsewhere. The very
  first page after installing is slower, while the engine compiles its drawing code.
- Checked again with 0.10: on the first visit after starting, Quoll is level with
  Brave or a little ahead on both (CNN 0.65 against 0.67 s, Flickr 1.13 against
  1.20 s, 8 starts each). Loading CNN again in a running browser, Brave is ahead
  (0.40 against 0.53 s, 12 to 15 loads). Our request hook costs about 10 ms a page.
- 0.9 against 0.8, nine loads each: CNN done in 2.7 against 3.0 s, Daily Mail 9.5
  against 9.9 s. That is within the normal spread, so no real change. Memory is the
  same too.

### 0.10 notes: downloads, permissions, zoom, simpler logins

- `hook_site` answers the engine on the spot, from `Shared`. A program download waits
  on a deferral in `Shared::downloads`. Closing the tab must answer it with "no".
- The Download button starts disabled for 0.8 s, so a page cannot steal a click.
- The engine drops the zoom on each new page, so we set it at `ContentLoading`. Then
  it reports the normal size once although our zoom is in use. That report is ignored.
- Notifications are refused with `SetSavesInProfile(false)`, so the setting can change.
- KeePassXC's own two questions cannot be skipped, only explained (`login_step`).
  While it is locked we ask again with `triggerUnlock` off, so its window comes up once.

### 0.10.1 notes: pop-up windows

- `hook_windows` keeps the engine waiting and sends `PopupWanted`. Only `main` can
  make windows, so it calls `App::open_popups`, which gives the engine our web view.
- `SetNewWindow` swaps the page inside. After it, requests from iframes are not
  reported until the filter is removed and added again (`watch_requests`).
- A pop-up has its own number like a tab, but questions about downloads use its
  opener's number, so they show in the main window.
- Without a window of ours, pop-ups had no blocking and no download question.

### 0.11 notes: the opening page

- It is part of the toolbar's web view, so it costs no extra process and opens in
  about 30 ms. The picture is plain SVG in `ui.html`. Do not animate it.
- `draw_sites` sends the sites only when a blank tab comes to the front.
- Icons come from the engine as new PNG pictures, never the site's own file, and go
  into `quoll.db`. `TIDY_ICONS` drops an icon with the last visit to its site.
- The toolbar may show `data:` pictures for this. It still cannot reach the network.
- Without an icon the engine gives a globe. An empty `FaviconUri` tells.

### 0.12 notes: tab icons and sound

- `draw_icons` runs before each toolbar update and sends an icon only when it changes,
  apart from the rest of the state, because icons are big.
- A private tab never uses a saved icon: that would show the site was visited before.
- Muting belongs to the tab, so `open` sets it again on a new web view.
- To test sound, leave out `--mute-audio`: with it the engine reports no sound. Use a
  very quiet tone.

- The opening page's search box is a real field, sharing its code with the address
  bar (0.12.1). As a button that led to the address bar it looked broken.

### 0.13 notes: menu, links from other apps

- Over a page, `set_shape` cuts the toolbar's web view to the bar plus the menu, so the
  page shows beside it. `ui.html` measures the menu and sends its place.
- Only one Quoll runs per data folder. A second start sends its link with `WM_COPYDATA`
  to the window made by `Listener`, then ends. Any program can send that message, so
  the text is only used if `is_web_url` accepts it. Links never open in a private tab.
- The installer only offers Quoll as a browser. Windows makes the user choose.
- Quoll does not read other browsers' bookmarks: the owner did not want it.

### 0.14 notes: colours

- `set_look` sets the engine's colour scheme per profile, so call it for private pages
  too. `ui.html` follows it through `light-dark()`: no `prefers-color-scheme` there.
- Each colour is one hue in `ui.html`. Text must keep a contrast of 4.5 on every
  background, in light and dark. The lowest is 4.6.
- `start_html` puts the colours in before the toolbar loads, so they do not flash.

### 0.15 notes: windows and pinned tabs

- Moving a tab moves its web view with `reparent`, so the page is not loaded again.
- Only the active window may take the keyboard focus (`take_focus`, `is_active`), and
  an old `Focused` event is ignored. Without that, two windows kept taking it from
  each other and Quoll hung for 6 seconds. tao's `is_focused` will not do: it says
  no while a web view has the keyboard.
- Windows closed within `CLOSED_TOGETHER` of the last one come back with it.
- Pinned tabs are saved even when last time's tabs are not.

### 0.15.1 notes: sharp icons

- `GetFavicon` only gives an icon 16 pixels wide, so `sharp_icon` looks for a bigger
  one. The engine loads the file (`Network.loadNetworkResource`, without cookies) and
  the page's own process redraws it. The toolbar never gets a site's own file.
- It runs when the icon changes and again when the page has loaded, because the page
  may not have listed all its icons the first time.
- The engine's own small icon is only asked for if the page has nothing better, and it
  never replaces a sharp one of the same page. Pages of one site can differ.

### 0.15.2 notes: review and credits

- `hook_crash`: if the toolbar's process crashes, its page is loaded again and the tabs
  go on. If the whole engine crashes, Quoll saves the tabs and starts again, but not
  within 20 seconds of its start, or it could go on forever.
- `src/updates.rs` asks GitHub for the newest release once a day and only tells the
  user. It shows the version from the numbers alone, never text from the answer.
- Public installers are built by `.github/workflows/release.yml`, never on someone's own
  PC: Rust puts the builder's folder names, and so their user name, in the program.
- To release: raise both versions, build once so both `Cargo.lock` files follow, merge,
  then push a tag such as `v1.0.0`. Check the draft release before publishing it.
- Run `python tools/licences.py` after changing a dependency, or the installer hands
  out an old `LICENCES.txt`.

### 0.15.3 notes: sharp at every screen size

- `sharpen` in `ui.html` makes the toolbar's lines a whole number of pixels wide and
  moves each drawing onto whole pixels. Without it, they are fuzzy at 125% and 150%.
- Quoll's own icon has a picture for every usual size, and `set_icons` picks the exact
  ones. `tools/icon.ps1` draws it.
- An SVG icon is only drawn if the page has no big picture, because a strict page may
  refuse it and tell its owner.

### 0.16 notes: downloads and closing, pop-up videos, Alt+Tab

- `Shared::running` knows the downloads that closing Quoll would cut off. They go on
  when their tab closes, but then the engine stops reporting on them, so
  `follow_download` looks at whether the file is still in use.
- `ask_to_quit` shows the question in the toolbar. Closing the window a second time
  always closes, in case the toolbar is broken.
- `hook_focus` keeps `ui_has_focus` right after a mouse click.

## Known gaps

- Closing the last private tab stops its downloads without asking.
- A page that was let go has no forward history when it comes back.
- Calls inside frames are not noticed, so such a tab may fall asleep.
- The Linux code has not been compiled for a long time.
