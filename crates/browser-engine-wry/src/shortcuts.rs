//! Cross-platform browser keyboard shortcut definitions and key mapping.

use tao::keyboard::{Key, ModifiersState};

/// Standard desktop browser keyboard shortcut dispatched by the native host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellShortcut {
    /// Open a new tab (`Cmd+T` / `Ctrl+T`).
    NewTab,
    /// Close the active tab (`Cmd+W` / `Ctrl+W`).
    CloseTab,
    /// Focus and select the address bar (`Cmd+L` / `Ctrl+L` / `Alt+D`).
    FocusAddressBar,
    /// Reload the active tab (`Cmd+R` / `Ctrl+R` / `F5`).
    Reload,
    /// Navigate back in the active tab (`Cmd+[` / `Alt+Left`).
    GoBack,
    /// Navigate forward in the active tab (`Cmd+]` / `Alt+Right`).
    GoForward,
    /// Switch to the next tab (`Ctrl+Tab` / `Cmd+Shift+]` / `Cmd+Option+Right` / `Ctrl+PageDown`).
    NextTab,
    /// Switch to the previous tab (`Ctrl+Shift+Tab` / `Cmd+Shift+[` / `Cmd+Option+Left` / `Ctrl+PageUp`).
    PreviousTab,
    /// Switch to a tab by 1-based index (`Cmd+1..=8` / `Ctrl+1..=8`), or last tab (`9`).
    SwitchToTabNumber(u8),
}

/// Platform-agnostic modifier flags for macOS `NSEvent` shortcut matching.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MacModifiers {
    pub command: bool,
    pub shift: bool,
    pub option: bool,
    pub control: bool,
}

/// Maps a macOS key-down event (`charactersIgnoringModifiers`, hardware `keyCode`,
/// and modifier flags) to a [`ShellShortcut`] for shortcuts not handled via `NSMenu`
/// (or where AppKit's key-view loop intercepts `Ctrl+Tab`).
#[cfg(any(target_os = "macos", test))]
pub(crate) fn map_macos_key_event(
    chars: &str,
    key_code: u16,
    mods: MacModifiers,
) -> Option<ShellShortcut> {
    // macOS virtual key codes:
    // 0x30 = Tab, 0x7B = LeftArrow, 0x7C = RightArrow, 0x60 = F5
    const KEY_TAB: u16 = 0x30;
    const KEY_LEFT: u16 = 0x7B;
    const KEY_RIGHT: u16 = 0x7C;
    const KEY_F5: u16 = 0x60;

    if mods.control && !mods.command && !mods.option && (key_code == KEY_TAB || chars == "\t") {
        return Some(if mods.shift {
            ShellShortcut::PreviousTab
        } else {
            ShellShortcut::NextTab
        });
    }

    if mods.command && mods.option && !mods.control && !mods.shift {
        return match key_code {
            KEY_RIGHT => Some(ShellShortcut::NextTab),
            KEY_LEFT => Some(ShellShortcut::PreviousTab),
            _ => None,
        };
    }

    if mods.command && mods.shift && !mods.control && !mods.option {
        return match chars {
            "]" | "}" => Some(ShellShortcut::NextTab),
            "[" | "{" => Some(ShellShortcut::PreviousTab),
            "r" | "R" => Some(ShellShortcut::Reload),
            _ => None,
        };
    }

    if mods.command && !mods.shift && !mods.option && !mods.control {
        if let Some(num) = parse_tab_number(chars) {
            return Some(ShellShortcut::SwitchToTabNumber(num));
        }
    }

    if !mods.command && !mods.shift && !mods.option && !mods.control && key_code == KEY_F5 {
        return Some(ShellShortcut::Reload);
    }

    None
}

