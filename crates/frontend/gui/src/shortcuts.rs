//! Keyboard shortcuts of the emulator itself.
//!
//! [`SHORTCUTS`] is the only list: the main loop looks key presses up in it and the
//! menus take their labels from it.
//!
//! Computers with a keyboard of their own get every key press, so there the host
//! key takes the place of Ctrl: a shortcut only works while it is held.

use crate::commands::Command;
use crate::window_backend::{key_to_string, Key};

#[derive(Debug, Clone, PartialEq)]
struct Shortcut {
    ctrl: bool,
    shift: bool,
    key: Key,
    command: Command,
}

const fn plain(key: Key, command: Command) -> Shortcut {
    Shortcut {
        ctrl: false,
        shift: false,
        key,
        command,
    }
}

const fn ctrl(key: Key, command: Command) -> Shortcut {
    Shortcut {
        ctrl: true,
        shift: false,
        key,
        command,
    }
}

const fn ctrl_shift(key: Key, command: Command) -> Shortcut {
    Shortcut {
        ctrl: true,
        shift: true,
        key,
        command,
    }
}

static SHORTCUTS: [Shortcut; 28] = [
    ctrl(Key::O, Command::OpenGame),
    ctrl_shift(Key::O, Command::OpenProject),
    ctrl(Key::S, Command::SaveProject),
    ctrl(Key::T, Command::NewTab),
    ctrl(Key::L, Command::Library),
    ctrl(Key::PageDown, Command::NextMachine),
    ctrl(Key::PageUp, Command::PreviousMachine),
    ctrl(Key::R, Command::Reset),
    ctrl(Key::P, Command::PauseResume),
    ctrl_shift(Key::P, Command::CommandPalette),
    ctrl(Key::M, Command::ToggleMute),
    ctrl(Key::B, Command::ToggleSidePanel),
    ctrl(Key::J, Command::ToggleInspector),
    ctrl(Key::Key1, Command::SaveState(1)),
    ctrl(Key::Key2, Command::SaveState(2)),
    ctrl(Key::Key3, Command::SaveState(3)),
    ctrl(Key::Key4, Command::SaveState(4)),
    ctrl(Key::Key5, Command::SaveState(5)),
    ctrl_shift(Key::Key1, Command::LoadState(1)),
    ctrl_shift(Key::Key2, Command::LoadState(2)),
    ctrl_shift(Key::Key3, Command::LoadState(3)),
    ctrl_shift(Key::Key4, Command::LoadState(4)),
    ctrl_shift(Key::Key5, Command::LoadState(5)),
    ctrl(Key::Comma, Command::Settings),
    plain(Key::F1, Command::ShowHelp),
    plain(Key::F4, Command::Screenshot),
    plain(Key::F6, Command::FocusPanels),
    plain(Key::F11, Command::NextFilter),
];

/// The modifiers that are down
#[derive(Debug, Clone, Copy, Default)]
struct Held {
    ctrl: bool,
    shift: bool,
    alt: bool,
    host: bool,
}

impl Held {
    fn read(is_down: impl Fn(Key) -> bool, host: Option<Key>) -> Self {
        // The host key only counts as itself, also when it is a Shift or Alt key.
        let down = |keys: [Key; 2]| keys.into_iter().any(|k| Some(k) != host && is_down(k));
        let host_down = host.is_some_and(&is_down);
        let host_is_ctrl = matches!(host, Some(Key::LeftCtrl | Key::RightCtrl));
        Self {
            ctrl: down([Key::LeftCtrl, Key::RightCtrl]) || host_down && host_is_ctrl,
            shift: down([Key::LeftShift, Key::RightShift]),
            alt: down([Key::LeftAlt, Key::RightAlt]),
            host: host_down,
        }
    }

