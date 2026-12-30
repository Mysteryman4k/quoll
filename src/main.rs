//! Quoll
//!
//! How it fits together:
//!   * `Browser` (`browser.rs`) has one `App` for each window.
//!   * A window holds several web views: one for our own toolbar (`ui.html`) and
//!     one for each tab that has a page open.
//!   * The toolbar sends small JSON commands to Rust (`UiCommand`).
//!   * Rust does the work, then sends the whole state back for drawing.
//!   * Every callback only posts a `UserEvent`. All real work happens in
//!     `App::handle`, on one thread, so there is no shared state to lock.

// Release builds should not open a console window next to the browser.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod address;
mod blocker;
mod browser;
mod downloads;
mod keepassxc;
mod lists;
mod platform;
mod shields;
mod shortcuts;
mod store;
mod updates;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use base64::prelude::*;
use blocker::Blocker;
use browser::Browser;
use keepassxc::{Login, Problem, Step};
use serde::{Deserialize, Serialize};
use shields::Shields;
use shortcuts::Shortcut;
use store::{Link, Look, SavedTab, SavedWindow, Settings, Store};
use tao::{
    dpi::{LogicalPosition, LogicalSize, PhysicalPosition},
    event::{Event, WindowEvent},
    event_loop::{
        ControlFlow, EventLoopBuilder, EventLoopClosed, EventLoopProxy, EventLoopWindowTarget,
    },
    window::{Fullscreen, Theme, Window, WindowBuilder, WindowId},
};
use wry::{PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

const UI_HTML: &str = include_str!("ui.html");
const HIDE_NAMES_JS: &str = include_str!("hide_names.js");
/// Height of the tab strip plus the address row. Must match ui.html.
const TOOLBAR_HEIGHT: f64 = 84.0;
/// Stops a page from flooding the browser with new tabs.
const PAGE_TAB_INTERVAL: Duration = Duration::from_millis(400);
/// Pop-up windows open at the same time. More are refused.
const MOST_POPUPS: usize = 5;

/// How often the memory display is brought up to date.
const MEASURE_EVERY: Duration = Duration::from_secs(5);
/// How long a tab stays asleep before its page may be let go completely.
const LET_GO_AFTER: Duration = Duration::from_secs(30 * 60);
/// The most a page may ask us to remember for when it comes back.
const LEAVE_LIMIT: usize = 2_000_000;
const LEAVE_JS: &str = include_str!("leave.js");
const RESTORE_JS: &str = include_str!("restore.js");
/// Lines in the list under the address bar, and their height in `ui.html`.
const SUGGESTIONS: usize = 6;
const SUGGESTION_HEIGHT: f64 = 36.0;
/// The questions about downloads, `.question` in `ui.html`.
const QUESTION_HEIGHT: f64 = 56.0;
/// Sites on the opening page.
const TOP_SITES: usize = 8;
/// The most lines on the history page. Older ones are found by searching.
const HISTORY_LINES: usize = 300;
const FILL_JS: &str = include_str!("fill.js");
/// KeePassXC may be waiting for the user, so a second click is ignored this long.
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(20);
/// A blank tab gets its web view ready after this long. Making one takes about
/// 0.15 seconds, so doing it early means the page starts at once on Enter. The
/// short wait lets the new tab appear first.
const PREPARE_AFTER: Duration = Duration::from_millis(100);
/// Changed tabs are saved after this long, so a busy page causes one save.
const SAVE_AFTER: Duration = Duration::from_secs(1);
/// How many earlier pages a tab remembers once its page has been let go.
const REMEMBER_BACK: usize = 50;
/// How many closed tabs Ctrl+Shift+T can bring back.
const REMEMBER_CLOSED: usize = 25;

pub type TabId = u32;

/// Which of our windows, counted from 1.
type WindowNumber = u32;

/// An event on its way to a window.
pub struct Message {
    to: Arc<AtomicU32>,
    event: UserEvent,
}

/// Sends events to one window. Every tab has its own, which goes with the tab when
/// it moves to another window, so the engine's callbacks need not know about that.
#[derive(Clone)]
pub struct Sender {
    proxy: EventLoopProxy<Message>,
    to: Arc<AtomicU32>,
}

impl Sender {
    fn new(proxy: EventLoopProxy<Message>, window: WindowNumber) -> Self {
        let to = Arc::new(AtomicU32::new(window));
        Self { proxy, to }
    }

    pub fn send_event(&self, event: UserEvent) -> Result<(), EventLoopClosed<Message>> {
        let to = self.to.clone();
        self.proxy.send_event(Message { to, event })
    }

    fn window(&self) -> WindowNumber {
        self.to.load(Ordering::Relaxed)
    }

    fn for_tab(&self) -> Self {
        Self::new(self.proxy.clone(), self.window())
    }

    fn move_to(&self, window: WindowNumber) {
        self.to.store(window, Ordering::Relaxed);
    }
}

/// Everything that can happen, from any web view.
#[derive(Debug)]
pub enum UserEvent {
    Ui(UiCommand),
    /// Quoll was started again, perhaps to open a link from another app.
    StartedAgain {
        link: Option<String>,
    },
    Shortcut(Shortcut),
    OpenFromPage {
        tab: TabId,
        url: String,
    },
    LoadStarted {
        tab: TabId,
        url: String,
    },
    LoadFinished {
        tab: TabId,
        url: String,
    },
    UrlChanged {
        tab: TabId,
        url: String,
    },
    TitleChanged {
        tab: TabId,
        title: String,
    },
    Fullscreen {
        tab: TabId,
        on: bool,
    },
    PageClosed {
        tab: TabId,
    },
    /// What a page needs to come back later, asked for before it sleeps.
    PageLeft {
        tab: TabId,
        state: String,
    },
    /// The pages behind this one in the tab's history, oldest first.
    PageHistory {
        tab: TabId,
        earlier: Vec<String>,
    },
    /// The user has zoomed. `None` is the normal size.
    Zoomed {
        tab: TabId,
        site: String,
        factor: Option<f64>,
    },
    /// A page is waiting for a pop-up window.
    PopupWanted,
    /// A download is waiting for the user, no longer is, or has ended.
    DownloadsChanged,
    /// The user went to a page, or to the toolbar if there is no `tab`.
    Focused {
        tab: Option<TabId>,
    },
    PermissionForgotten,
    /// Bookmarks or settings changed in one window, so the others must follow.
    SavedChanged,
    /// What sites may and may not do, for the settings.
    Permissions(Vec<Permission>),
    /// The page's icon, as a PNG picture.
    Icon {
        tab: TabId,
        page: String,
        png: Vec<u8>,
    },
    ToolbarCrashed,
    /// Every web view is gone, so Quoll has to start again.
    EngineCrashed,
    /// A page started or stopped playing sound, or was muted.
    Sound {
        tab: TabId,
        playing: bool,
    },
    /// A page opened without an error.
    Visited {
        tab: TabId,
    },
    /// Whether a page that is about to sleep is in a voice or video call.
    CallChecked {
        tab: TabId,
        in_call: bool,
    },
    /// How far KeePassXC is with a login.
    LoginStep {
        tab: TabId,
        step: Step,
    },
    /// KeePassXC has answered about the site showing in this tab.
    Logins {
        tab: TabId,
        site: String,
        answer: Result<Vec<Login>, Problem>,
    },
    /// Whether a login could be filled in: "filled", "nothing" or "moved".
    Filled {
        tab: TabId,
        result: String,
    },
    /// A tab has been asleep long enough to let its page go.
    LetGo {
        tab: TabId,
    },
    /// Time to make the web view for a blank tab in advance.
    PrepareTab,
    /// The filter rules have loaded, or a newer copy has arrived.
    RulesReady(Box<Blocker>),
    /// A newer Quoll can be downloaded.
    NewVersion(String),
    /// One request from this tab was blocked.
    Blocked {
        tab: TabId,
    },
    /// The engine has put this tab to sleep.
    Slept {
        tab: TabId,
    },
    /// The page's HTML is complete, though images may still be loading.
    PageParsed {
        tab: TabId,
    },
    /// The class and id names used on `page`, as JSON from `hide_names.js`.
    PageNames {
        tab: TabId,
        page: String,
        names: String,
    },
}

/// Messages the toolbar may send. Anything else is ignored.
#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum UiCommand {
    Ready,
    NewTab,
    CloseTab {
        id: TabId,
    },
    SelectTab {
        id: TabId,
    },
    Navigate {
        input: String,
    },
    Back,
    Forward,
    Reload,
    ToggleShields,
    ToggleBookmark,
    RemoveBookmark {
        url: String,
    },
    ShowSettings {
        open: bool,
    },
    SaveSettings {
        settings: Settings,
    },
    /// What has been typed in the address bar so far. Empty closes the list.
    Suggest {
        input: String,
    },
    NewPrivateTab,
    NewWindow,
    /// Closes every window. They all come back next time.
    Quit,
    /// Moves a tab to a window of its own, or to the one it was dropped on.
    MoveTabOut {
        id: TabId,
        /// Where it was dropped, in the toolbar's own measure.
        at: Option<(f64, f64)>,
    },
    PinTab {
        id: TabId,
        pinned: bool,
    },
    DuplicateTab {
        id: TabId,
    },
    CloseOtherTabs {
        id: TabId,
    },
    MoveTab {
        id: TabId,
        to: usize,
    },
    MuteTab {
        id: TabId,
        muted: bool,
    },
    ShowHistory {
        open: bool,
    },
    FindHistory {
        input: String,
    },
    RemoveVisit {
        url: String,
    },
    /// Forgets a site on the opening page.
    RemoveSite {
        site: String,
    },
    ClearHistory,
    ClearSiteData,
    /// Makes a site ask again. Counts from 0 in the list the toolbar was sent.
    ForgetPermission {
        index: usize,
    },
    AnswerDownload {
        id: u32,
        keep: bool,
    },
    /// The answers to `App::ask_to_quit`.
    KeepOpen,
    QuitAnyway,
    /// The key button: asks KeePassXC for this site's login.
    AskLogin,
    PickLogin {
        index: usize,
    },
    CloseLogins,
    FocusPage,
    /// Where the menu is, in the toolbar's own measure. `None` closes it.
    ShowMenu {
        place: Option<MenuPlace>,
    },
    /// 1 for bigger, -1 for smaller, 0 for the normal size.
    Zoom {
        step: i8,
    },
    FindInPage,
    Print,
    ReopenTab,
    MakeDefault,
    /// Opens the page where the new version can be downloaded.
    GetUpdate,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct MenuPlace {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

/// What the engine needs to know the moment it asks, and what else all windows
/// have in common.
#[derive(Default)]
pub struct Shared {
    /// Zoom by site. Sites at the normal size are not in it.
    pub zooms: RefCell<HashMap<String, f64>>,
    /// Whether sites may ask to send notifications.
    pub notifications: Cell<bool>,
    /// Whether to look for new versions, and the number of one that was found.
    updates: Arc<AtomicBool>,
    new_version: RefCell<Option<String>>,
    /// Downloads waiting for the user, oldest first.
    pub downloads: RefCell<Vec<Download>>,
    /// For each download under way: tells whether it still is.
    pub running: RefCell<Vec<Box<dyn Fn() -> bool>>>,
    /// Pop-up windows that pages are waiting for.
    pub popups: RefCell<Vec<PopupRequest>>,
    /// The number of the last tab or pop-up made.
    last_id: Cell<TabId>,
    /// Every open tab, in any window.
    open_tabs: RefCell<HashSet<TabId>>,
    /// Tabs closed since Quoll started, latest last.
    closed: RefCell<Vec<SavedTab>>,
}

impl Shared {
    fn new_id(&self) -> TabId {
        self.last_id.update(|id| id + 1);
        self.last_id.get()
    }

    /// Downloads that closing Quoll would cut off.
    fn running(&self) -> usize {
        let mut running = self.running.borrow_mut();
        running.retain(|is_running| is_running());
        running.len()
    }
}

type PopupAnswer = Box<dyn FnOnce(Option<&WebView>)>;

/// A page wants a pop-up window. It waits until `answer` is called, with the
/// empty web view to use or nothing to refuse.
pub struct PopupRequest {
    pub opener: TabId,
    /// Width and height, if the page chose them.
    pub size: Option<(u32, u32)>,
    pub answer: PopupAnswer,
}

/// A program a site wants to download. It waits until `answer` is called.
pub struct Download {
    pub tab: TabId,
    pub id: u32,
    pub name: String,
    /// Where it comes from. Empty if the address does not say.
    pub site: String,
    pub answer: Box<dyn FnOnce(bool)>,
}

/// Something the user has let a site do, or refused.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Permission {
    pub site: String,
    pub allowed: bool,
    /// The engine's number for it.
    pub kind: i32,
    pub name: &'static str,
}

/// Sent to the toolbar apart from the rest, because it is far bigger.
#[derive(Default)]
struct TabIcon {
    /// The site it belongs to, and the page if it came from there just now.
    site: String,
    page: String,
    /// A PNG picture in Base64.
    png: Option<String>,
    width: Option<u32>,
    sent: bool,
}

struct Tab {
    id: TabId,
    /// For events about this tab, whichever window it is in.
    sender: Sender,
    /// Kept small at the start of the tab strip.
    pinned: bool,
    title: String,
    url: String,
    /// Leaves nothing behind: no history, no saved tab, and its own cookies.
    private: bool,
    loading: bool,
    /// The page showing opened without an error, so its title is its own.
    visited: bool,
    icon: TabIcon,
    /// The page is playing sound, even if nobody hears it.
    playing: bool,
    /// Set by the user. Stays on when the tab goes to another page.
    muted: bool,
    /// Requests blocked since the page was opened.
    blocked: u32,
    /// When to try putting the tab to sleep. `None` while it is showing or asleep.
    sleep_at: Option<Instant>,
    asleep: bool,
    /// Waiting for the page to say what it needs to come back.
    leaving: bool,
    /// How to bring the page back. `None` if it must not be let go.
    left: Option<Left>,
    let_go_at: Option<Instant>,
    /// Pages behind this one, from before the page was let go.
    back: Vec<String>,
    notes: Rc<PageNotes>,
    /// `None` until the tab shows a page, so blank tabs cost almost nothing. Tabs
    /// restored from last time and pages that were let go are the same.
    view: Option<WebView>,
    /// A web view made ready while the user is still typing an address.
    ready_view: Option<WebView>,
}

/// One line of the list under the address bar.
#[derive(Serialize)]
struct Suggestion<'a> {
    url: &'a str,
    title: &'a str,
    /// Set for a page that is already open.
    tab: Option<TabId>,
}

