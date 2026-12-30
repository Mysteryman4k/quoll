use std::{
    cell::{Cell, RefCell},
    fs::{File, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

use base64::prelude::*;
use serde_json::json;
use tao::{
    platform::windows::{IconExtWindows, WindowExtWindows},
    window::{Icon, Window},
};
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    ClearBrowsingDataCompletedHandler, ContainsFullScreenElementChangedEventHandler,
    ContentLoadingEventHandler, DOMContentLoadedEventHandler, DownloadStartingEventHandler,
    FaviconChangedEventHandler, FindStartCompletedHandler, FocusChangedEventHandler,
    GetFaviconCompletedHandler, GetNonDefaultPermissionSettingsCompletedHandler,
    IsDocumentPlayingAudioChangedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE as DATA_SITES,
        COREWEBVIEW2_BROWSING_DATA_KINDS_BROWSING_HISTORY as DATA_HISTORY,
        COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE as DATA_CACHE,
        COREWEBVIEW2_BROWSING_DATA_KINDS_DOWNLOAD_HISTORY as DATA_DOWNLOADS,
        COREWEBVIEW2_DOWNLOAD_STATE, COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS,
        COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, COREWEBVIEW2_KEY_EVENT_KIND,
        COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
        COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY,
        COREWEBVIEW2_PERMISSION_KIND_CAMERA, COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ,
        COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE, COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION,
        COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS, COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
        COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES,
        COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS,
        COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS as NOTIFICATIONS,
        COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS, COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT,
        COREWEBVIEW2_PERMISSION_STATE, COREWEBVIEW2_PERMISSION_STATE_ALLOW,
        COREWEBVIEW2_PERMISSION_STATE_DEFAULT, COREWEBVIEW2_PERMISSION_STATE_DENY,
        COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER, COREWEBVIEW2_PROCESS_FAILED_KIND,
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED, COREWEBVIEW2_WEB_RESOURCE_CONTEXT,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT as DOCUMENT,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH as FETCH,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE as IMAGE,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA as MEDIA,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_OTHER as OTHER,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING as PING,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT as SCRIPT,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET as STYLESHEET,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET as WEBSOCKET,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST as XHR,
        COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL, ICoreWebView2, ICoreWebView2_2,
        ICoreWebView2_3, ICoreWebView2_4, ICoreWebView2_8, ICoreWebView2_13, ICoreWebView2_15,
        ICoreWebView2_16, ICoreWebView2_22, ICoreWebView2_28, ICoreWebView2DownloadOperation,
        ICoreWebView2Environment, ICoreWebView2Environment8, ICoreWebView2Environment15,
        ICoreWebView2PermissionRequestedEventArgs3, ICoreWebView2Profile2, ICoreWebView2Profile4,
    },
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler, ProcessFailedEventHandler,
    SetPermissionStateCompletedHandler, SourceChangedEventHandler, StateChangedEventHandler,
    TrySuspendCompletedHandler, WebResourceRequestedEventHandler, WindowCloseRequestedEventHandler,
    ZoomFactorChangedEventHandler, take_pwstr,
};
use windows::{
    Win32::Foundation::{ERROR_SHARING_VIOLATION, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM},
    Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_OR, SetWindowRgn},
    Win32::Storage::FileSystem::SECURITY_IDENTIFICATION,
    Win32::System::{
        Com::IStream,
        DataExchange::COPYDATASTRUCT,
        LibraryLoader::GetModuleHandleW,
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2},
        Threading::{GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
    Win32::UI::{
        Input::KeyboardAndMouse::{
            GetActiveWindow, GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_F5, VK_LEFT, VK_MENU,
            VK_RIGHT, VK_SHIFT, VK_TAB,
        },
        WindowsAndMessaging::*,
    },
    core::{BOOL, HSTRING, Interface, Owned, PCWSTR, PWSTR, w},
};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

use crate::{
    Download, PageNotes, Permission, PopupRequest, Sender, Shared, TabId, UserEvent, address,
    downloads::{is_program, shown_name},
    png_width,
    shields::{Shields, site},
    shortcuts::{Key, Shortcut, lookup},
    store::Look,
};

const ICON_FIND_JS: &str = include_str!("../icon_find.js");
const ICON_DRAW_JS: &str = include_str!("../icon_draw.js");
/// In bytes: a PNG picture to keep, and a site's own file.
const LARGEST_ICON: usize = 64 * 1024;
const LARGEST_ICON_FILE: usize = 512 * 1024;
const TOUCHED_JS: &str = include_str!("../touched.js");
/// The same request as the `Sec-GPC` header, for scripts that look here instead.
const PRIVACY_JS: &str = "Object.defineProperty(Navigator.prototype, 'globalPrivacyControl', { get: () => true, configurable: true, enumerable: true });\n";
/// wry's default arguments turn OFF Microsoft SmartScreen, which warns about
/// phishing sites and dangerous downloads. Passing our own keeps it on.
const ENGINE_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI";

/// Holds the engine environment, so every tab shares one set of processes.
#[derive(Default)]
pub struct Host {
    environment: Option<ICoreWebView2Environment>,
}

impl Host {
    pub fn new(_window: &Window) -> Self {
        Self::default()
    }

    /// For another window, using the same engine processes.
    pub fn beside(&self, _window: &Window) -> Self {
        Self {
            environment: self.environment.clone(),
        }
    }

    /// Moves a web view here from another window, with its page still running.
    pub fn adopt(&self, view: &WebView, window: &Window) -> wry::Result<()> {
        view.reparent(window.hwnd())
    }

    pub fn build(
        &mut self,
        window: &Window,
        builder: WebViewBuilder,
        is_ui: bool,
    ) -> wry::Result<WebView> {
        // In the toolbar, F5 and Ctrl+R must reload the page, not the toolbar.
        let mut builder = builder
            .with_additional_browser_args(ENGINE_ARGS)
            .with_browser_accelerator_keys(!is_ui);
        if let Some(environment) = &self.environment {
            builder = builder.with_environment(environment.clone());
        }
        let view = builder.build_as_child(window)?;
        self.environment.get_or_insert_with(|| view.environment());
        Ok(view)
    }