    fn matches(self, shortcut: &Shortcut, guest_has_keyboard: bool) -> bool {
        // Alt is never part of a shortcut: AltGr is Ctrl+Alt on some systems.
        if self.alt || self.shift != shortcut.shift {
            return false;
        }
        // That is [`next_fullscreen_mode`].
        if self.host && shortcut.key == Key::F11 {
            return false;
        }
        if guest_has_keyboard {
            self.host
        } else {
            self.ctrl == shortcut.ctrl
        }
    }
}

/// The shortcut of the key that was pressed in this frame
pub fn pressed(
    is_down: impl Fn(Key) -> bool,
    is_pressed: impl Fn(Key) -> bool,
    host: Option<Key>,
    guest_has_keyboard: bool,
) -> Option<(Key, Command)> {
    let held = Held::read(is_down, host);
    SHORTCUTS
        .iter()
        .find(|s| is_pressed(s.key) && held.matches(s, guest_has_keyboard))
        .map(|s| (s.key, s.command.clone()))
}

/// Ctrl+F11 goes to the next fullscreen mode, on systems with a keyboard too: it is
/// the way out when nothing but the picture is there. The host key does the same.
pub fn next_fullscreen_mode(
    is_down: impl Fn(Key) -> bool,
    is_pressed: impl Fn(Key) -> bool,
    host: Option<Key>,
) -> bool {
    let held = Held::read(is_down, host);
    is_pressed(Key::F11) && (held.ctrl || held.host) && !held.alt
}

/// The keys that leave a fullscreen with nothing but the picture
pub fn leaves_fullscreen(escape: bool) -> &'static str {
    if escape {
        "Press Esc or Ctrl+F11 to leave fullscreen"
    } else {
        "Press Ctrl+F11 to leave fullscreen"
    }
}

/// The system runs faster as long as this key is held
pub const FAST_FORWARD: Key = Key::Tab;

/// Whether [`FAST_FORWARD`] counts with the other keys that are held. On systems
/// with a keyboard it needs the host key, like the shortcuts.
pub fn fast_forward(
    is_down: impl Fn(Key) -> bool,
    host: Option<Key>,
    guest_has_keyboard: bool,
) -> bool {
    Held::read(is_down, host).matches(
        &plain(FAST_FORWARD, Command::PauseResume),
        guest_has_keyboard,
    )
}