/// The login page: a message, or a choice between several logins.
struct LoginPanel {
    site: String,
    text: String,
    /// What the user has to do in KeePassXC.
    steps: Vec<String>,
    logins: Vec<Login>,
}

#[derive(Serialize)]
struct UiLogins<'a> {
    text: &'a str,
    steps: &'a [String],
    /// Names only. Passwords are never sent to the toolbar.
    names: Vec<[&'a str; 2]>,
}

/// What is kept of a page once it has been let go.
struct Left {
    /// Puts back its scroll position and session data.
    script: String,
    earlier: Vec<String>,
}

/// Shared with the engine's event handlers, which cannot reach the `Tab`.
#[derive(Default)]
pub struct PageNotes {
    /// Runs once, before the next page's own scripts.
    pub first_script: RefCell<Option<String>>,
    /// The page answered a submitted form, so opening its address again would
    /// show something else.
    pub posted: Cell<bool>,
}

/// What the toolbar needs in order to draw itself.
#[derive(Serialize)]
struct UiState<'a> {
    tabs: Vec<UiTab<'a>>,
    active: TabId,
    can_back: bool,
    can_forward: bool,
    /// Requests blocked on this page, or `None` where blocking does not apply.
    blocked: Option<u32>,
    shields_on: bool,
    /// Whether this page is bookmarked, or `None` if it cannot be.
    bookmarked: Option<bool>,
    settings_open: bool,
    history_open: bool,
    /// The number, name and site of a download waiting for an answer.
    download: Option<(u32, &'a str, &'a str)>,
    /// Downloads that closing Quoll would stop, while the user is asked about it.
    quitting: usize,
    new_version: Option<&'a str>,
    /// Whether a login could be filled in on this page.
    can_fill: bool,
    logins: Option<UiLogins<'a>>,
    /// Memory used by the whole browser, in megabytes.
    memory: Option<u64>,
}

#[derive(Serialize)]
struct UiTab<'a> {
    id: TabId,
    title: &'a str,
    url: &'a str,
    loading: bool,
    asleep: bool,
    private: bool,
    playing: bool,
    muted: bool,
    pinned: bool,
}

/// A small window of its own, mostly for "Sign in with...". Such pages have to talk
/// to the page that opened them, so they cannot be tabs.
struct Popup {
    /// Numbered like a tab, so its events are not mistaken for a tab's.
    id: TabId,
    opener: TabId,
    private: bool,
    url: String,
    title: String,
    view: WebView,
    window: Window, // last, because the web view must go first
}

/// One window.
struct App {
    // Fields drop from top to bottom: web views must go before the window.
    popups: Vec<Popup>,
    tabs: Vec<Tab>,
    ui: WebView,
    host: platform::Host,
    context: WebContext,
    window: Window,
    sender: Sender,
    shields: Rc<Shields>,
    store: Rc<Store>,
    settings: Settings,
    settings_open: bool,
    history_open: bool,
    /// As last sent to the toolbar.
    permissions: Vec<Permission>,
    shared: Rc<Shared>,
    login_panel: Option<LoginPanel>,
    /// Lines in the list under the address bar.
    suggestions: usize,
    menu: Option<MenuPlace>,
    /// The toolbar's web view is cut to the shape of the bar and the menu.
    shaped: Cell<bool>,
    /// When KeePassXC was last asked, while its answer is awaited.
    asked_at: Option<Instant>,
    /// Set to end the waiting for KeePassXC.
    stop_asking: Arc<AtomicBool>,
    bookmarks: Vec<Link>,
    /// When to write the open tabs to disk.
    save_at: Option<Instant>,
    /// When to get the blank tab's web view ready.
    prepare_at: Option<Instant>,
    active: TabId,
    fullscreen: bool,
    /// When the user was asked whether to stop downloads and close Quoll.
    asked_to_quit: Option<Instant>,
    /// When the toolbar last crashed.
    crashed_at: Option<Instant>,
    ui_has_focus: bool,
    last_page_tab: Option<Instant>,
    /// Set by the benchmark, in place of the user's setting.
    sleep_override: Option<Duration>,
    let_go_override: Option<Duration>,
    memory: Option<u64>,
    measure_at: Instant,
    /// Something the toolbar shows has changed since it was last drawn.
    stale: bool,
    /// What the toolbar was last sent, so the same thing is never sent twice.
    drawn: String,
}

impl Tab {
    fn to_save(&self) -> SavedTab {
        SavedTab {
            link: Link {
                url: self.url.clone(),
                title: self.title.clone(),
            },
            pinned: self.pinned,
        }
    }
}

/// What every window uses together.
#[derive(Clone)]
struct Common {
    store: Rc<Store>,
    shields: Rc<Shields>,
    shared: Rc<Shared>,
}

impl App {
    /// The caller has to give it a tab right away.
    fn new(
        window: Window,
        sender: Sender,
        common: &Common,
        host: platform::Host,
    ) -> wry::Result<Self> {
        let mut host = host;
        let mut context = WebContext::new(Some(platform::data_dir()));
        let Common {
            store,
            shields,
            shared,
        } = common.clone();
        let settings = store.settings();
        window.set_theme(window_theme(settings.look));

        let ipc = sender.clone();
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_html(start_html(&settings))
            .with_bounds(full_bounds(&window))
            // Only the toolbar gets an IPC handler. Web pages cannot send commands.
            .with_ipc_handler(move |message| {
                if let Ok(command) = serde_json::from_str(message.body()) {
                    let _ = ipc.send_event(UserEvent::Ui(command));
                }
            })
            // The toolbar must never load a website, e.g. a link dropped on it.
            .with_navigation_handler(|url| url.starts_with("about:") || url.starts_with("data:"))
            .with_devtools(cfg!(debug_assertions));
        let ui = host.build(&window, builder, true)?;
        platform::hook_shortcuts(&ui, to_app(&sender))?;
        platform::set_look(&ui, settings.look)?;
        platform::hook_crash(&ui, sender.clone())?;
        platform::hook_focus(&ui, None, sender.clone())?;

        Ok(Self {
            popups: Vec::new(),
            tabs: Vec::new(),
            ui,
            host,
            context,
            window,
            sender,
            shields,
            bookmarks: store.bookmarks().unwrap_or_default(),
            store,
            settings,
            settings_open: false,
            history_open: false,
            permissions: Vec::new(),
            shared,
            login_panel: None,
            suggestions: 0,
            menu: None,
            shaped: Cell::default(),
            asked_at: None,
            stop_asking: Arc::default(),
            save_at: None,
            prepare_at: None,
            active: 0,
            fullscreen: false,
            asked_to_quit: None,
            crashed_at: None,
            ui_has_focus: true,
            last_page_tab: None,
            sleep_override: sleep_override(std::env::var("QUOLL_SLEEP_AFTER").ok()),
            let_go_override: sleep_override(std::env::var("QUOLL_LET_GO_AFTER").ok()),
            memory: None,
            measure_at: Instant::now(),
            stale: false,
            drawn: String::new(),
        })
    }