/// Maps a `tao` `WindowEvent::KeyboardInput` event to a [`ShellShortcut`].
pub(crate) fn map_window_shortcut(
    is_macos: bool,
    modifiers: ModifiersState,
    key: &Key<'_>,
) -> Option<ShellShortcut> {
    let ctrl = modifiers.control_key();
    let alt = modifiers.alt_key();
    let shift = modifiers.shift_key();
    let cmd = modifiers.super_key();

    if is_macos {
        if ctrl && !cmd && !alt && matches!(key, Key::Tab) {
            return Some(if shift {
                ShellShortcut::PreviousTab
            } else {
                ShellShortcut::NextTab
            });
        }
        if cmd && alt && !ctrl && !shift {
            return match key {
                Key::ArrowRight => Some(ShellShortcut::NextTab),
                Key::ArrowLeft => Some(ShellShortcut::PreviousTab),
                _ => None,
            };
        }
        if cmd && shift && !ctrl && !alt {
            return match key {
                Key::Character("]" | "}") => Some(ShellShortcut::NextTab),
                Key::Character("[" | "{") => Some(ShellShortcut::PreviousTab),
                Key::Character("r" | "R") => Some(ShellShortcut::Reload),
                _ => None,
            };
        }
        if cmd && !ctrl && !alt && !shift {
            return match key {
                Key::Character("t" | "T") => Some(ShellShortcut::NewTab),
                Key::Character("w" | "W") => Some(ShellShortcut::CloseTab),
                Key::Character("l" | "L") => Some(ShellShortcut::FocusAddressBar),
                Key::Character("r" | "R") => Some(ShellShortcut::Reload),
                Key::Character("[") => Some(ShellShortcut::GoBack),
                Key::Character("]") => Some(ShellShortcut::GoForward),
                Key::Character(ch) => parse_tab_number(ch).map(ShellShortcut::SwitchToTabNumber),
                _ => None,
            };
        }
        if !cmd && !ctrl && !alt && !shift && matches!(key, Key::F5) {
            return Some(ShellShortcut::Reload);
        }
        return None;
    }

    // Windows / Linux standard browser shortcuts
    if ctrl && !alt && !cmd {
        if matches!(key, Key::Tab) {
            return Some(if shift {
                ShellShortcut::PreviousTab
            } else {
                ShellShortcut::NextTab
            });
        }
        if !shift {
            return match key {
                Key::Character("t" | "T") => Some(ShellShortcut::NewTab),
                Key::Character("w" | "W") => Some(ShellShortcut::CloseTab),
                Key::Character("l" | "L") => Some(ShellShortcut::FocusAddressBar),
                Key::Character("r" | "R") => Some(ShellShortcut::Reload),
                Key::PageDown => Some(ShellShortcut::NextTab),
                Key::PageUp => Some(ShellShortcut::PreviousTab),
                Key::Character(ch) => parse_tab_number(ch).map(ShellShortcut::SwitchToTabNumber),
                _ => None,
            };
        }
        if matches!(key, Key::Character("r" | "R")) {
            return Some(ShellShortcut::Reload);
        }
        return None;
    }

    if alt && !ctrl && !cmd && !shift {
        return match key {
            Key::Character("d" | "D") => Some(ShellShortcut::FocusAddressBar),
            Key::ArrowLeft => Some(ShellShortcut::GoBack),
            Key::ArrowRight => Some(ShellShortcut::GoForward),
            _ => None,
        };
    }

    if !ctrl && !alt && !cmd && !shift && matches!(key, Key::F5) {
        return Some(ShellShortcut::Reload);
    }

    None
}

