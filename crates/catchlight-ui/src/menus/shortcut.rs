//! Shortcut hints in the platform's own spelling.

use gpui_kit::SharedString;

/// Which spelling a hint uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keys {
    /// Symbols, as macOS menus show them: "⇧ ⌘ Z".
    Mac,
    /// Words, as Linux and Windows menus show them: "Ctrl+Shift+Z".
    Words,
}

impl Keys {
    /// This platform's spelling.
    #[must_use]
    pub const fn native() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Words
        }
    }

    /// Whether this platform writes shortcuts the Mac way, with ⌘ where
    /// others write Ctrl.
    #[must_use]
    pub const fn is_mac() -> bool {
        matches!(Self::native(), Self::Mac)
    }
}

/// A shortcut hint in this platform's spelling from gpui's keystroke
/// syntax, as "cmd-o", where `secondary` also stands for Cmd on macOS and
/// Ctrl elsewhere, as "secondary-shift-z". Chords are separated by spaces.
#[must_use]
pub fn shortcut_hint(keystrokes: &str) -> SharedString {
    format_shortcut(keystrokes, Keys::native()).into()
}

/// The hint for a key binding, as menus show the binding of their action.
#[cfg(not(target_os = "macos"))]
pub fn binding_hint(keystrokes: &[gpui_kit::KeybindingKeystroke]) -> SharedString {
    let keys = Keys::native();
    keystrokes
        .iter()
        .map(|keystroke| {
            let m = keystroke.modifiers();
            let mods = Modifiers {
                control: m.control,
                alt: m.alt,
                shift: m.shift,
                platform: m.platform,
                function: m.function,
                secondary: false,
            };
            format_keys(mods, &keystroke.inner().key, keys)
        })
        .collect::<Vec<_>>()
        .join(" ")
        .into()
}

/// The modifiers held with a key. `secondary` is the command key of each
/// platform: Cmd on macOS and Ctrl elsewhere.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per modifier key, as gpui's own Modifiers"
)]
pub struct Modifiers {
    pub control: bool,
    /// Option on macOS.
    pub alt: bool,
    pub shift: bool,
    /// Cmd on macOS, the Windows or Super key elsewhere.
    pub platform: bool,
    pub function: bool,
    pub secondary: bool,
}

impl Modifiers {
    /// The platform's command key: Cmd on macOS, Ctrl elsewhere.
    #[must_use]
    pub const fn secondary() -> Self {
        Self {
            control: false,
            alt: false,
            shift: false,
            platform: false,
            function: false,
            secondary: true,
        }
    }

    #[must_use]
    pub const fn shift(self, shift: bool) -> Self {
        Self { shift, ..self }
    }

    #[must_use]
    pub const fn alt(self, alt: bool) -> Self {
        Self { alt, ..self }
    }
}

/// `key` held with `mods`, in this platform's spelling: "⇧ ⌘ Z" on macOS,
/// "Ctrl+Shift+Z" elsewhere. `key` is a gpui key name ("escape", "f2",
/// "z") or the text of the key itself ("↑", "Space").
#[must_use]
pub fn shortcut_text(mods: Modifiers, key: &str) -> SharedString {
    format_keys(mods, key, Keys::native()).into()
}