    /// Returns `false` when the last tab closes and the window should too.
    fn handle(&mut self, event: UserEvent) -> bool {
        match event {
            // A web view that is ready but has no page yet. The tab stays blank.
            UserEvent::LoadStarted { url: text, .. }
            | UserEvent::LoadFinished { url: text, .. }
            | UserEvent::UrlChanged { url: text, .. }
            | UserEvent::TitleChanged { title: text, .. }
                if text == "about:blank" => {}
            UserEvent::Ui(command) => match command {
                UiCommand::Ready => {
                    self.drawn.clear();
                    for tab in &mut self.tabs {
                        tab.icon.sent = false;
                    }
                    self.refresh();
                    self.draw_saved();
                    self.focus();
                }
                UiCommand::NewTab => self.new_tab(),
                UiCommand::CloseTab { id } => self.close(id),
                UiCommand::SelectTab { id } => self.select(id),
                UiCommand::Navigate { input } => {
                    if let Some(url) = address::resolve(&input, self.settings.search) {
                        self.navigate(url);
                    }
                }
                UiCommand::Back => self.back(),
                UiCommand::Forward => self.with_page(|v| v.go_forward()),
                UiCommand::Reload => self.with_page(|v| v.reload()),
                UiCommand::ToggleShields => {
                    self.shields.toggle(&self.tabs[self.active_index()].url);
                    self.refresh();
                    self.with_page(platform::hard_reload);
                }
                UiCommand::ToggleBookmark => self.toggle_bookmark(),
                UiCommand::RemoveBookmark { url } => self.remove_bookmark(&url),
                UiCommand::ShowSettings { open } => {
                    self.close_panels();
                    self.settings_open = open;
                    if open {
                        let _ = platform::ask_permissions(&self.ui, self.sender.clone());
                    }
                    self.layout();
                    self.refresh();
                    if !open {
                        self.focus();
                    }
                }
                UiCommand::SaveSettings { settings } => self.change_settings(settings),
                UiCommand::Suggest { input } => self.suggest(&input),
                UiCommand::NewPrivateTab => self.new_private_tab(),
                // These are for `Browser`.
                UiCommand::NewWindow
                | UiCommand::Quit
                | UiCommand::QuitAnyway
                | UiCommand::MoveTabOut { .. } => {}
                UiCommand::PinTab { id, pinned } => self.pin(id, pinned),
                UiCommand::DuplicateTab { id } => self.duplicate(id),
                UiCommand::CloseOtherTabs { id } => self.close_others(id),
                UiCommand::MoveTab { id, to } => self.move_tab(id, to),
                UiCommand::MuteTab { id, muted } => {
                    self.update(id, |t| {
                        t.muted = muted;
                        if let Some(view) = &t.view {
                            let _ = platform::set_muted(view, muted);
                        }
                    });
                }
                UiCommand::ShowHistory { open } => self.show_history(open),
                UiCommand::FindHistory { input } => self.find_history(&input),
                UiCommand::RemoveSite { site } => {
                    self.shared.zooms.borrow_mut().remove(&site);
                    if let Err(error) = self.store.remove_site(&site) {
                        eprintln!("could not change the history: {error}");
                    }
                    self.draw_sites();
                }
                UiCommand::RemoveVisit { url } => {
                    if let Err(error) = self.store.remove_visit(&url) {
                        eprintln!("could not change the history: {error}");
                    }
                }
                UiCommand::ForgetPermission { index } => {
                    if let Some(permission) = self.permissions.get(index) {
                        let proxy = self.sender.clone();
                        let _ = platform::forget_permission(&self.ui, permission, proxy);
                    }
                }
                UiCommand::AnswerDownload { id, keep } => {
                    self.answer_downloads(keep, |d| d.id == id)
                }
                UiCommand::KeepOpen => {
                    self.asked_to_quit = None;
                    self.layout();
                    self.refresh();
                    self.focus();
                }
                UiCommand::GetUpdate => {
                    self.new_tab();
                    self.navigate(updates::DOWNLOAD_PAGE.to_string());
                }
                UiCommand::ClearHistory => self.clear_history(),
                UiCommand::ClearSiteData => {
                    let _ = platform::clear_data(&self.ui, true);
                }
                UiCommand::AskLogin => self.ask_login(),
                UiCommand::PickLogin { index } => self.pick_login(index),
                UiCommand::CloseLogins => self.close_logins(),
                UiCommand::FocusPage => self.focus_page(),
                UiCommand::ShowMenu { place } => {
                    self.menu = place;
                    self.layout();
                    self.draw_zoom();
                }
                UiCommand::Zoom { step } => {
                    self.with_page(|view| view.zoom(next_zoom(platform::zoom(view), step)));
                    self.draw_zoom();
                }
                UiCommand::FindInPage => {
                    self.focus_page();
                    self.with_page(platform::find_in_page);
                }
                UiCommand::Print => {
                    self.focus_page();
                    self.with_page(platform::print);
                }
                UiCommand::ReopenTab => self.reopen(),
                UiCommand::MakeDefault => platform::choose_default_browser(),
            },
            UserEvent::Shortcut(shortcut) => self.shortcut(shortcut),
            UserEvent::OpenFromPage { tab, url } => self.open_from_page(tab, url),
            UserEvent::Visited { tab } => self.visited(tab),
            UserEvent::Sound { tab, playing } => self.update(tab, |t| t.playing = playing),
            UserEvent::Icon { tab, page, png } => {
                let site = shields::site(&page).unwrap_or_default();
                // The page may have changed its address since, but not its site.
                let kept = self.visit(tab);
                let kept = kept.filter(|now| shields::site(&now.url).as_ref() == Some(&site));
                // A small icon must not replace a sharp one.
                let had = self.store.icon(&site).unwrap_or_default();
                let had = had.and_then(|png| BASE64_STANDARD.decode(png).ok());
                let sharper = png_width(&png) >= had.as_deref().and_then(png_width);
                if kept.is_some() && !site.is_empty() && sharper {
                    let _ = self.store.save_icon(&site, &png);
                }
                self.update(tab, |t| {
                    let width = png_width(&png);
                    // Pages of one site can each have their own icon.
                    let engines_own = width <= Some(16);
                    if t.icon.page == page && engines_own && t.icon.width > width {
                        return;
                    }
                    t.icon = TabIcon {
                        width,
                        site,
                        page,
                        png: Some(BASE64_STANDARD.encode(png)),
                        sent: false,
                    }
                });
            }
            UserEvent::Zoomed { tab, site, factor } => {
                if !self.tabs.iter().any(|t| t.id == tab && t.private)
                    && let Err(error) = self.store.save_zoom(&site, factor)
                {
                    eprintln!("could not save the zoom: {error}");
                }
            }
            // These are for `Browser`, because they are not about one window.
            UserEvent::StartedAgain { .. }
            | UserEvent::PopupWanted
            | UserEvent::DownloadsChanged
            | UserEvent::SavedChanged
            | UserEvent::EngineCrashed
            | UserEvent::NewVersion(_)
            | UserEvent::RulesReady(_) => {}
            UserEvent::ToolbarCrashed => self.restart_toolbar(),
            UserEvent::PermissionForgotten => {
                let _ = platform::ask_permissions(&self.ui, self.sender.clone());
            }
            UserEvent::Permissions(list) => {
                if let Ok(json) = serde_json::to_string(&list) {
                    let _ = self.ui.evaluate_script(&format!(
                        "window.renderPermissions && renderPermissions({json})"
                    ));
                }
                self.permissions = list;
            }
            UserEvent::LoadStarted { tab, url } => {
                self.update(tab, |t| {
                    t.loading = true;
                    t.visited = false;
                    t.url = url;
                    t.blocked = 0;
                });
                if let Some((view, page)) = self.page(tab) {
                    add_css(view, &self.shields.site_css(page));
                }
            }
            UserEvent::LoadFinished { tab, url } => {
                self.update(tab, |t| {
                    t.loading = false;
                    t.url = url;
                });
                self.ask_names(tab); // scripts have added more by now
            }
            UserEvent::Slept { tab } => {
                let wait = self.let_go_override.unwrap_or(LET_GO_AFTER);
                // The user may have come back to it in the meantime.
                if tab != self.active {
                    self.update(tab, |t| {
                        t.asleep = true;
                        t.sleep_at = None;
                        t.let_go_at = t.left.as_ref().map(|_| Instant::now() + wait);
                    });
                }
            }
            UserEvent::CallChecked { tab, in_call } => self.call_checked(tab, in_call),
            UserEvent::PageLeft { tab, state } => self.page_left(tab, &state),
            UserEvent::PageHistory { tab, earlier } => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab)
                    && let Some(left) = &mut tab.left
                {
                    left.earlier = earlier;
                }
                self.sleep_now(tab);
            }
            UserEvent::LetGo { tab } => self.let_go(tab),
            UserEvent::LoginStep { tab, step } => self.login_step(tab, step),
            UserEvent::Logins { tab, site, answer } => self.logins_arrived(tab, site, answer),
            UserEvent::Filled { tab, result } => {
                if tab == self.active && result == "nothing" {
                    let text = "There is no login form to fill in on this page.";
                    self.show_logins(String::new(), text.into(), Vec::new());
                }
            }
            UserEvent::PageParsed { tab } => self.ask_names(tab),
            UserEvent::PageNames { tab, page, names } => {
                // This comes from a website, so anything unexpected is ignored.
                if let Ok((classes, ids)) = serde_json::from_str::<(Vec<_>, Vec<_>)>(&names)
                    && let Some((view, now)) = self.page(tab)
                    && now == page
                {
                    add_css(view, &self.shields.names_css(&page, &classes, &ids));
                }
            }
            UserEvent::UrlChanged { tab, url } => {
                self.retitle_popup(tab, |p| p.url = url.clone());
                let mut same_page = false;
                self.update(tab, |t| {
                    same_page = !t.loading && t.url != url;
                    t.url = url;
                });
                if same_page {
                    self.visited(tab); // moving around inside a site like YouTube
                }
            }
            UserEvent::TitleChanged { tab, title } => {
                self.retitle_popup(tab, |p| p.title = title.clone());
                // Titles come from websites, so do not trust their length.
                self.update(tab, |t| t.title = title.chars().take(200).collect());
                let opened = self.tabs.iter().any(|t| t.id == tab && t.visited);
                if opened && let Some(page) = self.visit(tab) {
                    let _ = self.store.retitle_visit(&page);
                }
            }
            UserEvent::Fullscreen { tab, on } => {
                if tab == self.active {
                    self.set_fullscreen(on);
                } else if let Some(popup) = self.popups.iter().find(|p| p.id == tab) {
                    popup.window.set_fullscreen(borderless(on)); // `Resized` does the rest
                }
            }
            UserEvent::Focused { tab: None } => self.ui_has_focus = true,
            UserEvent::Focused { tab: Some(tab) } => {
                if tab == self.active {
                    self.ui_has_focus = false;
                }
            }
            UserEvent::PageClosed { tab } if self.popups.iter().any(|p| p.id == tab) => {
                self.popups.retain(|p| p.id != tab);
            }
            UserEvent::PageClosed { tab } => self.close(tab),
            UserEvent::PrepareTab => self.build_ready_view(),
            UserEvent::Blocked { tab } => self.update(tab, |t| t.blocked += 1),
        }
        !self.tabs.is_empty()
    }

    /// Loads the toolbar again. The pages have their own processes, so they go on.
    fn restart_toolbar(&mut self) {
        // If it crashes right away, trying forever would only slow the PC down.
        let again = |at: Instant| at.elapsed() < Duration::from_secs(5);
        if self.crashed_at.replace(Instant::now()).is_some_and(again) {
            return;
        }
        self.close_panels();
        self.menu = None;
        self.suggestions = 0;
        self.layout();
        let _ = self.ui.load_html(&start_html(&self.settings));
    }

    fn downloads_changed(&mut self) {
        // The question is in the main window, so bring that forward.
        let asking = !self.shared.downloads.borrow().is_empty();
        if asking && self.popups.iter().any(|p| p.window.is_focused()) {
            self.window.set_focus();
        }
        self.downloads_ended();
        self.layout();
        self.refresh();
    }

    /// Takes the question away once there is nothing left to stop.
    fn downloads_ended(&mut self) {
        if self.shared.running() == 0 && self.asked_to_quit.take().is_some() {
            self.layout();
        }
    }

    /// Asks before Quoll closes, if that would stop a download. Returns `false` if
    /// there is nothing to ask, or if the user closes the window again.
    fn ask_to_quit(&mut self) -> bool {
        if self.shared.running() == 0 {
            return false;
        }
        // The second click of a double click is not an answer.
        if let Some(asked) = self.asked_to_quit {
            return asked.elapsed() < Duration::from_secs(1);
        }
        self.asked_to_quit = Some(Instant::now());
        if self.tabs.is_empty() {
            self.new_tab(); // the last one was just closed
        }
        if self.fullscreen {
            self.set_fullscreen(false);
        }
        self.menu = None;
        self.suggestions = 0;
        self.window.set_minimized(false);
        self.window.set_focus();
        self.layout();
        self.refresh();
        self.take_focus(&self.ui);
        true
    }

    /// `first` means pages may have started without any rules.
    fn rules_ready(&mut self, first: bool) {
        self.refresh();
        for tab in self.tabs.iter().filter(|_| first) {
            if let Some(view) = &tab.view {
                add_css(view, &self.shields.site_css(&tab.url));
                self.ask_names(tab.id);
            }
        }
    }

    fn shortcut(&mut self, shortcut: Shortcut) {
        let count = self.tabs.len();
        let here = self.active_index();
        match shortcut {
            Shortcut::NewTab => self.new_tab(),
            Shortcut::NewPrivateTab => self.new_private_tab(),
            Shortcut::NewWindow => {} // for `Browser`
            Shortcut::ShowHistory => self.show_history(!self.history_open),
            Shortcut::CloseTab => self.close(self.active),
            Shortcut::ReopenTab => self.reopen(),
            Shortcut::ToggleBookmark => self.toggle_bookmark(),
            Shortcut::NextTab => self.select(self.tabs[(here + 1) % count].id),
            Shortcut::PreviousTab => self.select(self.tabs[(here + count - 1) % count].id),
            Shortcut::TabAt(i) => {
                if let Some(tab) = self.tabs.get(i) {
                    self.select(tab.id);
                }
            }
            Shortcut::LastTab => self.select(self.tabs[count - 1].id),
            Shortcut::FocusAddress => self.focus_address(),
            Shortcut::Reload => self.with_page(|v| v.reload()),
            Shortcut::Back => self.back(),
            Shortcut::Forward => self.with_page(|v| v.go_forward()),
        }
    }

    // ---- tabs ----------------------------------------------------------

    /// Pinned tabs stay in front, so the new one may end up further on.
    fn add_tab(&mut self, position: usize) -> TabId {
        let id = self.shared.new_id();
        self.shared.open_tabs.borrow_mut().insert(id);
        let tab = Tab {
            id,
            sender: self.sender.for_tab(),
            pinned: false,
            title: String::new(),
            url: String::new(),
            private: false,
            visited: false,
            icon: TabIcon::default(),
            playing: false,
            muted: false,
            loading: false,
            blocked: 0,
            sleep_at: None,
            asleep: false,
            leaving: false,
            left: None,
            let_go_at: None,
            back: Vec::new(),
            notes: Rc::default(),
            view: None,
            ready_view: None,
        };
        self.tabs.insert(position.max(self.pinned()), tab);
        id
    }

    /// How many tabs are pinned. They come before the others.
    fn pinned(&self) -> usize {
        self.tabs.iter().filter(|t| t.pinned).count()
    }

    fn pin(&mut self, id: TabId, pinned: bool) {
        let Some(from) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let mut tab = self.tabs.remove(from);
        tab.pinned = pinned && !tab.private; // private tabs are never kept
        self.tabs.insert(self.pinned(), tab);
        self.refresh();
    }

    fn duplicate(&mut self, id: TabId) {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let (url, private) = (self.tabs[index].url.clone(), self.tabs[index].private);
        let copy = self.add_tab(index + 1);
        self.update(copy, |t| t.private = private);
        self.select(copy);
        if !url.is_empty() {
            self.navigate(url);
        }
    }

    fn close_others(&mut self, id: TabId) {
        if !self.tabs.iter().any(|t| t.id == id) {
            return;
        }
        self.select(id);
        let others = self.tabs.iter().filter(|t| t.id != id && !t.pinned);
        for other in others.map(|t| t.id).collect::<Vec<_>>() {
            self.close(other);
        }
    }

    /// Takes a tab out of this window, with its pop-ups, for another one. This may
    /// leave the window without tabs, and the caller must then close it.
    fn take_tab(&mut self, id: TabId) -> Option<(Tab, Vec<Popup>)> {
        let index = self.tabs.iter().position(|t| t.id == id)?;
        if self.fullscreen {
            self.set_fullscreen(false);
        }
        self.close_panels();
        let tab = self.tabs.remove(index);
        if let Some(view) = &tab.view {
            let _ = view.set_visible(false);
        }
        let popups = self.popups.extract_if(.., |p| p.opener == id).collect();
        self.after_removing(id, index);
        Some((tab, popups))
    }

    /// Shows a tab taken from another window. Its page keeps running.
    fn adopt(&mut self, mut tab: Tab, popups: Vec<Popup>) {
        tab.sender.move_to(self.sender.window());
        tab.ready_view = None;
        if let Some(view) = &tab.view
            && let Err(error) = self.host.adopt(view, &self.window)
        {
            eprintln!("could not move the page: {error}");
            tab.view = None; // opened again below
        }
        tab.icon.sent = false;
        let id = tab.id;
        let position = if tab.pinned {
            self.pinned()
        } else {
            self.tabs.len()
        };
        self.tabs.insert(position, tab);
        self.popups.extend(popups);
        self.select(id);
        self.window.set_focus();
    }

    /// The window is about to go. Its tabs can still be brought back.
    fn closing(&mut self) {
        self.stop_asking.store(true, Ordering::Relaxed);
        let ids: Vec<_> = self.tabs.iter().map(|t| t.id).collect();
        self.answer_downloads(false, |d| ids.contains(&d.tab));
        self.shared
            .open_tabs
            .borrow_mut()
            .retain(|id| !ids.contains(id));
        for tab in self.tabs.iter().rev() {
            self.remember_closed(tab);
        }
    }

    fn remember_closed(&self, tab: &Tab) {
        if !address::is_web_url(&tab.url) || tab.private {
            return;
        }
        let mut closed = self.shared.closed.borrow_mut();
        closed.push(tab.to_save());
        if closed.len() > REMEMBER_CLOSED {
            closed.remove(0);
        }
    }

    fn new_tab(&mut self) {
        let id = self.add_tab(self.tabs.len());
        self.select(id);
    }

    fn new_private_tab(&mut self) {
        let id = self.add_tab(self.tabs.len());
        self.update(id, |t| t.private = true);
        self.select(id);
    }

    /// Opens a link from another app, or just comes forward.
    fn started_again(&mut self, link: Option<String>) {
        if let Some(link) = link.filter(|link| address::is_web_url(link)) {
            let tab = &self.tabs[self.active_index()];
            if !tab.url.is_empty() || tab.private {
                self.new_tab();
            }
            self.navigate(link);
        }
        self.window.set_minimized(false);
        self.window.set_focus();
    }

    fn draw_zoom(&self) {
        let zoom = self.active_view().map_or(1.0, platform::zoom);
        let percent = (zoom * 100.0).round();
        let _ = self
            .ui
            .evaluate_script(&format!("window.renderZoom && renderZoom({percent})"));
    }

    fn move_tab(&mut self, id: TabId, to: usize) {
        if let Some(from) = self.tabs.iter().position(|t| t.id == id) {
            let tab = self.tabs.remove(from);
            let (first, last) = match (tab.pinned, self.pinned()) {
                (true, pinned) => (0, pinned),
                (false, pinned) => (pinned, self.tabs.len()),
            };
            self.tabs.insert(to.clamp(first, last), tab);
            self.refresh();
        }
    }

    fn open_from_page(&mut self, from: TabId, url: String) {
        if self
            .last_page_tab
            .is_some_and(|t| t.elapsed() < PAGE_TAB_INTERVAL)
        {
            return;
        }
        self.last_page_tab = Some(Instant::now());
        // A link in a private tab opens another private tab.
        let private = self.tabs.iter().any(|t| t.id == from && t.private);
        let id = self.add_tab(self.active_index() + 1);
        self.update(id, |t| t.private = private);
        self.select(id);
        self.navigate(url);
    }

    fn select(&mut self, id: TabId) {
        if !self.tabs.iter().any(|t| t.id == id) {
            return;
        }
        if id != self.active && self.fullscreen {
            self.set_fullscreen(false);
        }
        self.active = id;
        self.draw_sites();
        self.close_panels();
        self.suggestions = 0;
        let sleep_at = self.sleep_after().map(|wait| Instant::now() + wait);
        for tab in &mut self.tabs {
            if tab.id == id {
                // Showing the page wakes it, exactly as it was left.
                tab.sleep_at = None;
                tab.asleep = false;
                tab.leaving = false;
                tab.let_go_at = None;
                let left = tab.left.take();
                if tab.view.is_none() {
                    *tab.notes.first_script.borrow_mut() = left.map(|left| left.script);
                }
            } else {
                // Only the tab in front may keep an unused web view.
                tab.ready_view = None;
                if tab.sleep_at.is_none() && !tab.asleep {
                    tab.sleep_at = sleep_at;
                }
            }
        }
        self.prepare_at = Some(Instant::now() + PREPARE_AFTER);
        // A tab restored from last time opens its page when first looked at.
        let tab = &self.tabs[self.active_index()];
        if tab.view.is_none() && !tab.url.is_empty() {
            return self.navigate(tab.url.clone());
        }
        self.layout();
        self.refresh();
        self.focus();
    }

    fn close(&mut self, id: TabId) {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        self.answer_downloads(false, |d| d.tab == id);
        self.popups.retain(|p| p.opener != id || !p.private);
        // Dropping the tab drops its web view, which frees the page's memory.
        let tab = self.tabs.remove(index);
        self.shared.open_tabs.borrow_mut().remove(&id);
        self.remember_closed(&tab);
        drop(tab);
        self.after_removing(id, index);
    }

    fn after_removing(&mut self, id: TabId, index: usize) {
        if self.tabs.is_empty() {
            return;
        }
        if id == self.active {
            let next = self.tabs[index.min(self.tabs.len() - 1)].id;
            self.select(next);
        } else {
            self.refresh();
        }
    }

    /// Brings back the last closed tab.
    fn reopen(&mut self) {
        let last = self.shared.closed.borrow_mut().pop();
        if let Some(saved) = last {
            let id = self.add_saved_tab(saved, self.active_index() + 1);
            self.select(id);
        }
    }

    /// A tab that knows its page but has not opened it.
    fn add_saved_tab(&mut self, saved: SavedTab, position: usize) -> TabId {
        let id = self.add_tab(position);
        self.update(id, |tab| {
            tab.url = saved.link.url;
            tab.title = saved.link.title;
            tab.asleep = true;
        });
        if saved.pinned {
            self.pin(id, true);
        }
        id
    }

    /// Opens last time's tabs, or a blank one. Only the tab that was showing
    /// loads its page now. The others wait until they are clicked.
    fn restore_tabs(&mut self, saved: SavedWindow) {
        let mut ids = Vec::new();
        for tab in saved.tabs {
            ids.push(self.add_saved_tab(tab, self.tabs.len()));
        }
        match ids.get(saved.active) {
            Some(id) => self.select(*id),
            None => self.new_tab(),
        }
    }

    /// The tabs to bring back next time. With that setting off, nothing about
    /// open tabs is kept on disk, except the ones the user has pinned.
    fn tabs_to_save(&self) -> SavedWindow {
        let mut window = SavedWindow::default();
        for tab in &self.tabs {
            if tab.private || !(self.settings.restore_tabs || tab.pinned) {
                continue;
            }
            if tab.id == self.active {
                window.active = window.tabs.len();
            }
            if address::is_web_url(&tab.url) {
                window.tabs.push(tab.to_save());
            }
        }
        window
    }

    fn navigate(&mut self, url: String) {
        let url = address::without_tracking(&url).unwrap_or(url);
        self.close_panels();
        self.suggestions = 0;
        let index = self.active_index();
        self.tabs[index].url = url.clone();
        self.tabs[index].loading = true;
        let result = self.open(index, &url);
        if let Err(error) = result {
            self.tabs[index].loading = false;
            self.tabs[index].title = "Could not open page".into();
            eprintln!("could not open {url}: {error}");
        }
        self.layout();
        self.refresh();
        self.focus_page();
    }

    fn open(&mut self, index: usize, url: &str) -> wry::Result<()> {
        if self.tabs[index].view.is_none() {
            let view = match self.tabs[index].ready_view.take() {
                Some(view) => view,
                None => self.build_page(self.tabs[index].id)?,
            };
            if self.tabs[index].muted {
                platform::set_muted(&view, true)?;
            }
            self.tabs[index].view = Some(view);
        }
        let view = self.tabs[index].view.as_ref();
        view.map_or(Ok(()), |view| view.load_url(url))
    }

    /// Gets the blank tab's web view ready if it is time. Returns when to look
    /// again.
    fn prepare_tab(&mut self) -> Option<Instant> {
        if self.prepare_at? > Instant::now() {
            return self.prepare_at;
        }
        self.prepare_at = None;
        // Not built here. Making a web view handles other window messages while
        // it waits, and tao crashes if its timer goes off during this step.
        let _ = self.sender.send_event(UserEvent::PrepareTab);
        None
    }

    fn build_ready_view(&mut self) {
        let index = self.active_index();
        let tab = &self.tabs[index];
        if tab.url.is_empty() && tab.view.is_none() && tab.ready_view.is_none() {
            self.tabs[index].ready_view = self.build_page(tab.id).ok();
        }
    }

    /// Makes a hidden web view for a tab, without opening a page in it. The
    /// caller loads the page after this, because WebView2 ignores iframe filters
    /// added once a page has started.
    fn build_page(&mut self, tab: TabId) -> wry::Result<WebView> {
        let bounds = page_bounds(&self.window, self.fullscreen);
        let Some(found) = self.tabs.iter().find(|t| t.id == tab) else {
            return Err(wry::Error::InitScriptError); // it has just closed
        };
        let (sender, private) = (found.sender.clone(), found.private);
        let notes = found.notes.clone();
        let builder = Self::page_builder(&mut self.context, &sender, tab, private);
        let builder = builder.with_bounds(bounds);
        let view = self.host.build(&self.window, builder, false)?;
        platform::hook_shortcuts(&view, to_app(&sender))?;
        platform::set_look(&view, self.settings.look)?; // private tabs have their own
        platform::hook_windows(&view, tab, sender.clone(), self.shared.clone())?;
        platform::hook_page(&view, tab, sender.clone())?;
        platform::hook_focus(&view, Some(tab), sender.clone())?;
        platform::hook_site(&view, tab, sender.clone(), self.shared.clone())?;
        platform::hook_blocker(&view, tab, sender, self.shields.clone(), notes)?;
        Ok(view)
    }

    /// The settings every website gets.
    fn page_builder<'a>(
        context: &'a mut WebContext,
        sender: &Sender,
        tab: TabId,
        private: bool,
    ) -> WebViewBuilder<'a> {
        let (on_load, on_title) = (sender.clone(), sender.clone());
        WebViewBuilder::new_with_web_context(context)
            .with_visible(false)
            .with_focused(false) // the user may be typing in the address bar
            .with_autoplay(false)
            .with_incognito(private)
            .with_hotkeys_zoom(true)
            .with_devtools(true)
            .with_back_forward_navigation_gestures(true)
            .with_on_page_load_handler(move |event, url| {
                let _ = on_load.send_event(match event {
                    PageLoadEvent::Started => UserEvent::LoadStarted { tab, url },
                    PageLoadEvent::Finished => UserEvent::LoadFinished { tab, url },
                });
            })
            .with_document_title_changed_handler(move |title| {
                let _ = on_title.send_event(UserEvent::TitleChanged { tab, title });
            })
    }

    /// Puts tabs to sleep when their time has come. Returns when to look again.
    fn sleep_tabs(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let wait = self.sleep_after()?;
        for tab in &mut self.tabs {
            let Some(view) = &tab.view else { continue };
            if tab.sleep_at.is_none_or(|time| time > now) {
                continue;
            }
            // Tried again later if the tab is busy or the engine refuses.
            tab.sleep_at = Some(now + wait);
            let asking = self.shared.downloads.borrow();
            let asking = asking.iter().any(|d| d.tab == tab.id)
                || self.popups.iter().any(|p| p.opener == tab.id);
            if !tab.loading && !asking && !platform::is_playing_audio(view) {
                if !tab.leaving {
                    // Goes to sleep once the page has answered. If it never does,
                    // it is put to sleep without asking next time.
                    tab.leaving = true;
                    let _ = platform::check_call(view, tab.id, tab.sender.clone());
                } else {
                    tab.leaving = false;
                    tab.left = None;
                    let _ = platform::sleep(view, tab.id, tab.sender.clone());
                }
            }
        }
        for tab in &mut self.tabs {
            if tab.let_go_at.is_some_and(|time| time <= now) {
                tab.let_go_at = None;
                let _ = self.sender.send_event(UserEvent::LetGo { tab: tab.id });
            }
        }
        let waiting = self.tabs.iter().filter(|t| t.view.is_some());
        waiting
            .flat_map(|t| [t.sleep_at, t.let_go_at])
            .flatten()
            .min()
    }

    /// Sleeping would cut off a call, even one where nobody is talking.
    fn call_checked(&mut self, id: TabId, in_call: bool) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id && t.leaving) else {
            return; // the user came back to it
        };
        if in_call {
            tab.leaving = false; // checked again when `sleep_at` next comes round
        } else if self.settings.let_go
            && let Some(view) = &tab.view
        {
            let proxy = tab.sender.clone();
            let _ = platform::ask_beside(view, LEAVE_JS.into(), move |state| {
                let _ = proxy.send_event(UserEvent::PageLeft { tab: id, state });
            });
        } else {
            tab.leaving = false;
            tab.left = None;
            self.sleep_now(id);
        }
    }

    /// A hidden page has said what it needs to come back later.
    fn page_left(&mut self, id: TabId, state: &str) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id && t.leaving) else {
            return; // the user came back to it
        };
        tab.leaving = false;
        // Closing the last private page would also sign the user out in it.
        tab.left = (!tab.notes.posted.get() && !tab.private)
            .then(|| restore_script(state))
            .flatten()
            .map(|script| Left {
                script,
                earlier: Vec::new(),
            });
        let asked = tab.left.is_some()
            && tab
                .view
                .as_ref()
                .is_some_and(|view| platform::ask_history(view, id, tab.sender.clone()).is_ok());
        if !asked {
            tab.left = None;
            self.sleep_now(id);
        }
    }

    fn sleep_now(&self, id: TabId) {
        if id != self.active
            && let Some((view, _)) = self.page(id)
        {
            let _ = platform::sleep(view, id, self.sender.clone());
        }
    }

    /// Closes a sleeping page to free all of its memory. It is opened again, at
    /// the same place, when the user goes back to the tab.
    fn let_go(&mut self, id: TabId) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        if id == self.active || !tab.asleep || !address::is_web_url(&tab.url) {
            return;
        }
        if let Some(left) = &mut tab.left {
            tab.back.append(&mut left.earlier);
            let extra = tab.back.len().saturating_sub(REMEMBER_BACK);
            tab.back.drain(..extra);
            tab.view = None;
            tab.playing = false;
        }
    }

    fn back(&mut self) {
        if self
            .active_view()
            .is_some_and(|v| v.can_go_back().unwrap_or(false))
        {
            return self.with_page(|v| v.go_back());
        }
        // The page before this one was opened before the tab was let go. It gets
        // a new web view, or going back again would return to this page.
        let index = self.active_index();
        if let Some(url) = self.tabs[index].back.pop() {
            self.tabs[index].view = None;
            self.tabs[index].playing = false;
            self.navigate(url);
        }
    }

    /// How long an unused tab stays awake, or `None` for as long as it is open.
    fn sleep_after(&self) -> Option<Duration> {
        let minutes = u64::from(self.settings.sleep_minutes);
        let setting = (minutes > 0).then(|| Duration::from_secs(minutes * 60));
        self.sleep_override.or(setting)
    }

    // ---- history ---------------------------------------------------------

    /// The page showing in a tab, if it may be remembered.
    fn visit(&self, id: TabId) -> Option<Link> {
        let tab = self.tabs.iter().find(|t| t.id == id)?;
        let keep = self.settings.history && !tab.private && address::is_web_url(&tab.url);
        // Very long addresses are mostly one-off sign-in and search links.
        (keep && tab.url.len() < 2000).then(|| Link {
            url: tab.url.clone(),
            title: tab.title.clone(),
        })
    }

    fn visited(&mut self, id: TabId) {
        self.update(id, |t| t.visited = true);
        if let Some(page) = self.visit(id)
            && let Err(error) = self.store.add_visit(&page)
        {
            eprintln!("could not save the history: {error}");
        }
    }

    fn close_panels(&mut self) {
        self.asked_at = None;
        self.stop_asking.store(true, Ordering::Relaxed);
        self.settings_open = false;
        self.history_open = false;
        self.login_panel = None;
    }

    fn show_history(&mut self, open: bool) {
        self.close_panels();
        self.history_open = open;
        self.layout();
        self.refresh();
        if open {
            self.find_history("");
            let _ = self.ui.focus();
            self.ui_has_focus = true;
        } else {
            self.focus();
        }
    }

    fn find_history(&mut self, input: &str) {
        let words: Vec<String> = input
            .split_whitespace()
            .take(10)
            .map(str::to_lowercase)
            .collect();
        let found = self
            .store
            .list_visits(&words, HISTORY_LINES)
            .unwrap_or_default();
        if let Ok(json) = serde_json::to_string(&found) {
            let _ = self
                .ui
                .evaluate_script(&format!("window.renderHistory && renderHistory({json})"));
        }
    }

    /// Lets the waiting downloads that `which` picks go ahead, or stops them.
    fn answer_downloads(&mut self, keep: bool, which: impl Fn(&Download) -> bool) {
        let mut waiting = self.shared.downloads.take();
        // The list is put back first, in case an answer brings a new question.
        let picked: Vec<_> = waiting.extract_if(.., |d| which(d)).collect();
        self.shared.downloads.replace(waiting);
        if picked.is_empty() {
            return;
        }
        for download in picked {
            (download.answer)(keep);
        }
        let _ = self.sender.send_event(UserEvent::DownloadsChanged);
    }

    /// Whether the question belongs on the tab in front. A pop-up may outlive its
    /// tab, so its questions then show on any tab.
    fn asks_here(&self, download: &Download) -> bool {
        download.tab == self.active || !self.shared.open_tabs.borrow().contains(&download.tab)
    }

    // ---- pop-up windows ---------------------------------------------------

    fn build_popup(
        &mut self,
        target: &EventLoopWindowTarget<Message>,
        wanted: &PopupRequest,
    ) -> Option<Popup> {
        let opener = self.tabs.iter().find(|t| t.id == wanted.opener)?;
        let (private, sender) = (opener.private, opener.sender.clone());
        if self.popups.len() >= MOST_POPUPS {
            return None;
        }
        let (width, height) = wanted.size.unwrap_or((900, 700));
        let size = |asked: u32, least, most| f64::from(asked).clamp(least, most);
        let window = WindowBuilder::new()
            .with_title("Quoll")
            .with_inner_size(LogicalSize::new(
                size(width, 400.0, 1600.0),
                size(height, 300.0, 1000.0),
            ))
            .build(target)
            .ok()?;
        platform::set_icons(&window);
        let id = self.shared.new_id();
        let builder = Self::page_builder(&mut self.context, &sender, id, private);
        let builder = builder.with_bounds(full_bounds(&window));
        let view = self.host.build(&window, builder, false).ok()?;
        self.hook_popup(&view, id, wanted.opener, &sender).ok()?;
        Some(Popup {
            id,
            opener: wanted.opener,
            private,
            url: String::new(),
            title: String::new(),
            view,
            window,
        })
    }

    fn hook_popup(
        &self,
        view: &WebView,
        id: TabId,
        opener: TabId,
        proxy: &Sender,
    ) -> wry::Result<()> {
        platform::hook_page(view, id, proxy.clone())?;
        platform::hook_windows(view, opener, proxy.clone(), self.shared.clone())?;
        platform::hook_site(view, opener, proxy.clone(), self.shared.clone())?;
        let (shields, notes) = (self.shields.clone(), Rc::default());
        platform::hook_blocker(view, id, proxy.clone(), shields, notes)?;
        let on_key = proxy.clone();
        platform::hook_shortcuts(view, move |shortcut| {
            let close = matches!(shortcut, Shortcut::CloseTab);
            if close {
                let _ = on_key.send_event(UserEvent::PageClosed { tab: id });
            }
            close // the rest is for the main window
        })?;
        view.set_visible(true)?;
        view.focus()
    }

    fn retitle_popup(&mut self, id: TabId, change: impl FnOnce(&mut Popup)) {
        if let Some(popup) = self.popups.iter_mut().find(|p| p.id == id) {
            change(popup);
            let title = address::window_title(&popup.url, &popup.title);
            popup.window.set_title(&title);
        }
    }

    fn popup_event(&mut self, window: WindowId, event: &WindowEvent) {
        let Some(index) = self.popups.iter().position(|p| p.window.id() == window) else {
            return;
        };
        let popup = &self.popups[index];
        match event {
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                let _ = popup.view.set_bounds(full_bounds(&popup.window));
            }
            WindowEvent::Focused(true) => {
                let _ = popup.view.focus();
            }
            WindowEvent::CloseRequested => {
                self.popups.remove(index);
            }
            _ => {}
        }
    }

    fn clear_history(&mut self) {
        self.shared.zooms.borrow_mut().clear();
        if let Err(error) = self.store.clear_history() {
            eprintln!("could not clear the history: {error}");
        }
        self.shared.closed.borrow_mut().clear();
        self.draw_sites();
        let _ = platform::clear_data(&self.ui, false);
    }

    /// Lists open tabs, bookmarks and visited pages that match what is typed.
    /// Nothing is sent to a search engine until the user presses Enter.
    fn suggest(&mut self, input: &str) {
        let words: Vec<String> = input.split_whitespace().map(str::to_lowercase).collect();
        let mut found: Vec<Suggestion> = Vec::new();
        let visits;
        if !words.is_empty() && words.len() <= 10 {
            let fits = |url: &str, title: &str| {
                let text = format!("{url} {title}").to_lowercase();
                words.iter().all(|word| text.contains(word))
            };
            visits = self
                .store
                .find_visits(&words, SUGGESTIONS)
                .unwrap_or_default();
            let tabs = self.tabs.iter().filter(|t| t.id != self.active);
            let tabs = tabs.filter(|t| !t.url.is_empty() && fits(&t.url, &t.title));
            found.extend(tabs.take(2).map(|t| Suggestion {
                url: &t.url,
                title: &t.title,
                tab: Some(t.id),
            }));
            let saved = self.bookmarks.iter().filter(|b| fits(&b.url, &b.title));
            for page in saved.take(2).chain(&visits) {
                if found.len() < SUGGESTIONS && !found.iter().any(|f| f.url == page.url) {
                    found.push(Suggestion {
                        url: &page.url,
                        title: &page.title,
                        tab: None,
                    });
                }
            }
        }
        if let Ok(json) = serde_json::to_string(&found) {
            let _ = self.ui.evaluate_script(&format!(
                "window.renderSuggestions && renderSuggestions({json})"
            ));
        }
        let count = found.len();
        if count != self.suggestions {
            self.suggestions = count;
            self.layout();
        }
    }

    // ---- logins from KeePassXC -----------------------------------------

    /// Only ever called when the user clicks the key, never by a page.
    fn ask_login(&mut self) {
        let waiting = |at: Instant| at.elapsed() < ASK_AGAIN_AFTER;
        if self.asked_at.is_some_and(waiting) {
            return;
        }
        let tab = &self.tabs[self.active_index()];
        let Some(site) = address::login_site(&tab.url) else {
            return;
        };
        self.asked_at = Some(Instant::now());
        self.login_panel = None;
        let (id, proxy, known) = (tab.id, self.sender.clone(), self.store.association());
        self.stop_asking.store(true, Ordering::Relaxed);
        self.stop_asking = Arc::default();
        let stop = self.stop_asking.clone();
        // Not here, because KeePassXC may wait for the user to answer it.
        std::thread::spawn(move || {
            let tell = |step| {
                let _ = proxy.send_event(UserEvent::LoginStep { tab: id, step });
            };
            let answer = keepassxc::logins(&site, known, tell, &stop);
            if stop.load(Ordering::Relaxed) {
                return; // the user has stopped waiting, so do nothing
            }
            let _ = proxy.send_event(UserEvent::Logins {
                tab: id,
                site,
                answer,
            });
        });
        self.layout();
        self.refresh();
    }

    /// Tells the user what to do in KeePassXC while Quoll waits for it.
    fn login_step(&mut self, tab: TabId, step: Step) {
        let (text, steps) = match step {
            Step::Approved(association) => {
                if let Err(error) = self.store.save_association(&association) {
                    eprintln!("could not save the KeePassXC approval: {error}");
                }
                return;
            }
            Step::Opening => ("Opening KeePassXC…", &[][..]),
            Step::Locked => (
                "Unlock your database in KeePassXC. Quoll then fills in your login by itself.",
                &[][..],
            ),
            Step::FirstTime => (
                "KeePassXC now asks you two questions. Answer them once, and next time one click is enough.",
                &[
                    "It asks for a name for this connection. Type Quoll and save it.",
                    "It asks if Quoll may use this login. Tick Remember, then allow it.",
                ][..],
            ),
        };
        if self.asked_at.is_some() && tab == self.active {
            let steps = steps.iter().map(|step| step.to_string()).collect();
            self.show_logins(String::new(), text.into(), Vec::new());
            if let Some(panel) = &mut self.login_panel {
                panel.steps = steps;
            }
        }
    }

    fn logins_arrived(&mut self, tab: TabId, site: String, answer: Result<Vec<Login>, Problem>) {
        if self.asked_at.take().is_none() {
            return; // stopped while this answer was on its way
        }
        // The user may have moved on to another page while KeePassXC waited.
        let here = address::login_site(&self.tabs[self.active_index()].url);
        let covered = self.settings_open || self.history_open;
        if tab != self.active || here.as_ref() != Some(&site) || covered {
            return;
        }
        match answer {
            Ok(logins) if logins.len() == 1 => {
                self.close_logins();
                self.fill(&site, &logins[0]);
            }
            Ok(logins) => {
                let text = format!("Which login for {site}?");
                self.show_logins(site, text, logins);
            }
            Err(problem) => self.show_logins(site, problem.to_string(), Vec::new()),
        }
    }

    fn show_logins(&mut self, site: String, text: String, logins: Vec<Login>) {
        self.login_panel = Some(LoginPanel {
            site,
            text,
            steps: Vec::new(),
            logins,
        });
        self.layout();
        self.refresh();
    }

    fn close_logins(&mut self) {
        self.asked_at = None;
        self.stop_asking.store(true, Ordering::Relaxed);
        self.login_panel = None;
        self.layout();
        self.refresh();
        self.focus();
    }

    fn pick_login(&mut self, index: usize) {
        let panel = self.login_panel.take();
        self.close_logins();
        if let Some(panel) = panel
            && let Some(login) = panel.logins.get(index)
        {
            self.fill(&panel.site, login);
        }
    }

    /// Puts a login into the page. The script checks the site once more, in case
    /// the tab has just opened another one.
    fn fill(&mut self, site: &str, login: &Login) {
        let data = serde_json::json!({
            "origin": site, "login": login.login, "password": login.password,
        });
        let script = format!("{}({data})", FILL_JS.trim_end());
        if let Some(view) = self.active_view() {
            let (tab, proxy) = (self.active, self.sender.clone());
            let _ = platform::ask_beside(view, script, move |result| {
                let _ = proxy.send_event(UserEvent::Filled { tab, result });
            });
        }
        self.focus_page();
    }

    // ---- bookmarks and settings ----------------------------------------

    fn toggle_bookmark(&mut self) {
        let tab = &self.tabs[self.active_index()];
        if !address::is_web_url(&tab.url) {
            return;
        }
        let url = tab.url.clone();
        if self.bookmarks.iter().any(|b| b.url == url) {
            return self.remove_bookmark(&url);
        }
        let title = if tab.title.is_empty() {
            &url
        } else {
            &tab.title
        };
        let bookmark = Link {
            title: title.clone(),
            url,
        };
        match self.store.add_bookmark(&bookmark) {
            Ok(()) => self.bookmarks.push(bookmark),
            Err(error) => eprintln!("could not save the bookmark: {error}"),
        }
        self.draw_saved();
        self.tell_others();
    }

    fn remove_bookmark(&mut self, url: &str) {
        match self.store.remove_bookmark(url) {
            Ok(()) => self.bookmarks.retain(|b| b.url != url),
            Err(error) => eprintln!("could not remove the bookmark: {error}"),
        }
        self.draw_saved();
        self.tell_others();
    }

    /// Another window has changed the bookmarks or the settings.
    fn saved_changed(&mut self) {
        self.bookmarks = self.store.bookmarks().unwrap_or_default();
        self.apply_settings(self.store.settings());
    }

    fn change_settings(&mut self, mut settings: Settings) {
        settings.sleep_minutes = settings.sleep_minutes.min(24 * 60);
        if let Err(error) = self.store.save_settings(&settings) {
            eprintln!("could not save the settings: {error}");
        }
        self.apply_settings(settings);
        self.tell_others();
    }

    fn tell_others(&self) {
        let _ = self.sender.send_event(UserEvent::SavedChanged);
    }

    fn apply_settings(&mut self, settings: Settings) {
        self.shared.notifications.set(settings.notifications);
        self.shared
            .updates
            .store(settings.updates, Ordering::Relaxed);
        if settings.look != self.settings.look {
            self.window.set_theme(window_theme(settings.look));
            let pages = self.tabs.iter().flat_map(|t| [&t.view, &t.ready_view]);
            for view in pages.flatten().chain([&self.ui]) {
                let _ = platform::set_look(view, settings.look);
            }
        }
        self.settings = settings;
        let sleep_at = self.sleep_after().map(|wait| Instant::now() + wait);
        for tab in &mut self.tabs {
            if tab.id != self.active && !tab.asleep {
                tab.sleep_at = sleep_at;
            }
            if !self.settings.let_go {
                tab.let_go_at = None;
            }
        }
        self.save_at = Some(Instant::now());
        self.draw_saved();
    }

    /// Sends bookmarks and settings to the toolbar. They change rarely, so they
    /// are kept out of the state that is sent all the time.
    fn draw_saved(&mut self) {
        self.refresh();
        self.draw_sites();
        if let Ok(json) = serde_json::to_string(&(&self.bookmarks, &self.settings)) {
            let _ = self
                .ui
                .evaluate_script(&format!("window.renderSaved && renderSaved(...{json})"));
        }
    }

    /// Sends the opening page its sites, if it is showing.
    fn draw_sites(&self) {
        let tab = &self.tabs[self.active_index()];
        if !tab.url.is_empty() || tab.private {
            return;
        }
        let show = self.settings.top_sites && self.settings.history;
        let sites = if show {
            self.store.top_sites(TOP_SITES).unwrap_or_default()
        } else {
            Vec::new()
        };
        if let Ok(json) = serde_json::to_string(&sites) {
            let _ = self
                .ui
                .evaluate_script(&format!("window.renderSites && renderSites({json})"));
        }
    }

    /// Updates the memory display when it is due. Returns when to look again, or
    /// `None` while nobody can see it, so a minimised browser stays idle.
    fn measure(&mut self) -> Option<Instant> {
        if self.window.is_minimized() || self.fullscreen {
            return None;
        }
        let now = Instant::now();
        if now >= self.measure_at {
            self.measure_at = now + MEASURE_EVERY;
            self.memory = self.host.memory().map(|bytes| bytes / (1024 * 1024));
            if self.asked_to_quit.is_some() {
                self.downloads_ended(); // not every download says when it ends
            }
            self.refresh();
        }
        Some(self.measure_at)
    }

    // ---- helpers -------------------------------------------------------

    fn active_index(&self) -> usize {
        self.tabs
            .iter()
            .position(|t| t.id == self.active)
            .unwrap_or(0)
    }

    fn active_view(&self) -> Option<&WebView> {
        self.tabs.get(self.active_index())?.view.as_ref()
    }

    /// A tab's web view and address, if it has a page open.
    fn page(&self, id: TabId) -> Option<(&WebView, &str)> {
        if let Some(popup) = self.popups.iter().find(|p| p.id == id) {
            return Some((&popup.view, &popup.url));
        }
        let tab = self.tabs.iter().find(|t| t.id == id)?;
        Some((tab.view.as_ref()?, &tab.url))
    }

    /// Asks a page for its class and id names, to hide leftover ad boxes.
    fn ask_names(&self, tab: TabId) {
        let Some((view, page)) = self.page(tab) else {
            return;
        };
        if !self.shields.is_ready() || !self.shields.is_on(page) {
            return;
        }
        let (proxy, page) = (self.sender.clone(), page.to_owned());
        let _ = view.evaluate_script_with_callback(HIDE_NAMES_JS, move |names| {
            let page = page.clone();
            let _ = proxy.send_event(UserEvent::PageNames { tab, page, names });
        });
    }

    fn with_page(&self, action: impl Fn(&WebView) -> wry::Result<()>) {
        if let Some(view) = self.active_view() {
            let _ = action(view);
        }
    }

    fn update(&mut self, id: TabId, change: impl FnOnce(&mut Tab)) {
        // The tab may have closed while the event was waiting.
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            change(tab);
            self.refresh();
        }
    }

    /// Asks for the toolbar to be redrawn. A loading page causes hundreds of
    /// changes, so they are collected and drawn once per turn of the event loop.
    fn refresh(&mut self) {
        self.stale = true;
    }

    /// Sends the icons that have changed. A site seen before shows its icon at
    /// once, without waiting for the page.
    fn draw_icons(&mut self) {
        for tab in &mut self.tabs {
            let site = shields::site(&tab.url).unwrap_or_default();
            if site != tab.icon.site {
                let known = if tab.private {
                    None // or it would show that the site was visited before
                } else {
                    self.store.icon(&site).unwrap_or_default()
                };
                let decoded = known
                    .as_ref()
                    .and_then(|png| BASE64_STANDARD.decode(png).ok());
                tab.icon = TabIcon {
                    width: decoded.as_deref().and_then(png_width),
                    site,
                    page: String::new(),
                    png: known,
                    sent: false,
                };
            }
            if !tab.icon.sent
                && let Ok(png) = serde_json::to_string(&tab.icon.png)
            {
                tab.icon.sent = true;
                let id = tab.id;
                let _ = self
                    .ui
                    .evaluate_script(&format!("window.renderIcon && renderIcon({id}, {png})"));
            }
        }
    }

    /// Sends the current state to the toolbar, if anything has changed.
    fn draw(&mut self) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        self.draw_icons();
        let view = self.active_view();
        let tab = &self.tabs[self.active_index()];
        let has_shields = self.shields.is_ready() && address::is_web_url(&tab.url);
        let quitting = self.asked_to_quit.map_or(0, |_| self.shared.running());
        let downloads = self.shared.downloads.borrow();
        let new_version = self.shared.new_version.borrow();
        let state = UiState {
            tabs: self
                .tabs
                .iter()
                .map(|t| UiTab {
                    id: t.id,
                    title: &t.title,
                    url: &t.url,
                    loading: t.loading,
                    asleep: t.asleep,
                    private: t.private,
                    playing: t.playing,
                    muted: t.muted,
                    pinned: t.pinned,
                })
                .collect(),
            active: self.active,
            can_back: !tab.back.is_empty()
                || view.is_some_and(|v| v.can_go_back().unwrap_or(false)),
            can_forward: view.is_some_and(|v| v.can_go_forward().unwrap_or(false)),
            blocked: has_shields.then_some(tab.blocked),
            shields_on: self.shields.is_on(&tab.url),
            bookmarked: address::is_web_url(&tab.url)
                .then(|| self.bookmarks.iter().any(|b| b.url == tab.url)),
            settings_open: self.settings_open,
            history_open: self.history_open,
            download: downloads
                .iter()
                .find(|d| self.asks_here(d))
                .map(|d| (d.id, &*d.name, &*d.site)),
            quitting,
            new_version: new_version.as_deref().filter(|_| self.settings.updates),
            can_fill: address::login_site(&tab.url).is_some(),
            logins: self.login_panel.as_ref().map(|panel| UiLogins {
                text: &panel.text,
                steps: &panel.steps,
                names: panel.logins.iter().map(|l| [&*l.login, &*l.name]).collect(),
            }),
            memory: self.memory,
        };
        // JSON is also valid JavaScript, so page titles cannot break out of it.
        let Ok(json) = serde_json::to_string(&state) else {
            return;
        };
        if json == self.drawn {
            return;
        }
        let _ = self
            .ui
            .evaluate_script(&format!("window.render && render({json})"));
        self.drawn = json;
        self.save_at
            .get_or_insert_with(|| Instant::now() + SAVE_AFTER);
        let title = &self.tabs[self.active_index()].title;
        self.window.set_title(&if title.is_empty() {
            "Quoll".to_string()
        } else {
            format!("{title} - Quoll")
        });
    }

    /// Positions everything. Only the active tab's page is visible.
    fn layout(&self) {
        let page = page_bounds(&self.window, self.fullscreen);
        let covered = self.settings_open || self.history_open || self.login_panel.is_some();
        for tab in &self.tabs {
            let Some(view) = &tab.view else { continue };
            let show = tab.id == self.active && !covered;
            if show {
                let _ = view.set_bounds(page);
            }
            let _ = view.set_visible(show);
        }
        // With no page showing, the toolbar fills the window, to make room for
        // the start page or the settings.
        let ui = if self.active_view().is_some() && !covered {
            // The list is drawn over the page, so the page does not move.
            let asking = self.shared.downloads.borrow();
            let asking = self.asked_to_quit.is_some() || asking.iter().any(|d| self.asks_here(d));
            let list = match self.suggestions {
                0 if asking => QUESTION_HEIGHT,
                0 => 0.0,
                lines => lines as f64 * SUGGESTION_HEIGHT + 8.0,
            };
            // The same goes for the menu, but it is not as wide as the window.
            let menu = self.menu.map_or(0.0, |m| m.top + m.height - TOOLBAR_HEIGHT);
            let list = list.max(menu);
            if list > 0.0 {
                platform::bring_to_front(&self.ui);
            }
            toolbar_bounds(&self.window, list)
        } else {
            full_bounds(&self.window)
        };
        let beside_page = self.active_view().is_some() && !covered;
        let shape = self.menu.filter(|_| beside_page).map(|menu| {
            let bar = [0.0, 0.0, window_size(&self.window).width, TOOLBAR_HEIGHT];
            let menu = [menu.left, menu.top, menu.width, menu.height];
            let scale = self.window.scale_factor();
            [bar, menu].map(|place| place.map(|n| (n * scale).round() as i32))
        });
        if shape.is_some() || self.shaped.get() {
            platform::set_shape(&self.ui, shape);
            self.shaped.set(shape.is_some());
        }
        let _ = self.ui.set_bounds(ui);
        let _ = self.ui.set_visible(!self.fullscreen);
    }

    /// Whether the user sees this window's tabs at a place on the screen.
    fn is_strip_at(&self, place: PhysicalPosition<i32>) -> bool {
        let Ok(corner) = self.window.inner_position() else {
            return false;
        };
        let height = (TOOLBAR_HEIGHT * self.window.scale_factor()) as i32;
        (corner.y..corner.y + height).contains(&place.y)
            && platform::is_at(&self.window, place.x, place.y)
    }

    fn set_fullscreen(&mut self, on: bool) {
        self.fullscreen = on;
        self.window.set_fullscreen(borderless(on));
        self.layout();
    }

    /// Blank tabs want typing in the address bar. Pages want the keyboard.
    fn focus(&mut self) {
        if self.active_view().is_some() {
            self.focus_page();
        } else {
            self.focus_address();
        }
    }

    fn focus_page(&mut self) {
        if let Some(view) = self.active_view() {
            self.take_focus(view);
            self.ui_has_focus = false;
        }
    }

    /// Only in the window being used. Another one gets it when the user goes there.
    fn take_focus(&self, view: &WebView) {
        if platform::is_active(&self.window) {
            let _ = view.focus();
        }
    }

    fn focus_address(&mut self) {
        self.take_focus(&self.ui);
        let _ = self
            .ui
            .evaluate_script("window.focusAddress && focusAddress()");
        self.ui_has_focus = true;
    }

    /// Windows gives focus to the frame after Alt+Tab, so pass it on.
    fn restore_focus(&mut self) {
        if self.ui_has_focus {
            let _ = self.ui.focus();
        } else {
            self.focus_page();
        }
    }
}