    /// Memory in use by Quoll and every engine process it started, in bytes.
    /// This is the "private working set", the figure Task Manager shows.
    pub fn memory(&self) -> Option<u64> {
        let environment = self.environment.as_ref()?;
        let engine = (|| unsafe {
            let list = environment
                .cast::<ICoreWebView2Environment8>()?
                .GetProcessInfos()?;
            let mut count = 0;
            list.Count(&mut count)?;
            let mut total = 0;
            for index in 0..count {
                let mut id = 0;
                list.GetValueAtIndex(index)?.ProcessId(&mut id)?;
                // A process may have ended since the list was made.
                if let Ok(process) =
                    OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id as u32)
                {
                    total += process_memory(*Owned::new(process)).unwrap_or(0);
                }
            }
            windows::core::Result::Ok(total)
        })();
        let own = process_memory(unsafe { GetCurrentProcess() });
        Some((engine.ok()? + own.ok()?) as u64)
    }
}

fn process_memory(process: HANDLE) -> windows::core::Result<usize> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
    let size = size_of_val(&counters) as u32;
    // Windows tells the versions of this struct apart by its size.
    unsafe { GetProcessMemoryInfo(process, (&raw mut counters).cast(), size)? };
    Ok(counters.PrivateWorkingSetSize)
}

/// Keys pressed while a web view has focus never reach our window, so we ask
/// each web view to tell us about them.
/// `run` says whether it used the shortcut. If not, the page gets the keys.
pub fn hook_shortcuts(view: &WebView, run: impl Fn(Shortcut) -> bool + 'static) -> wry::Result<()> {
    let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
        let mut code = 0u32;
        unsafe {
            args.KeyEventKind(&mut kind)?;
            args.VirtualKey(&mut code)?;
        }
        if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
            && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
        {
            return Ok(());
        }
        let key = match VIRTUAL_KEY(code as u16) {
            VK_TAB => Key::Tab,
            VK_LEFT => Key::Left,
            VK_RIGHT => Key::Right,
            VK_F5 => Key::F5,
            // Windows uses the ASCII codes of 0-9 and A-Z for those keys.
            VIRTUAL_KEY(c @ (0x30..=0x39 | 0x41..=0x5A)) => Key::Char(c as u8 as char),
            _ => return Ok(()),
        };
        let down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) } < 0;
        if let Some(shortcut) = lookup(down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU), key)
            && run(shortcut)
        {
            unsafe { args.SetHandled(true)? };
        }
        Ok(())
    }));
    let mut token = Default::default();
    unsafe {
        view.controller()
            .add_AcceleratorKeyPressed(&handler, &mut token)
    }
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Notices when the toolbar's process, or the whole engine, has crashed. A page that
/// crashes needs nothing: the engine shows a message with a way to reload it.
pub fn hook_crash(ui: &WebView, proxy: Sender) -> wry::Result<()> {
    let on_crash = ProcessFailedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        unsafe { args.ProcessFailedKind(&mut kind)? };
        let _ = match kind {
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => {
                proxy.send_event(UserEvent::ToolbarCrashed)
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                proxy.send_event(UserEvent::EngineCrashed)
            }
            _ => return Ok(()), // the engine starts these again by itself
        };
        Ok(())
    }));
    let mut token = Default::default();
    unsafe { ui.webview().add_ProcessFailed(&on_crash, &mut token) }
        .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Notices where the user is, so Quoll can go back there after Alt+Tab.
pub fn hook_focus(view: &WebView, tab: Option<TabId>, proxy: Sender) -> wry::Result<()> {
    let on_focus = FocusChangedEventHandler::create(Box::new(move |_, _| {
        let _ = proxy.send_event(UserEvent::Focused { tab });
        Ok(())
    }));
    let mut token = Default::default();
    unsafe { view.controller().add_GotFocus(&on_focus, &mut token) }
        .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Page events that wry does not report itself.
pub fn hook_page(view: &WebView, tab: TabId, proxy: Sender) -> wry::Result<()> {
    let core = view.webview();
    let mut token = Default::default();

    // Sites like YouTube change the address without loading a new page.
    let p = proxy.clone();
    let on_source = SourceChangedEventHandler::create(Box::new(move |core, _| {
        let Some(core) = core else { return Ok(()) };
        let mut url = PWSTR::null();
        unsafe { core.Source(&mut url)? };
        let _ = p.send_event(UserEvent::UrlChanged {
            tab,
            url: take_pwstr(url),
        });
        Ok(())
    }));

    let p = proxy.clone();
    let on_fullscreen =
        ContainsFullScreenElementChangedEventHandler::create(Box::new(move |core, _| {
            let Some(core) = core else { return Ok(()) };
            let mut on = BOOL::default();
            unsafe { core.ContainsFullScreenElement(&mut on)? };
            let _ = p.send_event(UserEvent::Fullscreen {
                tab,
                on: on.as_bool(),
            });
            Ok(())
        }));

    let p = proxy.clone();
    let on_parsed = DOMContentLoadedEventHandler::create(Box::new(move |_, _| {
        let _ = p.send_event(UserEvent::PageParsed { tab });
        Ok(())
    }));

    let p = proxy.clone();
    let on_done = NavigationCompletedEventHandler::create(Box::new(move |core, args| {
        let (Some(core), Some(args)) = (core, args) else {
            return Ok(());
        };
        let mut worked = BOOL::default();
        unsafe { args.IsSuccess(&mut worked)? };
        if worked.as_bool() {
            let _ = p.send_event(UserEvent::Visited { tab });
            // The page may not have listed all of its icons before.
            send_icon(&core, tab, p.clone(), false)?;
        }
        Ok(())
    }));

    let p = proxy.clone();
    let on_icon = FaviconChangedEventHandler::create(Box::new(move |core, _| {
        let Some(core) = core else { return Ok(()) };
        let core = core.cast::<ICoreWebView2_15>()?;
        let mut icon = PWSTR::null();
        unsafe { core.FaviconUri(&mut icon)? };
        if take_pwstr(icon).is_empty() {
            return Ok(()); // it would give a picture of a globe
        }
        send_icon(&core.cast()?, tab, p.clone(), true)
    }));

    let p = proxy.clone();
    let on_sound = IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |core, _| {
        let Some(core) = core else { return Ok(()) };
        let mut playing = BOOL::default();
        unsafe {
            core.cast::<ICoreWebView2_8>()?
                .IsDocumentPlayingAudio(&mut playing)?;
        }
        let playing = playing.as_bool();
        let _ = p.send_event(UserEvent::Sound { tab, playing });
        Ok(())
    }));

    let on_close = WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
        let _ = proxy.send_event(UserEvent::PageClosed { tab });
        Ok(())
    }));

    (|| unsafe {
        core.add_SourceChanged(&on_source, &mut token)?;
        core.add_ContainsFullScreenElementChanged(&on_fullscreen, &mut token)?;
        core.cast::<ICoreWebView2_2>()?
            .add_DOMContentLoaded(&on_parsed, &mut token)?;
        core.add_NavigationCompleted(&on_done, &mut token)?;
        core.add_WindowCloseRequested(&on_close, &mut token)?;
        core.cast::<ICoreWebView2_8>()?
            .add_IsDocumentPlayingAudioChanged(&on_sound, &mut token)?;
        // Older engines have no icons to give.
        if let Ok(core) = core.cast::<ICoreWebView2_15>() {
            core.add_FaviconChanged(&on_icon, &mut token)?;
        }
        Ok(())
    })()
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// A site's icon, unless it is empty or far bigger than an icon should be.
fn read_all(picture: &IStream) -> Option<Vec<u8>> {
    let mut bytes = vec![0; LARGEST_ICON];
    let mut length = 0;
    while length < bytes.len() {
        let (rest, mut read) = (&mut bytes[length..], 0);
        let to = rest.as_mut_ptr().cast();
        let answer = unsafe { picture.Read(to, rest.len() as u32, Some(&mut read)) };
        if answer.is_err() || read == 0 {
            break;
        }
        length += read as usize;
    }
    let fits = length > 0 && length < bytes.len();
    bytes.truncate(length);
    fits.then_some(bytes)
}

