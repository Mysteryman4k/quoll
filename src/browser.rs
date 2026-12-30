//! All of Quoll's windows, and what is not about just one of them.

use super::*;
use tao::dpi::PhysicalSize;

/// Windows closed this shortly before Quoll closes come back with it. So closing
/// them one after the other, as Windows does, loses nothing.
const CLOSED_TOGETHER: Duration = Duration::from_secs(3);

pub struct Browser {
    /// Oldest first. There is always at least one.
    windows: Vec<App>,
    common: Common,
    proxy: EventLoopProxy<Message>,
    /// The window used last. Links from other apps open there.
    front: WindowNumber,
    last_number: WindowNumber,
    /// The tabs as last written to disk.
    saved: Vec<SavedWindow>,
    save_at: Option<Instant>,
    just_closed: Vec<(Instant, SavedWindow)>,
    pub engine_crashed: bool,
}

impl Browser {
    pub fn new(
        target: &EventLoopWindowTarget<Message>,
        proxy: EventLoopProxy<Message>,
    ) -> Result<Self, String> {
        let store = Store::open(&platform::data_dir().join("quoll.db"))
            .or_else(|error| {
                eprintln!("could not open the saved tabs and bookmarks: {error}");
                Store::in_memory()
            })
            .expect("SQLite can always make a database in memory");
        let settings = store.settings();
        let saved = store.tabs().unwrap_or_default();
        let shared = Shared::default();
        shared.notifications.set(settings.notifications);
        shared.updates.store(settings.updates, Ordering::Relaxed);
        shared
            .zooms
            .borrow_mut()
            .extend(store.zooms().unwrap_or_default());

        let rules = Sender::new(proxy.clone(), 0);
        lists::start(platform::data_dir().join("Filters"), move |blocker| {
            let _ = rules.send_event(UserEvent::RulesReady(Box::new(blocker)));
        });
        let updates = Sender::new(proxy.clone(), 0);
        updates::start(
            platform::data_dir(),
            shared.updates.clone(),
            move |version| {
                let _ = updates.send_event(UserEvent::NewVersion(version));
            },
        );

        let mut browser = Self {
            windows: Vec::new(),
            common: Common {
                store: Rc::new(store),
                shields: Rc::new(Shields::new(platform::data_dir().join("shields-off.txt"))),
                shared: Rc::new(shared),
            },
            proxy,
            front: 0,
            last_number: 0,
            saved: saved.clone(),
            save_at: None,
            just_closed: Vec::new(),
            engine_crashed: false,
        };
        for window in to_restore(saved, settings.restore_tabs) {
            browser.add_window(target, None)?.restore_tabs(window);
        }
        Ok(browser)
    }

    /// Makes a window. The caller has to give it a tab right away.
    fn add_window(
        &mut self,
        target: &EventLoopWindowTarget<Message>,
        place: Option<(PhysicalPosition<i32>, PhysicalSize<u32>)>,
    ) -> Result<&mut App, String> {
        let mut builder = WindowBuilder::new()
            .with_title("Quoll")
            .with_inner_size(LogicalSize::new(1200.0, 800.0))
            .with_min_inner_size(LogicalSize::new(480.0, 460.0));
        if let Some((position, size)) = place {
            builder = builder.with_position(position).with_inner_size(size);
        }
        let window = builder.build(target).map_err(|e| e.to_string())?;
        platform::set_icons(&window);
        let host = match self.windows.first() {
            Some(other) => other.host.beside(&window),
            None => platform::Host::new(&window),
        };
        self.last_number += 1;
        let sender = Sender::new(self.proxy.clone(), self.last_number);
        let app = App::new(window, sender, &self.common, host).map_err(|e| e.to_string())?;
        self.front = self.last_number;
        self.windows.push(app);
        Ok(self.windows.last_mut().expect("it was just added"))
    }

    fn position(&self, number: WindowNumber) -> Option<usize> {
        self.windows
            .iter()
            .position(|w| w.sender.window() == number)
    }

