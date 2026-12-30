# Quoll

A small Windows browser. Pages run on Chromium through Microsoft's WebView2.
Everything around them (tabs, address bar, shortcuts) is Rust and one HTML file.

![The opening page, with a drawing of a quoll](docs/opening-page.png)

- **Ad and tracker blocking** is built in, and can be turned off for one site.
- **Sleeping tabs** give memory back, and the toolbar shows how much Quoll is using.
- **Private tabs, pinned tabs, several windows, history and bookmarks**, all kept on
  this PC. There is no account and no sync.
- **Logins from KeePassXC**, filled in when you click. Quoll never saves a password.
- **Six colours**, light and dark.

| Reading a page | Dark | Settings |
|---|---|---|
| ![The article about quolls on Wikipedia](docs/browsing.png) | ![The opening page in dark colours](docs/opening-page-dark.png) | ![The settings page](docs/settings.png) |

The article is from [Wikipedia](https://en.wikipedia.org/wiki/Quoll), CC BY-SA 4.0.

## Download

Get `quoll-setup.exe` from the [newest release](https://github.com/Mysteryman4k/quoll/releases/latest)
and open it. It needs no administrator rights. Quoll has only been tested on Windows 11.

The installer is not signed, because a certificate costs money every year. Windows may
say "Windows protected your PC". **More info**, then **Run anyway**, goes on. GitHub builds
the installer from the code here, and the release shows its SHA-256 so you can check it.

## Build it yourself

1. Install Rust from https://rustup.rs. When it offers to install the Visual
   Studio C++ Build Tools, accept.
2. Open a terminal in this folder and run:

       cargo run

   The first build downloads and compiles the libraries, so it takes a while.
3. For the fast version, run `cargo build --release`. The program is
   `target\release\quoll.exe`.

Run the tests with `cargo test`.

## Helping out

Changes are welcome. `CONTRIBUTING.md` says how to send one, and lists the few rules
that keep Quoll safe.

## Shortcuts

| Keys | Action |
|---|---|
| Ctrl+T / Ctrl+W | New tab / close tab |
| Ctrl+Shift+T | Reopen the last closed tab |
| Ctrl+D | Bookmark the page, or remove it |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+1 to 8, Ctrl+9 | Jump to a tab / last tab |
| Ctrl+L or Alt+D | Address bar |
| Ctrl+H | History |
| Ctrl+Shift+N | New private tab |
| Ctrl+N | New window |
| Alt+Left / Alt+Right | Back / forward |
| F5 or Ctrl+R | Reload |
| Ctrl+F, Ctrl+P, F12 | Find, print, developer tools (built into WebView2) |

## Where things are

| File | Job |
|---|---|
| `src/main.rs` | One window: its tabs and events. Start reading at `App::handle`. |
| `src/browser.rs` | All the windows, and moving tabs between them |
| `src/ui.html` | The toolbar and the opening page |
| `src/address.rs` | Address or search? |
| `src/shortcuts.rs` | Which keys do what |
| `src/updates.rs` | Looks for a new version |
| `src/blocker.rs` | Which requests to stop and which boxes to hide |
| `src/lists.rs` | Downloads the filter lists |
| `src/extra_rules.txt` | Quoll's own filter rules |
| `src/scriptlets.js` | Functions that filter rules can run inside a page |
| `src/shields.rs` | The per-site switch |
| `src/downloads.rs` | Decides which downloads to ask about first |
| `src/keepassxc.rs` | Asks KeePassXC for logins |
| `src/store.rs` | Saves tabs, bookmarks and settings |
| `src/platform/windows.rs` | Code that talks to WebView2 directly |
| `src/platform/linux.rs` | Lets the app run on Linux for testing |
| `tools/benchmark.mjs` | Compares memory and load times with Brave |

## Security choices

- Microsoft SmartScreen stays on. The wry library turns it off by default.
- Web pages cannot send commands to the toolbar.
- Other apps can only hand Quoll `http` and `https` links. It ignores everything else.
- `javascript:` and `file:` text in the address bar is searched, never run.
- A page can open at most one new tab every 0.4 seconds, and pop-up windows only
  after a click, at most five at a time.

Quoll is young and has not had an outside security review. For banking, a mainstream
browser is the safer choice.

## Known limits

- Some empty ad boxes remain.
- YouTube video ads are blocked, but YouTube then often holds the video back for up
  to 15 seconds. Brave had the same wait on the same videos. YouTube changes often,
  so ads may come back. To see ads instead, turn off blocking for YouTube.
- Closing Quoll stops downloads. It asks first.
- Pop-up windows with a set size, such as "Sign in with...", open as small separate
  windows. They have the same blocking and warnings, and no address bar: the title
  starts with the name of the site.

## Ad blocking

Quoll uses Brave's `adblock` engine with EasyList, EasyPrivacy, uBlock Origin's
lists, and two lists that hide cookie notices. They are downloaded when Quoll
first starts, then refreshed about once a week. The lists belong to their authors,
under their own licences, and are not part of this repository.

The shield in the address bar shows how many requests were blocked on the page.
Click it to turn blocking off or on for that site.

To check the lists and timings (this needs the internet):

    cargo test real_lists -- --ignored --nocapture

## Sleeping tabs

A tab you have not looked at for five minutes is paused to save memory, unless
it is playing audio. It comes back as you left it when you click it. After 30
minutes asleep, a page you have not clicked or typed in is closed to save more
memory. It opens again at the same place. The settings
page changes the wait or turns it off. The toolbar shows the memory Quoll is using.

## Compared with Brave

Quoll 0.10.1, measured on one Windows 11 PC on 30 December 2026, with factory settings
in both browsers. Middle value of three runs each. Both open the same ten sites.

| Memory | Quoll | Brave | Lower |
|---|---|---|---|
| One empty tab | 110 MB | 136 MB | Quoll, by 19% |
| Ten sites awake | 1,902 MB | 1,822 MB | Brave, by 4% |
| Nine just fell asleep | 596 MB | 360 MB | **Brave, by 40%** |
| Nine asleep for 30 minutes | 320 MB | 360 MB | Quoll, by 11% |

- Brave closes a page as soon as it sleeps, and loads it again later. Quoll keeps
  it as you left it, and closes it only after 30 minutes.
- The last row is Quoll's best case. Quoll never closes a page you have clicked or
  typed in, so tabs like that keep using memory. None were clicked in this test.
- Quoll sleeps tabs after 5 minutes. Brave's version is off until you turn it on,
  so with nothing changed Brave stays near its awake figure. This test put its
  tabs to sleep by hand.

Seconds from entering the address, one page at a time. Middle value of seven loads:

| | First content: Quoll | Brave | Finished: Quoll | Brave |
|---|---|---|---|---|
| Wikipedia | 1.24 | 1.20 | 1.9 | 1.8 |
| Flickr | 0.95 | 0.86 | 1.9 | 1.8 |
| CNN | 0.50 | **0.31** | 2.2 | 2.4 |
| Daily Mail | 3.76 | 3.52 | 5.1 | 5.4 |
| BBC | 0.18 | 0.17 | **1.2** | 2.2 |

Only the two in bold are clear wins. The others move around more between loads than
the browsers differ, although Brave's first content is a little sooner on all five.

To repeat this, with Brave and Node 22 installed:

    node tools/benchmark.mjs --quoll target/release/quoll.exe --runs 3
    node tools/benchmark.mjs --quoll target/release/quoll.exe --runs 7 --test speed

Every number is in `tools/results-0.10.1-memory.json` and `tools/results-0.10.1-speed.json`.

## Next

A Linux package.

## Privacy

- **Private tabs** (Ctrl+Shift+N) have their own cookies. When the last one closes,
  its pages and logins are gone. Files you download and bookmarks you add are kept.
- **Suggestions** in the address bar come only from your open tabs, bookmarks and
  the last 90 days of history, all on this PC. Nothing is sent as you type. You can
  clear the history, or turn it off, in the settings.
- **Tracking codes** such as `fbclid` and `gclid` are removed from links.
- **Global Privacy Control** asks sites not to sell or share your data. Some places
  have laws that make sites obey it. Elsewhere they can ignore it.

The last two are off on sites where you turn blocking off.

- **Downloads that can change your PC**, such as `.exe` and `.bat` files, wait for
  your answer. SmartScreen stays on as well. Programs inside a `.zip` are not noticed.
- **New versions:** once a day Quoll asks GitHub if there is one, and shows it in the
  menu. It sends nothing about you, but GitHub sees your internet address as any site
  does. Nothing installs by itself, and the settings can turn it off.
- **Notifications:** sites cannot ask to send them, unless you allow it in the settings.
- **What sites may do:** the settings list each site you let use your camera,
  microphone or location, and let you take that back.
- **The opening page** shows the eight sites you open most, from the history on this
  PC. Remove one there, or turn them off in the settings. Private tabs never show them.
- **Pinned tabs:** right-click a tab to pin it. It stays small at the left and always
  comes back, even if the other tabs are set not to.
- **Windows:** Ctrl+N opens another window. Drag a tab away from the others to give it
  its own, or drop it on another window's tabs. The page keeps running as it moves.
  All windows come back next time, unless you closed one well before the last.
- **Colours:** the settings offer light, dark or the same as Windows, six colours, and
  a choice of picture on the opening page. Websites follow light or dark too.
- **The menu** at the right of the toolbar has history, zoom, find, print and settings.
- **Default browser:** after installing, use the button in the settings. Windows then
  asks you to choose Quoll for HTTP and HTTPS.
- **Icons** of sites you visit are kept with the history, and cleared with it.
- **Zoom** is remembered for each site. Clearing the history clears it too.

## Making the Windows installer

```
cargo build --release
cargo build --release --manifest-path installer/Cargo.toml
```

This makes `installer/target/release/quoll-setup.exe`, with Quoll packed inside. It
installs for one user, needs no administrator rights, and can be removed from Windows
Settings. Run it again to update. It is not signed, so SmartScreen may warn about it.

## Credits

Quoll is built with open source work by many people. `LICENCES.txt` names all of it and
is installed next to Quoll. `python tools/licences.py` writes it again after a change.

The ad blocking uses [adblock](https://github.com/brave/adblock-rust) by Brave, without
changes, under the Mozilla Public License 2.0.

## Logins from KeePassXC

Click the key in the address bar to fill in a login. In KeePassXC, first turn on
browser integration in its settings. The first time, KeePassXC asks for a name for the
connection, such as Quoll, and if Quoll may use the login. Tick Remember there. Quoll
opens KeePassXC if it is closed, and carries on by itself once you unlock it.
Quoll never fills in a login by itself, only does it on `https` pages, and never
saves a password. Tested with KeePassXC 2.8.0, and mostly against a stand-in.

## About this project

Quoll is a personal project by a computer science student. The aim was a simple, fast
browser that is careful with memory, and a way to learn what a browser does around its
engine: tabs, memory, ad blocking and security.

I set the goals and made the design choices. The code was written with the help of AI
(Claude). Brave and Chromium were the main inspiration.

The engine is Microsoft's WebView2, which Windows keeps up to date by itself. So pages
get Chromium's security fixes even between Quoll releases.