/// Adds a style sheet to a page. Built this way, it works even on sites whose
/// security policy forbids inline styles.
fn add_css(view: &WebView, css: &str) {
    if css.is_empty() {
        return;
    }
    let Ok(css) = serde_json::to_string(css) else {
        return;
    };
    let _ = view.evaluate_script(&format!(
        "{{ const sheet = new CSSStyleSheet(); sheet.replaceSync({css}); document.adoptedStyleSheets.push(sheet); }}"
    ));
}

/// The width of a PNG picture, or `None` if it is not one.
fn png_width(png: &[u8]) -> Option<u32> {
    let rest = png.strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")?;
    Some(u32::from_be_bytes(*rest.first_chunk()?))
}

/// Reads the number of seconds the benchmark asks for.
fn sleep_override(setting: Option<String>) -> Option<Duration> {
    let seconds = setting?.parse::<u32>().ok()?;
    Some(Duration::from_secs(u64::from(seconds.max(1))))
}

/// Hands every shortcut to `App::handle`.
fn to_app(proxy: &Sender) -> impl Fn(Shortcut) -> bool + 'static {
    let proxy = proxy.clone();
    move |shortcut| proxy.send_event(UserEvent::Shortcut(shortcut)).is_ok()
}

fn borderless(on: bool) -> Option<Fullscreen> {
    on.then_some(Fullscreen::Borderless(None))
}