/// Links that want a new window. Most become tabs. The ones with a size are mostly
/// "Sign in with..." pages, which need a window that can talk to its opener.
pub fn hook_windows(
    view: &WebView,
    tab: TabId,
    proxy: Sender,
    shared: Rc<Shared>,
) -> wry::Result<()> {
    // wry has a handler too, which runs first and says no to every window. Giving
    // the engine a web view of ours afterwards still counts.
    let on_window = NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut url = PWSTR::null();
        let (mut sized, mut clicked) = (BOOL::default(), BOOL::default());
        let (mut width, mut height) = (0, 0);
        unsafe {
            args.Uri(&mut url)?;
            args.IsUserInitiated(&mut clicked)?;
            let wishes = args.WindowFeatures()?;
            wishes.HasSize(&mut sized)?;
            wishes.Width(&mut width)?;
            wishes.Height(&mut height)?;
        }
        let url = take_pwstr(url);
        let blank = url.is_empty() || url == "about:blank";
        if !sized.as_bool() && !blank {
            if address::is_web_url(&url) {
                let _ = proxy.send_event(UserEvent::OpenFromPage { tab, url });
            }
            return Ok(());
        }
        if !clicked.as_bool() {
            return Ok(()); // other browsers stop these too
        }
        let wait = unsafe { args.GetDeferral()? };
        shared.popups.borrow_mut().push(PopupRequest {
            opener: tab,
            size: sized.as_bool().then_some((width, height)),
            answer: Box::new(move |view| unsafe {
                if let Some(view) = view {
                    let _ = args.SetNewWindow(&view.webview());
                    // The engine has just swapped the page inside, and the new one
                    // does not report requests from iframes until asked again.
                    let _ = watch_requests(&view.webview());
                }
                let _ = wait.Complete();
            }),
        });
        let _ = proxy.send_event(UserEvent::PopupWanted);
        Ok(())
    }));
    let mut token = Default::default();
    unsafe {
        view.webview()
            .add_NewWindowRequested(&on_window, &mut token)
    }
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Zoom, permissions and downloads: things the engine asks about on the spot.
pub fn hook_site(view: &WebView, tab: TabId, proxy: Sender, shared: Rc<Shared>) -> wry::Result<()> {
    let core = view.webview();
    let controller = view.controller();
    let mut token = Default::default();

    // The engine goes back to the normal size on every new page. While that is
    // happening, a change of zoom does not come from the user.
    let moving = Rc::new(Cell::new(true));
    let settled = Rc::new(Cell::new(Instant::now()));
    let flag = moving.clone();
    let on_start = NavigationStartingEventHandler::create(Box::new(move |_, _| {
        flag.set(true);
        Ok(())
    }));
    let (flag, zooms, zoomed) = (moving.clone(), shared.clone(), controller.clone());
    let started = settled.clone();
    let on_content = ContentLoadingEventHandler::create(Box::new(move |core, _| {
        let Some(core) = core else { return Ok(()) };
        let mut url = PWSTR::null();
        unsafe { core.Source(&mut url)? };
        let zooms = zooms.zooms.borrow();
        let factor = site(&take_pwstr(url)).and_then(|site| zooms.get(&site).copied());
        unsafe { zoomed.SetZoomFactor(factor.unwrap_or(1.0))? };
        started.set(Instant::now());
        flag.set(false);
        Ok(())
    }));
    let flag = moving.clone();
    let on_done = NavigationCompletedEventHandler::create(Box::new(move |_, _| {
        flag.set(false); // it may have become a download, with no new page
        Ok(())
    }));
    let (p, zooms) = (proxy.clone(), shared.clone());
    let on_zoom = ZoomFactorChangedEventHandler::create(Box::new(move |controller, _| {
        let Some(controller) = controller.filter(|_| !moving.get()) else {
            return Ok(());
        };
        let mut factor = 1.0;
        let mut url = PWSTR::null();
        unsafe {
            controller.ZoomFactor(&mut factor)?;
            controller.CoreWebView2()?.Source(&mut url)?;
        }
        let Some(site) = site(&take_pwstr(url)) else {
            return Ok(());
        };
        let factor = Some(factor).filter(|factor| (factor - 1.0).abs() > 0.01);
        // Shortly after a page starts, the engine says it went back to normal,
        // even though it has kept the size set above.
        if factor.is_none() && settled.get().elapsed() < Duration::from_secs(1) {
            return Ok(());
        }
        let mut zooms = zooms.zooms.borrow_mut();
        let old = match factor {
            Some(factor) => zooms.insert(site.clone(), factor),
            None => zooms.remove(&site),
        };
        if old != factor {
            let _ = p.send_event(UserEvent::Zoomed { tab, site, factor });
        }
        Ok(())
    }));

    let answers = shared.clone();
    let on_permission = PermissionRequestedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
        unsafe { args.PermissionKind(&mut kind)? };
        if kind == NOTIFICATIONS && !answers.notifications.get() {
            unsafe {
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                // Not remembered, so turning the setting on works at once.
                args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()?
                    .SetSavesInProfile(false)?;
            }
        }
        Ok(()) // for anything else, the engine asks the user
    }));

    let on_download = DownloadStartingEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let (mut path, mut url) = (PWSTR::null(), PWSTR::null());
        let download = unsafe { args.DownloadOperation()? };
        unsafe {
            args.ResultFilePath(&mut path)?;
            download.Uri(&mut url)?;
        }
        let path = PathBuf::from(take_pwstr(path));
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if !is_program(&name) {
            return follow_download(download, tab, &shared, proxy.clone());
        }
        let mut waiting = shared.downloads.borrow_mut();
        if waiting.iter().filter(|d| d.tab == tab).count() >= MOST_QUESTIONS {
            return unsafe { args.SetCancel(true) };
        }
        let wait = unsafe { args.GetDeferral()? };
        let url = take_pwstr(url);
        let id = NEXT_DOWNLOAD.fetch_add(1, Ordering::Relaxed);
        let (all, on_end) = (shared.clone(), proxy.clone());
        waiting.push(Download {
            tab,
            id,
            name: shown_name(&name),
            site: site(url.trim_start_matches("blob:")).unwrap_or_default(),
            answer: Box::new(move |keep| {
                if keep {
                    let _ = follow_download(download, tab, &all, on_end);
                } else {
                    let _ = unsafe { args.SetCancel(true) };
                }
                let _ = unsafe { wait.Complete() };
            }),
        });
        let _ = proxy.send_event(UserEvent::DownloadsChanged);
        Ok(())
    }));

    (|| unsafe {
        core.add_NavigationStarting(&on_start, &mut token)?;
        core.add_ContentLoading(&on_content, &mut token)?;
        core.add_NavigationCompleted(&on_done, &mut token)?;
        controller.add_ZoomFactorChanged(&on_zoom, &mut token)?;
        core.add_PermissionRequested(&on_permission, &mut token)?;
        core.cast::<ICoreWebView2_4>()?
            .add_DownloadStarting(&on_download, &mut token)
    })()
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Whether a program has this file open.
fn is_in_use(file: &Path) -> bool {
    let alone = OpenOptions::new().read(true).share_mode(0).open(file);
    alone.is_err_and(|error| error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32))
}

