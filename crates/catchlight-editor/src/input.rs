//! gpui's input in the workbench's terms, and the workbench's cursor in
//! gpui's.

use catchlight_core::Vec2;
use catchlight_editor_workbench::{
    Button, Cursor, Key, KeyEvent, Modifiers, WheelEvent, WheelUnit,
};
use catchlight_ui::gpui::{self, CursorStyle, Keystroke, MouseButton, Pixels, Point, ScrollDelta};

/// `secondary` is gpui's own reading of the platform's command modifier.
#[must_use]
pub const fn modifiers(modifiers: &gpui::Modifiers, secondary: bool) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        alt: modifiers.alt,
        command: secondary,
    }
}

#[must_use]
pub const fn button(button: MouseButton) -> Option<Button> {
    match button {
        MouseButton::Left => Some(Button::Primary),
        MouseButton::Middle => Some(Button::Middle),
        MouseButton::Right => Some(Button::Secondary),
        MouseButton::Navigate(_) => None,
    }
}

/// A key the viewport takes, with `secondary` as for [`modifiers`].
#[must_use]
pub fn key(keystroke: &Keystroke, secondary: bool) -> Option<KeyEvent> {
    let key = match keystroke.key.as_str() {
        "space" => Key::Space,
        "escape" => Key::Escape,
        "tab" => Key::Tab,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "delete" => Key::Delete,
        "backspace" => Key::Backspace,
        named => {
            // What the key types, so Shift+= arrives as "+"; with the command
            // modifier nothing is typed and the key itself names it.
            let typed = keystroke.key_char.as_deref().filter(|_| !secondary);
            Key::Char(single(typed.unwrap_or(named))?)
        }
    };
    Some(KeyEvent::new(
        key,
        modifiers(&keystroke.modifiers, secondary),
    ))
}

fn single(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

/// A scroll as the wheel zoom reads it: gpui's positive delta scrolls up,
/// the DOM's scrolls down.
#[must_use]
pub fn wheel(position: Vec2, delta: ScrollDelta) -> WheelEvent {
    let (delta_y, unit) = match delta {
        ScrollDelta::Pixels(delta) => (-f32::from(delta.y), WheelUnit::Pixels),
        ScrollDelta::Lines(delta) => (-delta.y, WheelUnit::Lines),
    };
    WheelEvent {
        position,
        delta_y,
        unit,
    }
}

/// `point`, a window position, from the viewport's top-left corner at
/// `origin`, in logical pixels.
#[must_use]
pub fn position(point: Point<Pixels>, origin: Point<Pixels>) -> Vec2 {
    Vec2::new(f32::from(point.x - origin.x), f32::from(point.y - origin.y))
}

/// gpui has no four-way move cursor: the open hand stands in for it, and
/// the closed one while `pressed`, a move in progress.
#[must_use]
pub const fn cursor(cursor: Cursor, pressed: bool) -> CursorStyle {
    match cursor {
        Cursor::Default => CursorStyle::Arrow,
        Cursor::Grab => CursorStyle::OpenHand,
        Cursor::Grabbing => CursorStyle::ClosedHand,
        Cursor::ResizeNwse => CursorStyle::ResizeUpLeftDownRight,
        Cursor::Move if pressed => CursorStyle::ClosedHand,
        Cursor::Move => CursorStyle::OpenHand,
        Cursor::Crosshair => CursorStyle::Crosshair,
    }
}

#[cfg(test)]
mod tests {
    use catchlight_ui::gpui::{point, px};

    use super::*;

    fn stroke(key: &str, key_char: Option<&str>, modifiers: gpui::Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.into(),
            key_char: key_char.map(Into::into),
        }
    }

    #[test]
    fn a_move_closes_the_hand_while_pressed() {
        assert_eq!(cursor(Cursor::Move, false), CursorStyle::OpenHand);
        assert_eq!(cursor(Cursor::Move, true), CursorStyle::ClosedHand);
    }

    #[test]
    fn named_keys_and_typed_characters_reach_the_viewport() {
        let none = gpui::Modifiers::default();
        let shift = gpui::Modifiers {
            shift: true,
            ..none
        };
        assert_eq!(
            key(&stroke("space", Some(" "), none), false),
            Some(KeyEvent::plain(Key::Space))
        );
        assert_eq!(
            key(&stroke("f", Some("f"), none), false),
            Some(KeyEvent::plain(Key::Char('f')))
        );
        assert_eq!(
            key(&stroke("=", Some("+"), shift), false),
            Some(KeyEvent::new(Key::Char('+'), Modifiers::SHIFT))
        );
        assert_eq!(key(&stroke("f12", None, none), false), None);
    }

    #[test]
    fn the_command_modifier_names_the_key_not_what_it_types() {
        let control = gpui::Modifiers {
            control: true,
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            key(&stroke("z", Some("Z"), control), true),
            Some(KeyEvent::new(
                Key::Char('z'),
                Modifiers {
                    shift: true,
                    alt: false,
                    command: true
                }
            ))
        );
    }

    #[test]
    fn scrolling_down_shows_more_world_as_on_the_web() {
        let down = wheel(Vec2::ZERO, ScrollDelta::Pixels(point(px(0.0), px(-30.0))));
        assert_eq!((down.delta_y, down.unit), (30.0, WheelUnit::Pixels));
        let up = wheel(Vec2::ZERO, ScrollDelta::Lines(point(0.0, 2.0)));
        assert_eq!((up.delta_y, up.unit), (-2.0, WheelUnit::Lines));
    }

    #[test]
    fn positions_are_from_the_viewport_corner() {
        let at = position(point(px(310.0), px(95.0)), point(px(300.0), px(80.0)));
        assert_eq!(at, Vec2::new(10.0, 15.0));
    }
}
