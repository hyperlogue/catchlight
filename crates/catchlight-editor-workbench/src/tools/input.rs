//! The viewport's input, as a UI toolkit forwards it.
//!
//! Every position is in the viewport's logical pixels from its top-left
//! corner, Y down.

use catchlight_core::Vec2;

pub use super::camera::WheelUnit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Primary,
    Middle,
    Secondary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    /// The platform's command modifier: Command on macOS, Control elsewhere.
    pub command: bool,
}

impl Modifiers {
    pub const NONE: Self = Self {
        shift: false,
        alt: false,
        command: false,
    };
    pub const SHIFT: Self = Self {
        shift: true,
        alt: false,
        command: false,
    };
    pub const COMMAND: Self = Self {
        shift: false,
        alt: false,
        command: true,
    };
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerEvent {
    pub position: Vec2,
    /// The button pressed or released; on a move, any.
    pub button: Button,
    pub modifiers: Modifiers,
}

impl PointerEvent {
    #[must_use]
    pub const fn primary(position: Vec2) -> Self {
        Self {
            position,
            button: Button::Primary,
            modifiers: Modifiers::NONE,
        }
    }

    #[must_use]
    pub const fn with_button(self, button: Button) -> Self {
        Self { button, ..self }
    }

    #[must_use]
    pub const fn with_modifiers(self, modifiers: Modifiers) -> Self {
        Self { modifiers, ..self }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WheelEvent {
    pub position: Vec2,
    /// The DOM's sign: positive scrolls down, which shows more world.
    pub delta_y: f32,
    pub unit: WheelUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Space,
    Escape,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Delete,
    Backspace,
    /// A printable key as typed, any case.
    Char(char),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub modifiers: Modifiers,
}

impl KeyEvent {
    #[must_use]
    pub const fn new(key: Key, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }

    #[must_use]
    pub const fn plain(key: Key) -> Self {
        Self::new(key, Modifiers::NONE)
    }
}

/// What the pointer should look like over the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cursor {
    #[default]
    Default,
    Grab,
    Grabbing,
    /// Over a scale handle; every corner uses it, as the web's does.
    ResizeNwse,
    /// Over a mesh vertex that a press would move, or moving one.
    Move,
    /// Where a press adds a vertex, or over a vertex the Connect tool joins.
    Crosshair,
}