/// Remembers a download until it ends, because closing Quoll would cut it off.
fn follow_download(
    download: ICoreWebView2DownloadOperation,
    tab: TabId,
    shared: &Rc<Shared>,
    proxy: Sender,
) -> windows::core::Result<()> {
    let on_change = StateChangedEventHandler::create(Box::new(move |_, _| {
        let _ = proxy.send_event(UserEvent::DownloadsChanged);
        Ok(())
    }));
    let mut token = Default::default();
    unsafe { download.add_StateChanged(&on_change, &mut token)? };
    let all = Rc::downgrade(shared);
    shared.running.borrow_mut().push(Box::new(move || {
        let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
        let known = unsafe { download.State(&mut state) };
        if known.is_err() || state != COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS {
            return false;
        }
        // Once its tab has closed, the engine no longer says when it ends. But it
        // keeps the file open until then.
        let open = |all: Rc<Shared>| all.open_tabs.borrow().contains(&tab);
        let mut path = PWSTR::null();
        all.upgrade().is_some_and(open)
            || unsafe { download.ResultFilePath(&mut path) }.is_ok()
                && is_in_use(Path::new(&take_pwstr(path)))
    }));
    Ok(())
}

/// Looks up what the user has let sites do, or refused. Private tabs have their
/// own list, which goes when they close.
pub fn ask_permissions(view: &WebView, proxy: Sender) -> wry::Result<()> {
    let done = GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |_, list| {
        let Some(list) = list else { return Ok(()) };
        let mut found = Vec::new();
        let mut count = 0;
        unsafe { list.Count(&mut count)? };
        for index in 0..count {
            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
            let mut state = COREWEBVIEW2_PERMISSION_STATE::default();
            let mut site = PWSTR::null();
            unsafe {
                let item = list.GetValueAtIndex(index)?;
                item.PermissionKind(&mut kind)?;
                item.PermissionState(&mut state)?;
                item.PermissionOrigin(&mut site)?;
            }
            found.push(Permission {
                site: take_pwstr(site),
                allowed: state == COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                kind: kind.0,
                name: permission_name(kind),
            });
        }
        found.sort_by(|a, b| (&a.site, a.name).cmp(&(&b.site, b.name)));
        let _ = proxy.send_event(UserEvent::Permissions(found));
        Ok(())
    }));
    (|| unsafe { profile(view)?.GetNonDefaultPermissionSettings(&done) })()
        .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// The site has to ask again next time.
pub fn forget_permission(
    view: &WebView,
    permission: &Permission,
    proxy: Sender,
) -> wry::Result<()> {
    let profile = profile(view).map_err(webview2_com::Error::WindowsError)?;
    let site = HSTRING::from(&permission.site);
    let kind = COREWEBVIEW2_PERMISSION_KIND(permission.kind);
    let done = SetPermissionStateCompletedHandler::create(Box::new(move |_| {
        let _ = proxy.send_event(UserEvent::PermissionForgotten);
        Ok(())
    }));
    unsafe {
        profile.SetPermissionState(kind, &site, COREWEBVIEW2_PERMISSION_STATE_DEFAULT, &done)
    }
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

fn profile(view: &WebView) -> windows::core::Result<ICoreWebView2Profile4> {
    unsafe { view.webview().cast::<ICoreWebView2_13>()?.Profile()?.cast() }
}

fn permission_name(kind: COREWEBVIEW2_PERMISSION_KIND) -> &'static str {
    match kind {
        COREWEBVIEW2_PERMISSION_KIND_CAMERA => "Camera",
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => "Microphone",
        COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => "Location",
        NOTIFICATIONS => "Notifications",
        COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => "Read the clipboard",
        COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS => "Several downloads at once",
        COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE => "Change files",
        COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS => "Motion and light sensors",
        COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY => "Play sound by itself",
        COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS => "See installed fonts",
        COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES => "Music devices",
        COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT => "See your screens",
        _ => "Something else",
    }
}

