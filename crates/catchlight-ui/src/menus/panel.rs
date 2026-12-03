//! The list a menu opens: entries with icons and shortcut hints, and
//! separators, moved through with the arrow keys.

use std::rc::Rc;

use gpui_kit::{
    App, Bounds, Div, ElementId, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement as _, Pixels, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, relative,
};

use crate::basics::Icon;
use crate::common::alpha;
use crate::overlays::{item, panel};
use crate::theme::TOKENS;

pub type Run = Rc<dyn Fn(&mut Window, &mut App)>;
pub type Highlight = Rc<dyn Fn(Option<usize>, &mut Window, &mut App)>;

/// One line of a menu.
pub enum Line {
    Entry {
        label: SharedString,
        icon: Option<Icon>,
        hint: Option<SharedString>,
        /// Whether a check shows before it: `None` for an entry that is
        /// never checked, which leaves no room for one.
        checked: Option<bool>,
        disabled: bool,
        run: Run,
    },
    Separator,
}

impl Line {
    const fn enabled(&self) -> bool {
        matches!(
            self,
            Self::Entry {
                disabled: false,
                ..
            }
        )
    }
}

/// The next enabled line from `from` in the direction asked, staying put at
/// either end.
pub fn next_entry(enabled: &[bool], from: Option<usize>, down: bool) -> Option<usize> {
    let count = enabled.len();
    let candidates: Box<dyn Iterator<Item = usize>> = match (from, down) {
        (None, true) => Box::new(0..count),
        (None, false) => Box::new((0..count).rev()),
        (Some(at), true) => Box::new(at + 1..count),
        (Some(at), false) => Box::new((0..at).rev()),
    };
    candidates
        .into_iter()
        .find(|&index| enabled[index])
        .or(from)
}

/// The web's `kbd`: an 11 px hint in a thin frame.
pub fn kbd(text: SharedString) -> Div {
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
        .child(text)
}

/// The open menu: `lines` in the web menu's panel, focused by `focus` so
/// the arrows move `highlighted`, Enter runs it and Escape calls `close`.
/// Running an entry closes the menu first.
pub fn menu_list(
    id: impl Into<ElementId>,
    lines: Vec<Line>,
    highlighted: Option<usize>,
    focus: &FocusHandle,
    highlight: Highlight,
    close: Run,
    trigger: Bounds<Pixels>,
) -> impl IntoElement {
    let t = &TOKENS;
    let enabled: Rc<[bool]> = lines.iter().map(Line::enabled).collect();
    let runs: Rc<[Option<Run>]> = lines
        .iter()
        .map(|line| match line {
            Line::Entry {
                disabled: false,
                run,
                ..
            } => Some(run.clone()),
            _ => None,
        })
        .collect();
    let rows: Vec<_> = lines
        .into_iter()
        .enumerate()
        .map(|(index, line)| match line {
            Line::Separator => div().my(px(5.0)).h(px(1.0)).bg(t.border).into_any_element(),
            Line::Entry {
                label,
                icon,
                hint,
                checked,
                disabled,
                run,
            } => {
                let mut row = item(index, highlighted == Some(index), disabled);
                if let Some(checked) = checked {
                    let color = if checked {
                        t.accent
                    } else {
                        alpha(t.accent, 0.0)
                    };
                    row = row.child(Icon::Check.sized(px(13.0)).text_color(color));
                }
                if let Some(icon) = icon {
                    row = row.child(icon.sized(px(15.0)).text_color(t.text_dim));
                }
                row = row.child(div().flex_1().min_w_0().text_ellipsis().child(label));
                if let Some(hint) = hint {
                    row = row.child(kbd(hint).ml(px(14.0)));
                }
                if !disabled {
                    let close = close.clone();
                    let hovered = highlight.clone();
                    row = row
                        .on_hover(move |hovering, window, cx| {
                            if *hovering {
                                hovered(Some(index), window, cx);
                            }
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| {
                            close(window, cx);
                            run(window, cx);
                        });
                }
                row.into_any_element()
            }
        })
        .collect();
    let keyed_close = close.clone();
    panel()
        .id(id)
        .min_w(px(222.0))
        .track_focus(focus)
        .occlude()
        // A press on the menu's own button is left to the button, which
        // closes it.
        .on_mouse_down_out(move |event: &MouseDownEvent, window, cx| {
            if !trigger.contains(&event.position) {
                close(window, cx);
            }
        })
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            match event.keystroke.key.as_str() {
                key @ ("up" | "down") => {
                    let next = next_entry(&enabled, highlighted, key == "down");
                    highlight(next, window, cx);
                }
                "enter" | "space" => {
                    if let Some(run) = highlighted.and_then(|at| runs[at].clone()) {
                        keyed_close(window, cx);
                        run(window, cx);
                    }
                }
                "escape" => keyed_close(window, cx),
                _ => return,
            }
            cx.stop_propagation();
        })
        .children(rows)
}

#[cfg(test)]
mod tests {
    use super::next_entry;

    #[test]
    fn arrows_skip_separators_and_disabled_entries() {
        let enabled = [true, false, true, true];
        assert_eq!(next_entry(&enabled, None, true), Some(0));
        assert_eq!(next_entry(&enabled, Some(0), true), Some(2));
        assert_eq!(next_entry(&enabled, Some(3), true), Some(3));
        assert_eq!(next_entry(&enabled, Some(2), false), Some(0));
        assert_eq!(next_entry(&enabled, None, false), Some(3));
        assert_eq!(next_entry(&[false, false], None, true), None);
    }
}