    /// Returns `false` when Quoll should close.
    pub fn handle(&mut self, message: Message, target: &EventLoopWindowTarget<Message>) -> bool {
        let to = message.to.load(Ordering::Relaxed);
        if matches!(message.event, UserEvent::Ui(_) | UserEvent::Shortcut(_)) {
            self.front = to;
        }
        match message.event {
            UserEvent::PopupWanted => self.open_popups(target),
            UserEvent::StartedAgain { link } => {
                let front = self.position(self.front).unwrap_or(0);
                self.windows[front].started_again(link);
            }
            UserEvent::NewVersion(version) => {
                self.common.shared.new_version.replace(Some(version));
                self.windows.iter_mut().for_each(App::refresh);
            }
            UserEvent::RulesReady(blocker) => {
                let first = !self.common.shields.is_ready();
                self.common.shields.set_blocker(*blocker);
                self.windows.iter_mut().for_each(|w| w.rules_ready(first));
            }
            UserEvent::DownloadsChanged => {
                self.windows.iter_mut().for_each(App::downloads_changed);
            }
            UserEvent::SavedChanged => {
                let others = self.windows.iter_mut();
                others
                    .filter(|w| w.sender.window() != to)
                    .for_each(App::saved_changed);
            }
            UserEvent::EngineCrashed => {
                self.engine_crashed = true;
                return false;
            }
            UserEvent::Ui(UiCommand::Quit) => {
                let front = self.position(self.front).unwrap_or(0);
                return self.windows[front].ask_to_quit();
            }
            UserEvent::Ui(UiCommand::QuitAnyway) => return false,
            UserEvent::Ui(UiCommand::NewWindow) | UserEvent::Shortcut(Shortcut::NewWindow) => {
                match self.add_window(target, None) {
                    Ok(app) => app.new_tab(),
                    Err(error) => eprintln!("could not open a window: {error}"),
                }
            }
            UserEvent::Ui(UiCommand::MoveTabOut { id, at }) => {
                if let Some(from) = self.position(to) {
                    self.move_tab_out(target, from, id, at);
                }
            }
            event => {
                // The window may have closed while the event was waiting.
                if let Some(index) = self.position(to)
                    && !self.windows[index].handle(event)
                {
                    return self.close_window(index);
                }
            }
        }
        true
    }

    /// Returns `false` when Quoll should close.
    pub fn window_event(&mut self, id: WindowId, event: &WindowEvent) -> bool {
        let has_popup = |w: &&mut App| w.popups.iter().any(|p| p.window.id() == id);
        if let Some(app) = self.windows.iter_mut().find(has_popup) {
            app.popup_event(id, event);
            return true;
        }
        let Some(index) = self.windows.iter().position(|w| w.window.id() == id) else {
            return true; // one that has just closed
        };
        let app = &mut self.windows[index];
        match event {
            WindowEvent::Resized(_) => app.layout(),
            WindowEvent::ScaleFactorChanged { .. } => {
                platform::set_icons(&app.window);
                app.layout();
            }
            // Not if another window has it by now, or the two would keep taking it
            // from each other.
            WindowEvent::Focused(true) if platform::is_active(&app.window) => {
                app.restore_focus();
                self.front = app.sender.window();
            }
            WindowEvent::CloseRequested => return self.close_window(index),
            _ => {}
        }
        true
    }

    /// Closing the last window closes Quoll, which keeps its tabs for next time.
    fn close_window(&mut self, index: usize) -> bool {
        if self.windows.len() == 1 {
            return self.windows[index].ask_to_quit();
        }
        let mut app = self.windows.remove(index);
        self.just_closed
            .retain(|(at, _)| at.elapsed() < CLOSED_TOGETHER);
        self.just_closed.push((Instant::now(), app.tabs_to_save()));
        app.closing();
        drop(app);
        self.save_at = Some(Instant::now());
        true
    }