/// Questions about downloads one tab may have waiting. More are refused.
const MOST_QUESTIONS: usize = 3;
static NEXT_DOWNLOAD: AtomicU32 = AtomicU32::new(1);

/// The kinds of request we check, with the names filter rules use for them.
/// Anything not listed, such as fonts and subtitles, is let through unchecked.
const CHECKED: [(COREWEBVIEW2_WEB_RESOURCE_CONTEXT, &str); 10] = [
    (DOCUMENT, "subdocument"),
    (SCRIPT, "script"),
    (IMAGE, "image"),
    (STYLESHEET, "stylesheet"),
    (XHR, "xmlhttprequest"),
    (FETCH, "xmlhttprequest"),
    (PING, "ping"),
    (WEBSOCKET, "websocket"),
    (MEDIA, "media"),
    (OTHER, "other"),
];

/// Asks `shields` about everything a page loads, and answers blocked requests
/// with an empty 403 response so they never reach the network.
pub fn hook_blocker(
    view: &WebView,
    tab: TabId,
    proxy: Sender,
    shields: Rc<Shields>,
    notes: Rc<PageNotes>,
) -> wry::Result<()> {
    let core = view.webview();
    let environment = view.environment();
    let mut token = Default::default();

    // The address being opened in the tab itself. It must never be blocked, and
    // WebView2 reports it as a DOCUMENT, the same as an advert's iframe.
    let opening = Rc::new(RefCell::new(String::new()));
    let address = opening.clone();
    let rules = shields.clone();
    let scripts = Rc::new(RefCell::new(Vec::new()));
    let page = notes.clone();
    let once = Rc::new(RefCell::new(Vec::new()));
    let used = once.clone();
    // The last address cleaned, and when, in case a site insists on its codes.
    let cleaned = RefCell::new((String::new(), Instant::now()));
    let on_navigation = NavigationStartingEventHandler::create(Box::new(move |core, args| {
        let (Some(core), Some(args)) = (core, args) else {
            return Ok(());
        };
        let mut url = PWSTR::null();
        unsafe { args.Uri(&mut url)? };
        let url = take_pwstr(url);
        address.replace(url.clone());
        // This cannot wait for `App::handle`: the script must be in place before
        // the new page starts.
        let mut script = rules.site_script(&url);
        if rules.is_on(&url) {
            script.insert_str(0, PRIVACY_JS);
        }
        swap_page_scripts(&core, &scripts, &script)?;
        if url != "about:blank" {
            page.posted.set(false);
            if let Some(first) = page.first_script.take() {
                add_script(&core, &first, true, &once)?;
            }
        }
        Ok(())
    }));

    // The page has started, so a script meant only for it has run. Waiting for
    // the next page to begin would be too late: that page would run it as well.
    let on_started = ContentLoadingEventHandler::create(Box::new(move |core, _| match core {
        Some(core) => remove_scripts(&core, &used),
        None => Ok(()),
    }));

    let on_request = WebResourceRequestedEventHandler::create(Box::new(move |core, args| {
        let (Some(core), Some(args)) = (core, args) else {
            return Ok(());
        };
        let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
        unsafe { args.ResourceContext(&mut context)? };
        let mut url = PWSTR::null();
        let mut page = PWSTR::null();
        let request = unsafe { args.Request()? };
        unsafe {
            request.Uri(&mut url)?;
            core.Source(&mut page)?;
        }
        let (url, page) = (take_pwstr(url), take_pwstr(page));
        let is_page = context == DOCUMENT && same_address(&url, &opening.borrow());
        let protected = shields.is_on(if is_page { &url } else { &page });
        if protected {
            // Asks the site not to sell or share what it learns about the user.
            unsafe { request.Headers()?.SetHeader(w!("Sec-GPC"), w!("1"))? };
        }
        let Some((_, kind)) = CHECKED.iter().find(|(c, _)| *c == context) else {
            return Ok(());
        };
        if is_page {
            let mut method = PWSTR::null();
            unsafe { request.Method(&mut method)? };
            if take_pwstr(method) != "GET" {
                notes.posted.set(true);
            } else if protected && let Some(clean) = address::without_tracking(&url) {
                let mut last = cleaned.borrow_mut();
                if last.0 != clean || last.1.elapsed() > Duration::from_secs(10) {
                    // Redirected, not opened by us. The engine must still know
                    // which site the link was on, or it would send that site's
                    // visitors along with cookies meant only for typed addresses.
                    let to = HSTRING::from(format!("Location: {clean}"));
                    let answer = unsafe {
                        environment.CreateWebResourceResponse(None, 307, w!("Cleaned"), &to)?
                    };
                    unsafe { args.SetResponse(&answer)? };
                    *last = (clean, Instant::now());
                }
            }
            return Ok(());
        }
        if shields.should_block(&url, &page, kind) {
            unsafe {
                let response =
                    environment.CreateWebResourceResponse(None, 403, w!("Blocked"), w!(""))?;
                args.SetResponse(&response)?;
            }
            let _ = proxy.send_event(UserEvent::Blocked { tab });
        }
        Ok(())
    }));

    (|| unsafe {
        core.add_NavigationStarting(&on_navigation, &mut token)?;
        core.add_ContentLoading(&on_started, &mut token)?;
        core.add_WebResourceRequested(&on_request, &mut token)?;
        // The newer call also covers iframes from other sites, where most ads
        // live. Older WebView2 versions only have the basic one.
        watch_requests(&core)
    })()
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Has every request reported to the handler in `hook_blocker`.
fn watch_requests(core: &ICoreWebView2) -> windows::core::Result<()> {
    // Asking for ALL matters: with one filter per kind, requests made inside
    // iframes from other sites were not reported.
    let everything = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
    unsafe {
        match core.cast::<ICoreWebView2_22>() {
            Ok(core) => {
                let all = COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL;
                // Asking twice does nothing, so take back what was asked before.
                let _ = core.RemoveWebResourceRequestedFilterWithRequestSourceKinds(
                    w!("*"),
                    everything,
                    all,
                );
                core.AddWebResourceRequestedFilterWithRequestSourceKinds(w!("*"), everything, all)
            }
            Err(_) => core.AddWebResourceRequestedFilter(w!("*"), everything),
        }
    }
}

/// Calls one of the engine's developer tools. `then` gets the answer, or null.
fn call_tool(
    core: &ICoreWebView2,
    method: &str,
    input: serde_json::Value,
    then: impl FnOnce(serde_json::Value) + 'static,
) -> windows::core::Result<()> {
    let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, answer| {
        then(serde_json::from_str(&answer).unwrap_or_default());
        Ok(())
    }));
    let (method, input) = (HSTRING::from(method), HSTRING::from(input.to_string()));
    unsafe { core.CallDevToolsProtocolMethod(&method, &input, &done) }
}