fn window_size(window: &Window) -> LogicalSize<f64> {
    window.inner_size().to_logical(window.scale_factor())
}

fn rect(y: f64, width: f64, height: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(0.0, y).into(),
        size: LogicalSize::new(width, height.max(1.0)).into(),
    }
}

fn window_theme(look: Look) -> Option<Theme> {
    match look {
        Look::Windows => None,
        Look::Light => Some(Theme::Light),
        Look::Dark => Some(Theme::Dark),
    }
}

/// The toolbar with the user's colours already in it, so they do not flash.
fn start_html(settings: &Settings) -> String {
    let name = |value| serde_json::json!(value).to_string();
    let colour = name(serde_json::json!(settings.colour));
    let scene = name(serde_json::json!(settings.scene));
    let tag = format!("<html lang=\"en\" data-colour={colour} data-scene={scene}>");
    UI_HTML.replacen("<html lang=\"en\">", &tag, 1)
}

/// The next size up or down, from the same steps other browsers use.
fn next_zoom(now: f64, step: i8) -> f64 {
    const STEPS: [f64; 16] = [
        0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 3.0, 4.0, 5.0,
    ];
    let next = match step {
        1.. => STEPS.iter().find(|size| **size > now + 0.01),
        0 => Some(&1.0),
        _ => STEPS.iter().rev().find(|size| **size < now - 0.01),
    };
    next.copied().unwrap_or(now)
}

