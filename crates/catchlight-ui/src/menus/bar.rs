//! The application's menus as a bar inside the window, where the system
//! has no menu bar of its own.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    Action, App, ElementId, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};

use super::app_menu::{Entry, MenuBar};
use super::dropdown::{MenuState, set_open, trigger};
use super::panel::{Line, Run, menu_list};
use super::shortcut::binding_hint;
use crate::basics::Icon;
use crate::common::tab_stop;
use crate::overlays::popup;
use crate::theme::TOKENS;

/// What a bar's open menu remembers: which menu, and what had the focus
/// before it opened, which its actions are dispatched from.
#[derive(Default)]
struct Opened {
    menu: Option<usize>,
    before: Option<FocusHandle>,
}

pub fn render(menu_bar: MenuBar, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let t = &TOKENS;
    let opened = window.use_keyed_state(
        ElementId::NamedChild(Arc::new(menu_bar.id.clone()), "opened".into()),
        cx,
        |_, _| Opened::default(),
    );
    let bar = menu_bar.id.clone();
    // Every menu's button and state first, so Left and Right can open a
    // neighbour.
    let parts: Rc<Vec<(ElementId, FocusHandle, Entity<MenuState>)>> = Rc::new(
        menu_bar
            .menus
            .iter()
            .map(|menu| {
                let id = ElementId::NamedChild(Arc::new(bar.clone()), menu.name.clone());
                let button = tab_stop(&id, true, window, cx);
                let state = window.use_keyed_state(
                    ElementId::NamedChild(Arc::new(id.clone()), "menu".into()),
                    cx,
                    |_, cx| MenuState::new(cx),
                );
                (id, button, state)
            })
            .collect(),
    );
    let menus: Vec<_> = menu_bar
        .menus
        .into_iter()
        .enumerate()
        .map(|(index, menu)| {
            let (id, button, state) = parts[index].clone();
            let (mut open, highlighted, measured, list) = {
                let state = state.read(cx);
                (
                    state.open,
                    state.highlighted,
                    state.trigger.clone(),
                    state.list.clone(),
                )
            };
            if open && opened.read(cx).menu != Some(index) {
                // Another menu of the bar opened; this one gives way, and
                // draws closed now rather than on the next frame.
                state.update(cx, |state, _| state.open = false);
                open = false;
            }
            let before = opened.read(cx).before.clone();
            let (clicked, hovered) = (state.clone(), state.clone());
            let (click_bar, hover_bar) = (opened.clone(), opened.clone());
            let (click_button, hover_button) = (button.clone(), button.clone());
            let (sides, side_bar) = (parts.clone(), opened.clone());
            let mut trigger = trigger(id, open)
                .track_focus(&button)
                .child(measured.probe())
                .child(menu.name.clone())
                .child(Icon::Down.sized(px(11.0)).text_color(t.text_secondary))
                .on_click(move |_, window, cx| {
                    let open = !clicked.read(cx).open;
                    if open {
                        let before = window.focused(cx);
                        click_bar.update(cx, |bar, _| {
                            bar.menu = Some(index);
                            bar.before = before;
                        });
                    }
                    set_open(&clicked, open, &click_button, window, cx);
                })
                .on_hover(move |hovering, window, cx| {
                    // Moving across the bar with a menu open opens the
                    // menu under the pointer instead.
                    let other_open = hover_bar.read(cx).menu.is_some_and(|open| open != index);
                    if *hovering && other_open && !hovered.read(cx).open {
                        hover_bar.update(cx, |bar, cx| {
                            bar.menu = Some(index);
                            cx.notify();
                        });
                        set_open(&hovered, true, &hover_button, window, cx);
                    }
                })
                // Unhandled by the open menu's list: Left and Right open
                // the menu beside it, as a menu bar does.
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    let right = match event.keystroke.key.as_str() {
                        "right" => true,
                        "left" => false,
                        _ => return,
                    };
                    if side_bar.read(cx).menu != Some(index) {
                        return;
                    }
                    let next = beside(index, sides.len(), right);
                    let (_, button, state) = &sides[next];
                    side_bar.update(cx, |bar, cx| {
                        bar.menu = Some(next);
                        cx.notify();
                    });
                    set_open(state, true, button, window, cx);
                    cx.stop_propagation();
                });
            if open && let Some(bounds) = measured.get() {
                let lines = menu
                    .entries
                    .into_iter()
                    .map(|entry| match entry {
                        Entry::Separator => Line::Separator,
                        Entry::Item(item) => {
                            let action: Rc<dyn Action> = Rc::from(item.action);
                            let available = before.as_ref().map_or_else(
                                || window.is_action_available(action.as_ref(), cx),
                                |before| window.is_action_available_in(action.as_ref(), before, cx),
                            );
                            let hint = item.shortcut.or_else(|| {
                                window
                                    .highest_precedence_binding_for_action(action.as_ref())
                                    .map(|binding| binding_hint(binding.keystrokes()))
                            });
                            let before = before.clone();
                            let run: Run = Rc::new(move |window, cx| {
                                if let Some(before) = &before {
                                    window.focus(before, cx);
                                }
                                window.dispatch_action(action.boxed_clone(), cx);
                            });
                            Line::Entry {
                                label: item.label,
                                icon: item.icon,
                                hint,
                                checked: item.checked,
                                disabled: item.disabled || !available,
                                run,
                            }
                        }
                    })
                    .collect();
                let highlight = {
                    let state = state.clone();
                    Rc::new(move |at: Option<usize>, _: &mut Window, cx: &mut App| {
                        state.update(cx, |state, cx| {
                            state.highlighted = at;
                            cx.notify();
                        });
                    })
                };
                let close: Run = {
                    let bar = opened.clone();
                    Rc::new(move |window: &mut Window, cx: &mut App| {
                        bar.update(cx, |bar, _| bar.menu = None);
                        set_open(&state, false, &button, window, cx);
                    })
                };
                trigger = trigger.child(popup(
                    bounds,
                    menu_list("menu", lines, highlighted, &list, highlight, close, bounds),
                ));
            }
            trigger
        })
        .collect();
    div()
        .id(menu_bar.id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .children(menus)
}

/// The menu beside `index` of `count`, wrapping at either end.
const fn beside(index: usize, count: usize, right: bool) -> usize {
    if right {
        (index + 1) % count
    } else {
        (index + count - 1) % count
    }
}

#[cfg(test)]
mod tests {
    use super::beside;

    #[test]
    fn left_and_right_wrap_across_the_bar() {
        assert_eq!(beside(0, 3, true), 1);
        assert_eq!(beside(2, 3, true), 0);
        assert_eq!(beside(0, 3, false), 2);
        assert_eq!(beside(1, 3, false), 0);
    }
}