fn parse_tab_number(ch: &str) -> Option<u8> {
    match ch {
        "1" => Some(1),
        "2" => Some(2),
        "3" => Some(3),
        "4" => Some(4),
        "5" => Some(5),
        "6" => Some(6),
        "7" => Some(7),
        "8" => Some(8),
        "9" => Some(9),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_macos_window_shortcuts() {
        let cmd = ModifiersState::SUPER;
        let cmd_shift = ModifiersState::SUPER | ModifiersState::SHIFT;
        let cmd_alt = ModifiersState::SUPER | ModifiersState::ALT;
        let ctrl = ModifiersState::CONTROL;
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;

        assert_eq!(
            map_window_shortcut(true, cmd, &Key::Character("t")),
            Some(ShellShortcut::NewTab)
        );
        assert_eq!(
            map_window_shortcut(true, cmd, &Key::Character("w")),
            Some(ShellShortcut::CloseTab)
        );
        assert_eq!(
            map_window_shortcut(true, cmd, &Key::Character("l")),
            Some(ShellShortcut::FocusAddressBar)
        );
        assert_eq!(
            map_window_shortcut(true, cmd, &Key::Character("r")),
            Some(ShellShortcut::Reload)
        );
        assert_eq!(
            map_window_shortcut(true, cmd, &Key::Character("[")),
            Some(ShellShortcut::GoBack)
        );
        assert_eq!(
            map_window_shortcut(true, cmd, &Key::Character("]")),
            Some(ShellShortcut::GoForward)
        );
        assert_eq!(
            map_window_shortcut(true, cmd, &Key::Character("1")),
            Some(ShellShortcut::SwitchToTabNumber(1))
        );
        assert_eq!(
            map_window_shortcut(true, cmd, &Key::Character("9")),
            Some(ShellShortcut::SwitchToTabNumber(9))
        );
        assert_eq!(
            map_window_shortcut(true, cmd_shift, &Key::Character("]")),
            Some(ShellShortcut::NextTab)
        );
        assert_eq!(
            map_window_shortcut(true, cmd_shift, &Key::Character("[")),
            Some(ShellShortcut::PreviousTab)
        );
        assert_eq!(
            map_window_shortcut(true, cmd_alt, &Key::ArrowRight),
            Some(ShellShortcut::NextTab)
        );
        assert_eq!(
            map_window_shortcut(true, cmd_alt, &Key::ArrowLeft),
            Some(ShellShortcut::PreviousTab)
        );
        assert_eq!(
            map_window_shortcut(true, ctrl, &Key::Tab),
            Some(ShellShortcut::NextTab)
        );
        assert_eq!(
            map_window_shortcut(true, ctrl_shift, &Key::Tab),
            Some(ShellShortcut::PreviousTab)
        );
        assert_eq!(
            map_window_shortcut(true, ModifiersState::empty(), &Key::F5),
            Some(ShellShortcut::Reload)
        );
    }

    #[test]
    fn maps_windows_linux_shortcuts() {
        let ctrl = ModifiersState::CONTROL;
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        let alt = ModifiersState::ALT;

        assert_eq!(
            map_window_shortcut(false, ctrl, &Key::Character("t")),
            Some(ShellShortcut::NewTab)
        );
        assert_eq!(
            map_window_shortcut(false, ctrl, &Key::Character("w")),
            Some(ShellShortcut::CloseTab)
        );
        assert_eq!(
            map_window_shortcut(false, ctrl, &Key::Character("l")),
            Some(ShellShortcut::FocusAddressBar)
        );
        assert_eq!(
            map_window_shortcut(false, alt, &Key::Character("d")),
            Some(ShellShortcut::FocusAddressBar)
        );
        assert_eq!(
            map_window_shortcut(false, ctrl, &Key::Character("r")),
            Some(ShellShortcut::Reload)
        );
        assert_eq!(
            map_window_shortcut(false, ModifiersState::empty(), &Key::F5),
            Some(ShellShortcut::Reload)
        );
        assert_eq!(
            map_window_shortcut(false, alt, &Key::ArrowLeft),
            Some(ShellShortcut::GoBack)
        );
        assert_eq!(
            map_window_shortcut(false, alt, &Key::ArrowRight),
            Some(ShellShortcut::GoForward)
        );
        assert_eq!(
            map_window_shortcut(false, ctrl, &Key::Tab),
            Some(ShellShortcut::NextTab)
        );
        assert_eq!(
            map_window_shortcut(false, ctrl_shift, &Key::Tab),
            Some(ShellShortcut::PreviousTab)
        );
        assert_eq!(
            map_window_shortcut(false, ctrl, &Key::PageDown),
            Some(ShellShortcut::NextTab)
        );
        assert_eq!(
            map_window_shortcut(false, ctrl, &Key::PageUp),
            Some(ShellShortcut::PreviousTab)
        );
        assert_eq!(
            map_window_shortcut(false, ctrl, &Key::Character("4")),
            Some(ShellShortcut::SwitchToTabNumber(4))
        );
    }

    #[test]
    fn maps_macos_nsevent_monitor_shortcuts() {
        let cmd = MacModifiers {
            command: true,
            ..Default::default()
        };
        let cmd_shift = MacModifiers {
            command: true,
            shift: true,
            ..Default::default()
        };
        let cmd_opt = MacModifiers {
            command: true,
            option: true,
            ..Default::default()
        };
        let ctrl = MacModifiers {
            control: true,
            ..Default::default()
        };
        let ctrl_shift = MacModifiers {
            control: true,
            shift: true,
            ..Default::default()
        };

        assert_eq!(
            map_macos_key_event("", 0x30, ctrl),
            Some(ShellShortcut::NextTab)
        );
        assert_eq!(
            map_macos_key_event("", 0x30, ctrl_shift),
            Some(ShellShortcut::PreviousTab)
        );
        assert_eq!(
            map_macos_key_event("", 0x7C, cmd_opt),
            Some(ShellShortcut::NextTab)
        );
        assert_eq!(
            map_macos_key_event("", 0x7B, cmd_opt),
            Some(ShellShortcut::PreviousTab)
        );
        assert_eq!(
            map_macos_key_event("}", 0, cmd_shift),
            Some(ShellShortcut::NextTab)
        );
        assert_eq!(
            map_macos_key_event("{", 0, cmd_shift),
            Some(ShellShortcut::PreviousTab)
        );
        assert_eq!(
            map_macos_key_event("3", 0, cmd),
            Some(ShellShortcut::SwitchToTabNumber(3))
        );
        assert_eq!(
            map_macos_key_event("", 0x60, MacModifiers::default()),
            Some(ShellShortcut::Reload)
        );
        // Plain typing must not match
        assert_eq!(map_macos_key_event("a", 0, MacModifiers::default()), None);
    }
}