fn full_bounds(window: &Window) -> Rect {
    let size = window_size(window);
    rect(0.0, size.width, size.height)
}

/// `list` is the height of the list under the address bar.
fn toolbar_bounds(window: &Window, list: f64) -> Rect {
    rect(0.0, window_size(window).width, TOOLBAR_HEIGHT + list)
}

fn page_bounds(window: &Window, fullscreen: bool) -> Rect {
    if fullscreen {
        return full_bounds(window);
    }
    let size = window_size(window);
    rect(TOOLBAR_HEIGHT, size.width, size.height - TOOLBAR_HEIGHT)
}

/// The script that brings a page back, or `None` if the page must be kept. The
/// state comes from a website, so it is only ever passed on as data.
fn restore_script(state: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct State {
        touched: bool,
        origin: String,
        x: f64,
        y: f64,
        session: Vec<(String, String)>,
    }
    if state.len() > LEAVE_LIMIT {
        return None;
    }
    let state: State = serde_json::from_str(state).ok()?;
    if state.touched {
        return None;
    }
    let data = serde_json::json!({
        "origin": state.origin, "x": state.x, "y": state.y, "session": state.session,
    });
    Some(format!("{}({data});", RESTORE_JS.trim_end()))
}

/// Opens a new Quoll, with the tabs that were just saved.
fn start_again() {
    let started = std::env::current_exe().and_then(|me| std::process::Command::new(me).spawn());
    if let Err(error) = started {
        platform::show_error(&format!("Could not start Quoll again.\n\n{error}"));
    }
}

