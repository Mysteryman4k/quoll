//! Keyboard shortcuts, kept free of any Windows code so they can be tested.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    NewTab,
    NewPrivateTab,
    NewWindow,
    CloseTab,
    ReopenTab,
    NextTab,
    PreviousTab,
    /// Zero-based position in the tab strip.
    TabAt(usize),
    LastTab,
    FocusAddress,
    ToggleBookmark,
    ShowHistory,
    Reload,
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A letter (upper case) or digit.
    Char(char),
    Tab,
    Left,
    Right,
    F5,
}

pub fn lookup(ctrl: bool, shift: bool, alt: bool, key: Key) -> Option<Shortcut> {
    use Shortcut::*;
    Some(match (ctrl, shift, alt, key) {
        (true, false, false, Key::Char('T')) => NewTab,
        (true, true, false, Key::Char('N')) => NewPrivateTab,
        (true, false, false, Key::Char('N')) => NewWindow,
        (true, false, false, Key::Char('W')) => CloseTab,
        (true, true, false, Key::Char('T')) => ReopenTab,
        (true, false, false, Key::Char('D')) => ToggleBookmark,
        (true, false, false, Key::Char('H')) => ShowHistory,
        (true, false, false, Key::Char('L')) => FocusAddress,
        (false, false, true, Key::Char('D')) => FocusAddress,
        (true, false, false, Key::Tab) => NextTab,
        (true, true, false, Key::Tab) => PreviousTab,
        (true, false, false, Key::Char('9')) => LastTab,
        (true, false, false, Key::Char(c @ '1'..='8')) => TabAt(c as usize - '1' as usize),
        (true, false, false, Key::Char('R')) | (false, false, false, Key::F5) => Reload,
        (false, false, true, Key::Left) => Back,
        (false, false, true, Key::Right) => Forward,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_shortcuts() {
        assert_eq!(
            lookup(true, false, false, Key::Char('T')),
            Some(Shortcut::NewTab)
        );
        assert_eq!(
            lookup(true, true, false, Key::Tab),
            Some(Shortcut::PreviousTab)
        );
        assert_eq!(
            lookup(true, false, false, Key::Char('1')),
            Some(Shortcut::TabAt(0))
        );
        assert_eq!(
            lookup(true, false, false, Key::Char('8')),
            Some(Shortcut::TabAt(7))
        );
        assert_eq!(
            lookup(true, false, false, Key::Char('9')),
            Some(Shortcut::LastTab)
        );
    }

    #[test]
    fn plain_typing_and_altgr_are_left_alone() {
        assert_eq!(lookup(false, false, false, Key::Char('T')), None);
        // AltGr reports Ctrl+Alt, and must still type its character.
        assert_eq!(lookup(true, false, true, Key::Char('L')), None);
        // Ctrl+Shift+R is the engine's own "hard reload".
        assert_eq!(lookup(true, true, false, Key::Char('R')), None);
    }
}