    fn move_tab_out(
        &mut self,
        target: &EventLoopWindowTarget<Message>,
        from: usize,
        id: TabId,
        at: Option<(f64, f64)>,
    ) {
        let source = &self.windows[from];
        if !source.tabs.iter().any(|t| t.id == id) {
            return;
        }
        let scale = source.window.scale_factor();
        let drop = at.and_then(|(x, y)| {
            let corner = source.window.inner_position().ok()?;
            let (x, y) = ((x * scale) as i32, (y * scale) as i32);
            Some(PhysicalPosition::new(corner.x + x, corner.y + y))
        });
        let onto = drop.and_then(|place| {
            self.windows
                .iter()
                .position(|w| w.sender.window() != source.sender.window() && w.is_strip_at(place))
        });
        let onto = match onto {
            Some(onto) => onto,
            None if source.tabs.len() == 1 => return, // it has a window of its own
            None => {
                // The tab ends up under the mouse.
                let shift = (60.0 * scale) as i32;
                let place = drop.map(|place| {
                    let corner = PhysicalPosition::new(place.x - 2 * shift, place.y - shift);
                    (corner, source.window.inner_size())
                });
                if let Err(error) = self.add_window(target, place) {
                    return eprintln!("could not open a window: {error}");
                }
                self.windows.len() - 1
            }
        };
        if let Some((tab, popups)) = self.windows[from].take_tab(id) {
            self.windows[onto].adopt(tab, popups);
            self.front = self.windows[onto].sender.window();
        }
        if self.windows[from].tabs.is_empty() {
            self.close_window(from);
        }
    }

    /// Makes the pop-up windows that pages are waiting for.
    fn open_popups(&mut self, target: &EventLoopWindowTarget<Message>) {
        for wanted in self.common.shared.popups.take() {
            let has_opener = |w: &&mut App| w.tabs.iter().any(|t| t.id == wanted.opener);
            let Some(app) = self.windows.iter_mut().find(has_opener) else {
                (wanted.answer)(None);
                continue;
            };
            let popup = app.build_popup(target, &wanted);
            (wanted.answer)(popup.as_ref().map(|popup| &popup.view));
            app.popups.extend(popup);
        }
    }

    /// Runs when nothing is waiting. Returns when to look again.
    pub fn idle(&mut self) -> Option<Instant> {
        let mut wake = Vec::new();
        for app in &mut self.windows {
            wake.extend([app.sleep_tabs(), app.measure()]);
            app.draw();
            wake.push(app.prepare_tab());
        }
        let save_at = self.windows.iter().filter_map(|w| w.save_at);
        match save_at.chain(self.save_at).min() {
            Some(time) if time <= Instant::now() => self.save_tabs(Vec::new()),
            later => wake.push(later),
        }
        wake.into_iter().flatten().min()
    }

    /// Saves the tabs one last time, before Quoll closes.
    pub fn finish(&mut self) {
        self.just_closed
            .retain(|(at, _)| at.elapsed() < CLOSED_TOGETHER);
        let closed = std::mem::take(&mut self.just_closed);
        self.save_tabs(closed);
    }

    /// Saves the open tabs, if they have changed. `closed` windows go first.
    fn save_tabs(&mut self, closed: Vec<(Instant, SavedWindow)>) {
        self.save_at = None;
        self.windows.iter_mut().for_each(|w| w.save_at = None);
        let closed = closed.into_iter().map(|(_, window)| window);
        let now: Vec<_> = closed
            .chain(self.windows.iter().map(App::tabs_to_save))
            .filter(|window| !window.tabs.is_empty())
            .collect();
        if now != self.saved {
            match self.common.store.save_tabs(&now) {
                Ok(()) => self.saved = now,
                Err(error) => eprintln!("could not save the open tabs: {error}"),
            }
        }
    }
}

/// The windows to open at the start. Without last time's tabs, there is one with
/// just the pinned ones, showing a blank tab.
fn to_restore(saved: Vec<SavedWindow>, all: bool) -> Vec<SavedWindow> {
    if all && !saved.is_empty() {
        return saved;
    }
    let tabs = saved.into_iter().flat_map(|window| window.tabs);
    vec![SavedWindow {
        tabs: tabs.filter(|tab| tab.pinned).collect(),
        active: usize::MAX,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_tabs_come_back_even_without_the_others() {
        let tab = |name: &str, pinned| SavedTab {
            link: Link {
                url: format!("https://{name}.example/"),
                title: name.into(),
            },
            pinned,
        };
        let window = |tabs, active| SavedWindow { tabs, active };
        let saved = vec![
            window(vec![tab("a", true), tab("b", false)], 1),
            window(vec![tab("c", true)], 0),
        ];
        assert_eq!(to_restore(saved.clone(), true), saved);
        let pinned = vec![window(vec![tab("a", true), tab("c", true)], usize::MAX)];
        assert_eq!(to_restore(saved, false), pinned);
        assert_eq!(
            to_restore(Vec::new(), true),
            [window(Vec::new(), usize::MAX)]
        );
    }
}