/// Text for a menu, such as "Ctrl+Shift+O". `host` is the name of the host key if it
/// has to be held. Empty if the command cannot be reached from the keyboard.
/// [`Command::Pause`] and [`Command::Resume`] share a key.
pub fn label(command: &Command, host: Option<&str>) -> String {
    let command = match command {
        Command::Pause | Command::Resume => &Command::PauseResume,
        // The first mode of [`next_fullscreen_mode`]
        Command::FullscreenWithGui => return "Ctrl+F11".into(),
        command => command,
    };
    let Some(shortcut) = SHORTCUTS.iter().find(|s| s.command == *command) else {
        return String::new();
    };
    if host.is_some() && shortcut.key == Key::F11 {
        return String::new();
    }
    let key = key_to_string(shortcut.key);
    let modifier = host.or(shortcut.ctrl.then_some("Ctrl"));
    let shift = shortcut.shift.then_some("Shift");
    let parts: Vec<&str> = modifier.into_iter().chain(shift).chain([&*key]).collect();
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// The command of `keys` when the last one is pressed while the others are held
    fn press(keys: &[Key], host: Option<Key>, guest_has_keyboard: bool) -> Option<Command> {
        let last = keys.last();
        pressed(
            |k| keys.contains(&k),
            |k| last == Some(&k),
            host,
            guest_has_keyboard,
        )
        .map(|(_, command)| command)
    }

    #[test]
    fn combinations_and_commands_are_unique() {
        let combinations: HashSet<_> = SHORTCUTS.iter().map(|s| (s.ctrl, s.shift, s.key)).collect();
        assert_eq!(combinations.len(), SHORTCUTS.len());
        for (i, s) in SHORTCUTS.iter().enumerate() {
            assert!(SHORTCUTS[i + 1..].iter().all(|o| o.command != s.command));
            // With the host key instead of Ctrl they must still differ.
            assert!(SHORTCUTS[i + 1..]
                .iter()
                .all(|o| (o.shift, o.key) != (s.shift, s.key)));
        }
    }

    #[test]
    fn fast_forward_leaves_other_uses_of_tab_alone() {
        let host = Some(Key::RightCtrl);
        let fast = |held: &[Key], guest_has_keyboard| {
            fast_forward(|key| held.contains(&key), host, guest_has_keyboard)
        };
        assert!(fast(&[Key::Tab], false));
        assert!(!fast(&[Key::Tab, Key::LeftAlt], false));
        assert!(!fast(&[Key::Tab], true));
        assert!(fast(&[Key::Tab, Key::RightCtrl], true));
    }

    #[test]
    fn modifiers_must_match() {
        let host = Some(Key::RightCtrl);
        for (keys, command) in [
            (&[Key::LeftCtrl, Key::O][..], Some(Command::OpenGame)),
            (&[Key::RightCtrl, Key::O], Some(Command::OpenGame)),
            (
                &[Key::LeftCtrl, Key::RightShift, Key::O],
                Some(Command::OpenProject),
            ),
            (&[Key::F4], Some(Command::Screenshot)),
            (&[Key::F11], Some(Command::NextFilter)),
            (&[Key::O], None),
            (&[Key::LeftShift, Key::Key1], None),
            (&[Key::LeftCtrl, Key::RightAlt, Key::Key2], None),
            (&[Key::LeftAlt, Key::F4], None),
            (&[Key::RightCtrl, Key::F11], None),
        ] {
            assert_eq!(press(keys, host, false), command, "{keys:?}");
        }
    }

    #[test]
    fn fullscreen_has_a_key_on_every_keyboard() {
        let press = |keys: &[Key], host| {
            next_fullscreen_mode(|k| keys.contains(&k), |k| keys.last() == Some(&k), host)
        };
        for host in [Some(Key::RightCtrl), Some(Key::RightAlt), None] {
            // Many laptops have only the left one
            assert!(press(&[Key::LeftCtrl, Key::F11], host));
            assert!(press(&[Key::RightCtrl, Key::F11], host));
            assert!(!press(&[Key::F11], host));
            assert!(!press(&[Key::LeftCtrl, Key::LeftAlt, Key::F11], host));
        }
        assert!(press(&[Key::RightAlt, Key::F11], Some(Key::RightAlt)));
    }

    #[test]
    fn a_guest_with_a_keyboard_keeps_its_keys() {
        for host in [Key::RightCtrl, Key::RightAlt, Key::RightShift] {
            for (keys, command) in [
                (&[Key::LeftCtrl, Key::S][..], None),
                (&[Key::F1], None),
                (&[Key::F11], None),
                (&[host, Key::F11], None),
                (&[host, Key::F1], Some(Command::ShowHelp)),
                (&[host, Key::S], Some(Command::SaveProject)),
                (&[host, Key::Key3], Some(Command::SaveState(3))),
                (
                    &[host, Key::LeftShift, Key::Key3],
                    Some(Command::LoadState(3)),
                ),
            ] {
                assert_eq!(press(keys, Some(host), true), command, "{keys:?}");
            }
        }
        assert_eq!(press(&[Key::LeftCtrl, Key::S], None, true), None);
    }

    #[test]
    fn labels() {
        assert_eq!(label(&Command::OpenProject, None), "Ctrl+Shift+O");
        assert_eq!(label(&Command::LoadState(2), None), "Ctrl+Shift+2");
        assert_eq!(label(&Command::Screenshot, None), "F4");
        let host = Some("RightCtrl");
        assert_eq!(label(&Command::SaveState(1), host), "RightCtrl+1");
        assert_eq!(label(&Command::ShowHelp, host), "RightCtrl+F1");
        assert_eq!(label(&Command::NextFilter, host), "");
        assert_eq!(label(&Command::FullscreenWithGui, host), "Ctrl+F11");
    }
}
