use std::{path::PathBuf, rc::Rc};

use gtk::prelude::*;
use tao::{platform::unix::WindowExtUnix, window::Window};
use webkit2gtk::WebViewExt;
use wry::{WebView, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

use crate::{
    PageNotes, Permission, Sender, Shared, TabId, UserEvent, address,
    shields::Shields,
    shortcuts::{Key, Shortcut, lookup},
};

pub struct Host {
    fixed: gtk::Fixed,
}

impl Host {
    pub fn new(window: &Window) -> Self {
        let fixed = gtk::Fixed::new();
        window
            .default_vbox()
            .expect("tao windows have a default box")
            .pack_start(&fixed, true, true, 0);
        fixed.show_all();
        Self { fixed }
    }

    pub fn beside(&self, window: &Window) -> Self {
        Self::new(window)
    }

    pub fn adopt(&self, view: &WebView, _window: &Window) -> wry::Result<()> {
        view.reparent(&self.fixed)
    }

    pub fn build(
        &mut self,
        _window: &Window,
        builder: WebViewBuilder,
        _is_ui: bool,
    ) -> wry::Result<WebView> {
        builder.build_gtk(&self.fixed)
    }

    /// The memory display is Windows only for now.
    pub fn memory(&self) -> Option<u64> {
        None
    }
}

pub fn hook_shortcuts(view: &WebView, run: impl Fn(Shortcut) -> bool + 'static) -> wry::Result<()> {
    use gtk::gdk::{ModifierType, keys::constants as k};
    view.webview().connect_key_press_event(move |_, event| {
        let key = match event.keyval() {
            k::Tab | k::ISO_Left_Tab => Key::Tab,
            k::Left => Key::Left,
            k::Right => Key::Right,
            k::F5 => Key::F5,
            other => match other.to_unicode() {
                Some(c) if c.is_ascii_alphanumeric() => Key::Char(c.to_ascii_uppercase()),
                _ => return gtk::glib::Propagation::Proceed,
            },
        };
        let held = |m| event.state().contains(m);
        match lookup(
            held(ModifierType::CONTROL_MASK),
            held(ModifierType::SHIFT_MASK),
            held(ModifierType::MOD1_MASK),
            key,
        ) {
            Some(shortcut) if run(shortcut) => gtk::glib::Propagation::Stop,
            _ => gtk::glib::Propagation::Proceed,
        }
    });
    Ok(())
}

pub fn hook_crash(_ui: &WebView, _proxy: Sender) -> wry::Result<()> {
    Ok(())
}

pub fn hook_focus(_view: &WebView, _tab: Option<TabId>, _proxy: Sender) -> wry::Result<()> {
    Ok(())
}

pub fn hook_page(view: &WebView, tab: TabId, proxy: Sender) -> wry::Result<()> {
    let core = view.webview();
    let p = proxy.clone();
    core.connect_uri_notify(move |core| {
        let url = core.uri().map(|u| u.to_string()).unwrap_or_default();
        let _ = p.send_event(UserEvent::UrlChanged { tab, url });
    });
    let p = proxy.clone();
    core.connect_enter_fullscreen(move |_| {
        let _ = p.send_event(UserEvent::Fullscreen { tab, on: true });
        false
    });
    let p = proxy.clone();
    core.connect_leave_fullscreen(move |_| {
        let _ = p.send_event(UserEvent::Fullscreen { tab, on: false });
        false
    });
    core.connect_close(move |_| {
        let _ = proxy.send_event(UserEvent::PageClosed { tab });
    });
    Ok(())
}

/// Ad blocking is Windows only for now.
pub fn hook_blocker(
    _view: &WebView,
    _tab: TabId,
    _proxy: Sender,
    _shields: Rc<Shields>,
    _notes: Rc<PageNotes>,
) -> wry::Result<()> {
    Ok(())
}

/// Tab sleeping is Windows only for now.
pub fn sleep(_view: &WebView, _tab: TabId, _proxy: Sender) -> wry::Result<()> {
    Ok(())
}

pub fn ask_beside(
    _view: &WebView,
    _script: String,
    then: impl FnOnce(String) + 'static,
) -> wry::Result<()> {
    then(String::new());
    Ok(())
}

pub fn ask_history(_view: &WebView, _tab: TabId, _proxy: Sender) -> wry::Result<()> {
    Ok(())
}

pub fn is_playing_audio(_view: &WebView) -> bool {
    false
}

pub fn set_muted(view: &WebView, muted: bool) -> wry::Result<()> {
    view.webview().set_is_muted(muted);
    Ok(())
}

pub fn set_look(_view: &WebView, _look: crate::store::Look) -> wry::Result<()> {
    Ok(())
}

pub fn zoom(view: &WebView) -> f64 {
    view.webview().zoom_level()
}

pub fn find_in_page(_view: &WebView) -> wry::Result<()> {
    Ok(())
}

pub fn print(view: &WebView) -> wry::Result<()> {
    view.print()
}

pub fn choose_default_browser() {}

pub fn set_shape(_view: &WebView, _parts: Option<[[i32; 4]; 2]>) {}

pub fn is_active(window: &Window) -> bool {
    window.is_focused()
}

/// Dropping a tab on another window is Windows only for now.
pub fn is_at(_window: &Window, _x: i32, _y: i32) -> bool {
    false
}

pub struct Listener;

impl Listener {
    pub fn new(_proxy: Sender) -> Option<Self> {
        None
    }
}

pub fn pass_on(_link: Option<&str>) -> bool {
    false
}

pub fn hard_reload(view: &WebView) -> wry::Result<()> {
    view.webview().reload_bypass_cache();
    Ok(())
}

pub fn check_call(_view: &WebView, tab: TabId, proxy: Sender) -> wry::Result<()> {
    let _ = proxy.send_event(UserEvent::CallChecked {
        tab,
        in_call: false,
    });
    Ok(())
}

/// Every new window becomes a tab here.
pub fn hook_windows(
    view: &WebView,
    tab: TabId,
    proxy: Sender,
    _shared: Rc<Shared>,
) -> wry::Result<()> {
    view.webview().connect_create(move |_, action| {
        let url = action.clone().request().and_then(|request| request.uri());
        if let Some(url) = url.filter(|url| address::is_web_url(url)) {
            let url = url.to_string();
            let _ = proxy.send_event(UserEvent::OpenFromPage { tab, url });
        }
        None
    });
    Ok(())
}

pub fn hook_site(
    _view: &WebView,
    _tab: TabId,
    _proxy: Sender,
    _shared: Rc<Shared>,
) -> wry::Result<()> {
    Ok(())
}

pub fn ask_permissions(_view: &WebView, _proxy: Sender) -> wry::Result<()> {
    Ok(())
}

pub fn forget_permission(
    _view: &WebView,
    _permission: &Permission,
    _proxy: Sender,
) -> wry::Result<()> {
    Ok(())
}

pub fn bring_to_front(_view: &WebView) {}

pub fn clear_data(_view: &WebView, _sites: bool) -> wry::Result<()> {
    Ok(())
}

/// KeePassXC uses a socket on Linux, which is still to do.
pub fn open_pipe(_name: &str) -> std::io::Result<std::fs::File> {
    Err(std::io::ErrorKind::Unsupported.into())
}

pub fn set_icons(_window: &Window) {}

pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir)
        .join("quoll")
}

pub fn show_error(message: &str) {
    eprintln!("Quoll: {message}");
}