/// `keystrokes` in gpui's syntax, spelled for `keys`.
#[must_use]
pub fn format_shortcut(keystrokes: &str, keys: Keys) -> String {
    keystrokes
        .split_whitespace()
        .map(|stroke| {
            let (mods, key) = parse(stroke);
            format_keys(mods, key, keys)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse(stroke: &str) -> (Modifiers, &str) {
    let mut mods = Modifiers::default();
    let mut rest = stroke;
    // The key itself may be "-", as in "cmd--".
    while let Some((modifier, after)) = rest.split_once('-')
        && !after.is_empty()
    {
        match modifier {
            "ctrl" | "control" => mods.control = true,
            "alt" | "option" => mods.alt = true,
            "shift" => mods.shift = true,
            "cmd" | "super" | "win" | "platform" => mods.platform = true,
            "fn" | "function" => mods.function = true,
            "secondary" => mods.secondary = true,
            _ => break,
        }
        rest = after;
    }
    (mods, rest)
}

/// `key` held with `mods`, spelled for `keys`.
#[must_use]
pub fn format_keys(mut mods: Modifiers, key: &str, keys: Keys) -> String {
    if mods.secondary {
        match keys {
            Keys::Mac => mods.platform = true,
            Keys::Words => mods.control = true,
        }
    }
    let key = key_name(key, keys);
    match keys {
        // macOS orders its modifier symbols ⌃ ⌥ ⇧ ⌘.
        Keys::Mac => {
            let mut parts: Vec<String> = Vec::new();
            for (on, symbol) in [
                (mods.function, "fn"),
                (mods.control, "⌃"),
                (mods.alt, "⌥"),
                (mods.shift, "⇧"),
                (mods.platform, "⌘"),
            ] {
                if on {
                    parts.push(symbol.to_owned());
                }
            }
            parts.push(key);
            parts.join(" ")
        }
        Keys::Words => {
            let mut parts: Vec<String> = Vec::new();
            for (on, word) in [
                (mods.control, "Ctrl"),
                (mods.platform, if cfg!(windows) { "Win" } else { "Super" }),
                (mods.alt, "Alt"),
                (mods.shift, "Shift"),
                (mods.function, "Fn"),
            ] {
                if on {
                    parts.push(word.to_owned());
                }
            }
            parts.push(key);
            parts.join("+")
        }
    }
}

fn key_name(key: &str, keys: Keys) -> String {
    let mac = keys == Keys::Mac;
    let lower = key.to_lowercase();
    let named = match lower.as_str() {
        "esc" => Some(if mac { "⎋" } else { "Esc" }),
        "backspace" => Some(if mac { "⌫" } else { "Backspace" }),
        "delete" => Some(if mac { "⌦" } else { "Del" }),
        "enter" => Some(if mac { "↩" } else { "Enter" }),
        "escape" => Some(if mac { "⎋" } else { "Esc" }),
        "tab" => Some(if mac { "⇥" } else { "Tab" }),
        "space" => Some("Space"),
        "left" => Some("←"),
        "right" => Some("→"),
        "up" => Some("↑"),
        "down" => Some("↓"),
        "home" => Some("Home"),
        "end" => Some("End"),
        "pageup" => Some("PgUp"),
        "pagedown" => Some("PgDn"),
        _ => None,
    };
    match named {
        Some(name) => name.to_owned(),
        None if key.chars().count() == 1 => key.to_uppercase(),
        // Function keys and other names: "f2" is "F2".
        None => {
            let mut chars = key.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_hints_use_symbols_in_the_system_order() {
        assert_eq!(format_shortcut("cmd-o", Keys::Mac), "⌘ O");
        assert_eq!(format_shortcut("secondary-shift-z", Keys::Mac), "⇧ ⌘ Z");
        assert_eq!(
            format_shortcut("shift-ctrl-alt-cmd-k", Keys::Mac),
            "⌃ ⌥ ⇧ ⌘ K"
        );
        assert_eq!(format_shortcut("backspace", Keys::Mac), "⌫");
        assert_eq!(format_shortcut("secondary-enter", Keys::Mac), "⌘ ↩");
    }

    #[test]
    fn other_hints_use_words_joined_by_plus() {
        assert_eq!(format_shortcut("secondary-o", Keys::Words), "Ctrl+O");
        assert_eq!(
            format_shortcut("secondary-shift-z", Keys::Words),
            "Ctrl+Shift+Z"
        );
        assert_eq!(
            format_shortcut("ctrl-alt-delete", Keys::Words),
            "Ctrl+Alt+Del"
        );
        assert_eq!(format_shortcut("f2", Keys::Words), "F2");
        assert_eq!(format_shortcut("shift-f", Keys::Words), "Shift+F");
    }

    #[test]
    fn a_minus_key_and_chords_survive() {
        assert_eq!(format_shortcut("secondary--", Keys::Words), "Ctrl+-");
        assert_eq!(format_shortcut("secondary--", Keys::Mac), "⌘ -");
        assert_eq!(
            format_shortcut("secondary-k secondary-s", Keys::Words),
            "Ctrl+K Ctrl+S"
        );
        assert_eq!(format_shortcut("?", Keys::Mac), "?");
    }

    #[test]
    fn modifiers_and_a_key_spell_for_each_platform() {
        let redo = Modifiers::secondary().shift(true);
        assert_eq!(format_keys(redo, "z", Keys::Mac), "⇧ ⌘ Z");
        assert_eq!(format_keys(redo, "Z", Keys::Words), "Ctrl+Shift+Z");
        assert_eq!(format_keys(Modifiers::default(), "Escape", Keys::Mac), "⎋");
        assert_eq!(
            format_keys(Modifiers::default().shift(true), "↑", Keys::Words),
            "Shift+↑"
        );
        assert_eq!(
            format_keys(Modifiers::default(), "Space", Keys::Mac),
            "Space"
        );
    }
}