/// Our own scripts run beside the page in this world. They share the page's
/// contents but not its variables.
const OUR_WORLD: &str = "quoll";

/// The engine's names for scripts we have added, so they can be removed.
type Added = Rc<RefCell<Vec<String>>>;

/// Replaces the scripts that run before a page's own: one inside the page for
/// the filter rules, and one beside it. This uses the engine's developer tools,
/// because WebView2's own call for this is confirmed only after the new page has
/// started, which is too late for the first visit to a site.
fn swap_page_scripts(
    core: &ICoreWebView2,
    added: &Added,
    rules: &str,
) -> windows::core::Result<()> {
    remove_scripts(core, added)?;
    // Without this the engine accepts the scripts and never runs them.
    call_tool(core, "Page.enable", json!({}), |_| ())?;
    add_script(core, TOUCHED_JS, true, added)?;
    if !rules.is_empty() {
        add_script(core, rules, false, added)?;
    }
    Ok(())
}

fn add_script(
    core: &ICoreWebView2,
    script: &str,
    beside: bool,
    added: &Added,
) -> windows::core::Result<()> {
    let mut input = json!({ "source": script });
    if beside {
        input["worldName"] = OUR_WORLD.into();
    }
    let added = added.clone();
    let method = "Page.addScriptToEvaluateOnNewDocument";
    call_tool(core, method, input, move |answer| {
        if let Some(id) = answer["identifier"].as_str() {
            added.borrow_mut().push(id.to_string());
        }
    })
}

fn remove_scripts(core: &ICoreWebView2, added: &Added) -> windows::core::Result<()> {
    for id in added.take() {
        let method = "Page.removeScriptToEvaluateOnNewDocument";
        call_tool(core, method, json!({ "identifier": id }), |_| ())?;
    }
    Ok(())
}

/// Runs `script` beside the page, in the same world as our other scripts, and
/// reports the text it returns, or an empty one if anything goes wrong.
pub fn ask_beside(
    view: &WebView,
    script: String,
    then: impl FnOnce(String) + 'static,
) -> wry::Result<()> {
    beside(&view.webview(), script, then).map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

fn beside(
    core: &ICoreWebView2,
    script: String,
    then: impl FnOnce(String) + 'static,
) -> windows::core::Result<()> {
    let (first, second) = (core.clone(), core.clone());
    // The answers must arrive even if a step fails, so failures become null.
    call_tool(core, "Page.getFrameTree", json!({}), move |tree| {
        let frame = &tree["frameTree"]["frame"]["id"];
        // This finds the world that is already there, by its name.
        let world = json!({ "frameId": frame, "worldName": OUR_WORLD });
        let _ = call_tool(&first, "Page.createIsolatedWorld", world, move |world| {
            let input = json!({
                "expression": script,
                "contextId": world["executionContextId"],
                "returnByValue": true,
                "awaitPromise": true,
            });
            let _ = call_tool(&second, "Runtime.evaluate", input, move |answer| {
                then(answer["result"]["value"].as_str().unwrap_or("").to_owned());
            });
        });
    })
}

/// Reports the page's icon. With `any`, that may be the engine's own small one if
/// the page has nothing better.
fn send_icon(core: &ICoreWebView2, tab: TabId, p: Sender, any: bool) -> windows::core::Result<()> {
    let mut page = PWSTR::null();
    unsafe { core.Source(&mut page)? };
    let page = take_pwstr(page);
    let small = core.clone();
    sharp_icon(core, move |png| {
        if let Some(png) = png {
            let _ = p.send_event(UserEvent::Icon { tab, page, png });
        } else if any && let Ok(core) = small.cast::<ICoreWebView2_15>() {
            let done = GetFaviconCompletedHandler::create(Box::new(move |_, picture| {
                if let Some(png) = picture.and_then(|picture| read_all(&picture)) {
                    let _ = p.send_event(UserEvent::Icon { tab, page, png });
                }
                Ok(())
            }));
            // The engine draws the picture anew, so this is never the site's own file.
            let _ = unsafe { core.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, &done) };
        }
    });
    Ok(())
}

/// Finds a bigger icon than the engine gives, as a PNG picture.
fn sharp_icon(core: &ICoreWebView2, then: impl FnOnce(Option<Vec<u8>>) + 'static) {
    let next = core.clone();
    let _ = beside(core, ICON_FIND_JS.into(), move |found| {
        let urls: Vec<String> = serde_json::from_str(&found).unwrap_or_default();
        let last = next.clone();
        load_files(next, urls, Vec::new(), move |files| {
            if files.is_empty() {
                return then(None);
            }
            let files: Vec<_> = files.iter().map(|f| BASE64_STANDARD.encode(f)).collect();
            let script = format!("{}({})", ICON_DRAW_JS.trim_end(), json!(files));
            let _ = beside(&last, script, move |png| {
                // This comes from a website, so it has to look right.
                let fits = |png: &Vec<u8>| {
                    png.len() < LARGEST_ICON
                        && png_width(png).is_some_and(|width| (17..=96).contains(&width))
                };
                then(BASE64_STANDARD.decode(png).ok().filter(fits));
            });
        });
    });
}

/// Loads files the way the page would, but without cookies, one after another.
/// Leaves out what cannot be loaded.
fn load_files(
    core: ICoreWebView2,
    mut urls: Vec<String>,
    mut files: Vec<Vec<u8>>,
    then: impl FnOnce(Vec<Vec<u8>>) + 'static,
) {
    if urls.is_empty() {
        return then(files);
    }
    let url = urls.remove(0);
    if let Some((_, data)) = url
        .split_once(";base64,")
        .filter(|_| url.starts_with("data:"))
    {
        files.extend(BASE64_STANDARD.decode(data));
        return load_files(core, urls, files, then);
    }
    let (first, second) = (core.clone(), core.clone());
    let _ = call_tool(&core, "Page.getFrameTree", json!({}), move |tree| {
        let input = json!({
            "frameId": tree["frameTree"]["frame"]["id"],
            "url": url,
            "options": { "disableCache": false, "includeCredentials": false },
        });
        let _ = call_tool(
            &first,
            "Network.loadNetworkResource",
            input,
            move |answer| {
                let stream = answer["resource"]["stream"].as_str().map(str::to_owned);
                let Some(stream) = stream else {
                    return load_files(second, urls, files, then);
                };
                read_stream(second.clone(), stream, Vec::new(), move |file| {
                    files.extend(file);
                    load_files(second, urls, files, then);
                });
            },
        );
    });
}