fn main() {
    let link = std::env::args().skip(1).find(|a| address::is_web_url(a));
    // Two copies with the same data would overwrite each other's tabs.
    if platform::pass_on(link.as_deref()) {
        return;
    }
    let event_loop = EventLoopBuilder::<Message>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let sender = Sender::new(proxy.clone(), 0); // `Browser` picks the window
    let mut listener = platform::Listener::new(sender.clone());
    if link.is_some() {
        let _ = sender.send_event(UserEvent::StartedAgain { link });
    }
    let mut browser = match Browser::new(&event_loop, proxy) {
        Ok(browser) => Some(browser),
        Err(error) => {
            platform::show_error(&format!(
                "Could not start the web engine.\n\nCheck that the Microsoft Edge WebView2 Runtime is installed.\n\n{error}"
            ));
            std::process::exit(1);
        }
    };

    let started = Instant::now();
    event_loop.run(move |event, target, control_flow| {
        let Some(running) = &mut browser else { return };
        let keep_going = match event {
            Event::UserEvent(message) => running.handle(message, target),
            Event::WindowEvent {
                event, window_id, ..
            } => running.window_event(window_id, &event),
            // Sent once all waiting events have been handled.
            Event::MainEventsCleared => {
                // Only set here: more events follow this one, and resetting it on
                // those would lose the time to wake up at.
                *control_flow = match running.idle() {
                    Some(time) => ControlFlow::WaitUntil(time),
                    None => ControlFlow::Wait,
                };
                true
            }
            _ => true,
        };
        if !keep_going {
            let crashed = running.engine_crashed;
            running.finish();
            drop(listener.take()); // from now on, starting Quoll makes a new one
            browser = None; // closes every web view before its window goes away
            *control_flow = ControlFlow::Exit;
            if crashed && started.elapsed() > Duration::from_secs(20) {
                start_again();
            } else if crashed {
                platform::show_error("The web engine stopped working. Please start Quoll again.");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_toolbar_starts_in_the_right_colours() {
        let settings = Settings {
            colour: store::Colour::Ocean,
            scene: store::Scene::Plain,
            ..Settings::default()
        };
        let html = start_html(&settings);
        assert!(html.contains(r#"<html lang="en" data-colour="ocean" data-scene="plain">"#));
    }

    #[test]
    fn the_width_of_a_picture_is_read_from_its_start() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x60".to_vec();
        assert_eq!(png_width(&png), Some(96));
        png.truncate(18);
        assert_eq!(png_width(&png), None);
        assert_eq!(png_width(b"<svg>"), None);
    }

    #[test]
    fn zoom_goes_step_by_step_and_stops_at_the_ends() {
        assert_eq!(next_zoom(1.0, 1), 1.1);
        assert_eq!(next_zoom(1.1, -1), 1.0);
        assert_eq!(next_zoom(1.37, 1), 1.5); // zoomed with the mouse wheel
        assert_eq!(next_zoom(1.75, 0), 1.0);
        assert_eq!(next_zoom(5.0, 1), 5.0);
        assert_eq!(next_zoom(0.25, -1), 0.25);
    }

    #[test]
    fn only_untouched_pages_are_let_go() {
        let state = |touched: bool, value: &str| {
            serde_json::json!({ "touched": touched, "origin": "https://a.example",
                "x": 0, "y": 900.5, "session": [["key", value]] })
            .to_string()
        };
        // Text from a page must stay inside its quotes.
        let nasty = "\"); alert(1); (\"";
        let script = restore_script(&state(false, nasty)).unwrap();
        assert!(script.contains(&serde_json::to_string(nasty).unwrap()));
        assert!(restore_script(&state(true, "v")).is_none());
        assert!(restore_script(&state(false, &"v".repeat(LEAVE_LIMIT))).is_none());
        assert!(restore_script("null").is_none());
    }
}
