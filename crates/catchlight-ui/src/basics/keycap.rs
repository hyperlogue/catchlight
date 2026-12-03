//! Keys drawn as the web's `kbd`.

use gpui_kit::{
    App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, px,
    relative,
};

use super::Label;
use crate::common::into_element;
use crate::layout::row;
use crate::menus::{Modifiers, shortcut_text};
use crate::theme::TOKENS;

into_element!(Keycap, KeySequence);

/// One key or shortcut in a small frame, as the web's `kbd`.
#[derive(Debug)]
#[must_use]
pub struct Keycap {
    text: SharedString,
}

impl Keycap {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into() }
    }

    /// `key` with `mods` in this platform's spelling, as
    /// [`shortcut_text`].
    pub fn shortcut(mods: Modifiers, key: &str) -> Self {
        Self::new(shortcut_text(mods, key))
    }
}

impl RenderOnce for Keycap {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        div()
            .flex_none()
            .px(px(4.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(t.border_strong)
            .text_size(t.font_size_small)
            .line_height(relative(1.6))
            .text_color(t.text_dim)
            .child(self.text)
    }
}

/// Keys that each do the same thing, with "or" between them and an
/// optional text after, as "Space + drag" in a shortcuts list.
#[derive(Debug)]
#[must_use]
pub struct KeySequence {
    keys: Vec<Keycap>,
    then: Option<SharedString>,
}

impl KeySequence {
    pub fn new(keys: impl IntoIterator<Item = Keycap>) -> Self {
        Self {
            keys: keys.into_iter().collect(),
            then: None,
        }
    }

    /// Said after the keys, as "+ drag".
    pub fn then(mut self, text: impl Into<SharedString>) -> Self {
        self.then = Some(text.into());
        self
    }
}

impl RenderOnce for KeySequence {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let mut keys = row().flex_none().gap(px(4.0));
        for (index, key) in self.keys.into_iter().enumerate() {
            if index > 0 {
                keys = keys.child(Label::hint("or"));
            }
            keys = keys.child(key);
        }
        if let Some(then) = self.then {
            keys = keys.child(Label::hint(then));
        }
        keys
    }
}