fn read_stream(
    core: ICoreWebView2,
    stream: String,
    mut bytes: Vec<u8>,
    then: impl FnOnce(Option<Vec<u8>>) + 'static,
) {
    let next = core.clone();
    let input = json!({ "handle": stream, "size": LARGEST_ICON });
    let _ = call_tool(&core, "IO.read", input, move |part| {
        let data = part["data"].as_str().unwrap_or("");
        let more = if part["base64Encoded"] == true {
            BASE64_STANDARD.decode(data).unwrap_or_default()
        } else {
            data.as_bytes().to_vec()
        };
        let ended = part["eof"] != false || more.is_empty();
        bytes.extend(more);
        if !ended && bytes.len() < LARGEST_ICON_FILE {
            return read_stream(next, stream, bytes, then);
        }
        let _ = call_tool(&next, "IO.close", json!({ "handle": stream }), |_| {});
        then(ended.then_some(bytes));
    });
}

/// Finds out if the page has a live call. The page cannot be asked directly, so
/// the engine is asked for its connections. Calls inside frames are not found.
pub fn check_call(view: &WebView, tab: TabId, proxy: Sender) -> wry::Result<()> {
    const LIVE: &str = "function() { return this.some(c => c.connectionState === 'connected'); }";
    let core = view.webview();
    let (second, third) = (core.clone(), core.clone());
    let kind = json!({ "expression": "RTCPeerConnection.prototype", "objectGroup": "quoll" });
    // The answers must arrive even if a step fails, so failures become null.
    call_tool(&core, "Runtime.evaluate", kind, move |kind| {
        let all =
            json!({ "prototypeObjectId": kind["result"]["objectId"], "objectGroup": "quoll" });
        let _ = call_tool(&second, "Runtime.queryObjects", all, move |found| {
            let input = json!({
                "objectId": found["objects"]["objectId"],
                "functionDeclaration": LIVE,
                "returnByValue": true,
            });
            let last = third.clone();
            let _ = call_tool(&third, "Runtime.callFunctionOn", input, move |answer| {
                let in_call = answer["result"]["value"] == true;
                let _ = proxy.send_event(UserEvent::CallChecked { tab, in_call });
                // Or the engine would keep these objects in memory for us.
                let group = json!({ "objectGroup": "quoll" });
                let _ = call_tool(&last, "Runtime.releaseObjectGroup", group, |_| {});
            });
        });
    })
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Asks the engine to pause a hidden page and give back memory. The page keeps
/// its form text and scroll position, and wakes when it is shown again.
pub fn sleep(view: &WebView, tab: TabId, proxy: Sender) -> wry::Result<()> {
    let done = TrySuspendCompletedHandler::create(Box::new(move |_, slept| {
        if slept {
            let _ = proxy.send_event(UserEvent::Slept { tab });
        }
        Ok(())
    }));
    (|| unsafe { view.webview().cast::<ICoreWebView2_3>()?.TrySuspend(&done) })()
        .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Asks for the pages behind this one in the tab's history.
pub fn ask_history(view: &WebView, tab: TabId, proxy: Sender) -> wry::Result<()> {
    let method = "Page.getNavigationHistory";
    call_tool(&view.webview(), method, json!({}), move |answer| {
        let here = answer["currentIndex"].as_u64().unwrap_or(0) as usize;
        let entries = answer["entries"].as_array().into_iter().flatten();
        let earlier = entries
            .take(here)
            .filter_map(|entry| entry["url"].as_str())
            .filter(|url| crate::address::is_web_url(url))
            .map(str::to_owned)
            .collect();
        let _ = proxy.send_event(UserEvent::PageHistory { tab, earlier });
    })
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

pub fn is_playing_audio(view: &WebView) -> bool {
    let mut playing = BOOL::default();
    let asked = (|| unsafe {
        let core = view.webview().cast::<ICoreWebView2_8>()?;
        core.IsDocumentPlayingAudio(&mut playing)
    })();
    asked.is_ok() && playing.as_bool()
}

pub fn set_muted(view: &WebView, muted: bool) -> wry::Result<()> {
    (|| unsafe { view.webview().cast::<ICoreWebView2_8>()?.SetIsMuted(muted) })()
        .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Light or dark, for the page as well. Shared by all views with the same profile.
pub fn set_look(view: &WebView, look: Look) -> wry::Result<()> {
    view.set_theme(match look {
        Look::Windows => wry::Theme::Auto,
        Look::Light => wry::Theme::Light,
        Look::Dark => wry::Theme::Dark,
    })
}

pub fn zoom(view: &WebView) -> f64 {
    let mut factor = 1.0;
    let _ = unsafe { view.controller().ZoomFactor(&mut factor) };
    factor
}

/// Opens the engine's own search box, the one Ctrl+F gives.
pub fn find_in_page(view: &WebView) -> wry::Result<()> {
    (|| unsafe {
        let options = view
            .environment()
            .cast::<ICoreWebView2Environment15>()?
            .CreateFindOptions()?;
        let find = view.webview().cast::<ICoreWebView2_28>()?.Find()?;
        let done = FindStartCompletedHandler::create(Box::new(|_| Ok(())));
        find.Start(&options, &done)
    })()
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

pub fn print(view: &WebView) -> wry::Result<()> {
    (|| unsafe {
        view.webview()
            .cast::<ICoreWebView2_16>()?
            .ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER)
    })()
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Windows only lets the user choose, so this opens Quoll's page in its settings.
pub fn choose_default_browser() {
    let page = "ms-settings:defaultapps?registeredAppUser=Quoll";
    if let Err(error) = std::process::Command::new("explorer.exe").arg(page).spawn() {
        eprintln!("could not open the Windows settings: {error}");
    }
}

/// Cuts a web view down to two rectangles (left, top, width, height), so the page
/// shows beside the menu. `None` makes it whole again.
pub fn set_shape(view: &WebView, parts: Option<[[i32; 4]; 2]>) {
    let mut window = HWND::default();
    unsafe {
        if view.controller().ParentWindow(&mut window).is_err() {
            return;
        }
        let shape = parts.map(|parts| {
            let [whole, part] = parts.map(|[x, y, w, h]| CreateRectRgn(x, y, x + w, y + h));
            CombineRgn(Some(whole), Some(whole), Some(part), RGN_OR);
            let _ = DeleteObject(part.into());
            whole
        });
        // Windows owns the shape from here on.
        SetWindowRgn(window, shape, true);
    }
}

/// Whether this is the window being used. tao's `is_focused` says no while one of
/// the web views in it has the keyboard.
pub fn is_active(window: &Window) -> bool {
    unsafe { GetActiveWindow() }.0 as isize == window.hwnd()
}

/// Whether this window is the one the user sees at a place on the screen.
pub fn is_at(window: &Window, x: i32, y: i32) -> bool {
    let seen = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
    seen.0 as isize == window.hwnd()
}

const LINK_CLASS: PCWSTR = w!("QuollLinks");
const LINK_MESSAGE: usize = 0x5155_4f4c;
const LONGEST_LINK: usize = 32_768;

thread_local! {
    static LISTENING: RefCell<Option<Sender>> = const { RefCell::new(None) };
}

/// Hears from copies of Quoll that were started after this one.
pub struct Listener(HWND);

impl Listener {
    pub fn new(proxy: Sender) -> Option<Self> {
        LISTENING.set(Some(proxy));
        let made = (|| unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(hear),
                hInstance: instance,
                lpszClassName: LINK_CLASS,
                ..Default::default()
            };
            RegisterClassW(&class);
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                LINK_CLASS,
                &HSTRING::from(data_dir().as_path()),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                None,
            )
        })();
        made.ok().map(Self)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

extern "system" fn hear(window: HWND, message: u32, from: WPARAM, data: LPARAM) -> LRESULT {
    if message != WM_COPYDATA {
        return unsafe { DefWindowProcW(window, message, from, data) };
    }
    // Any program can send this, so the text is only ever treated as an address.
    let link = unsafe {
        let Some(sent) = (data.0 as *const COPYDATASTRUCT).as_ref() else {
            return LRESULT(0);
        };
        let size = sent.cbData as usize;
        if sent.dwData != LINK_MESSAGE || size > LONGEST_LINK {
            return LRESULT(0);
        }
        if size == 0 || sent.lpData.is_null() {
            None
        } else {
            let bytes = std::slice::from_raw_parts(sent.lpData.cast::<u8>(), size);
            std::str::from_utf8(bytes).ok().map(str::to_owned)
        }
    };
    LISTENING.with_borrow(|proxy| {
        if let Some(proxy) = proxy {
            let _ = proxy.send_event(UserEvent::StartedAgain { link });
        }
    });
    LRESULT(1)
}

/// Hands a link to a Quoll that is already open with the same data, and brings it
/// forward. Returns `false` if there is none.
pub fn pass_on(link: Option<&str>) -> bool {
    let link = link.unwrap_or_default();
    let name = HSTRING::from(data_dir().as_path());
    unsafe {
        let Ok(window) = FindWindowExW(Some(HWND_MESSAGE), None, LINK_CLASS, &name) else {
            return false;
        };
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        // Only the program the user just started may let another come forward.
        let _ = AllowSetForegroundWindow(process);
        let data = COPYDATASTRUCT {
            dwData: LINK_MESSAGE,
            cbData: link.len() as u32,
            lpData: link.as_ptr().cast_mut().cast(),
        };
        let mut heard = 0;
        SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM((&raw const data) as isize),
            SMTO_ABORTIFHUNG,
            5000,
            Some(&mut heard),
        );
        heard == 1
    }
}

/// Puts a web view above the others where they overlap.
pub fn bring_to_front(view: &WebView) {
    let mut window = HWND::default();
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    unsafe {
        if view.controller().ParentWindow(&mut window).is_ok() {
            let _ = SetWindowPos(window, Some(HWND_TOP), 0, 0, 0, 0, flags);
        }
    }
}

/// Clears the engine's own list of visited pages and downloads. With `sites`,
/// also everything websites have stored, which signs the user out of them.
pub fn clear_data(view: &WebView, sites: bool) -> wry::Result<()> {
    let mut kinds = DATA_HISTORY | DATA_DOWNLOADS;
    if sites {
        kinds = DATA_SITES | DATA_CACHE;
    }
    let done = ClearBrowsingDataCompletedHandler::create(Box::new(|_| Ok(())));
    (|| unsafe {
        view.webview()
            .cast::<ICoreWebView2_13>()?
            .Profile()?
            .cast::<ICoreWebView2Profile2>()?
            .ClearBrowsingData(kinds, &done)
    })()
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Reloads without the cache. Scripts the engine still has in memory are used
/// again without asking us, so a normal reload would keep the old ads.
pub fn hard_reload(view: &WebView) -> wry::Result<()> {
    let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
    unsafe {
        view.webview().CallDevToolsProtocolMethod(
            w!("Page.reload"),
            w!(r#"{"ignoreCache":true}"#),
            &done,
        )
    }
    .map_err(webview2_com::Error::WindowsError)?;
    Ok(())
}

/// Compares two addresses, ignoring http/https (the engine may upgrade it) and
/// the `#part`, which is never sent.
fn same_address(a: &str, b: &str) -> bool {
    fn bare(url: &str) -> &str {
        let url = url.split('#').next().unwrap_or(url);
        url.split_once("://").map_or(url, |(_, rest)| rest)
    }
    bare(a) == bare(b)
}

/// Gives a window the icon that `build.rs` put in the program, in the very sizes
/// this screen shows, so that Windows does not have to stretch it.
pub fn set_icons(window: &Window) {
    let icon = |size: f64| {
        let size = (size * window.scale_factor()).round() as u32;
        Icon::from_resource(1, Some((size, size).into())).ok()
    };
    window.set_window_icon(icon(16.0));
    window.set_taskbar_icon(icon(24.0));
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Quoll")
}

/// Connects to another program's named pipe. Windows would normally let that
/// program act as the user. This only lets it see who the user is.
pub fn open_pipe(name: &str) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION.0)
        .open(name)
}

/// Release builds have no console, so start-up errors need a message box.
pub fn show_error(message: &str) {
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("Quoll"),
            MB_OK | MB_ICONERROR,
        )
    };
}
