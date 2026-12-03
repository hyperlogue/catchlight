//! The viewport, its input, and the chrome over it: the mode bar, the tool
//! bar, the zoom cluster, the scene label and the hint.
//!
//! Everything gpui draws over the viewport is an opaque rectangle: on X11
//! without a compositing manager anything else shows as its bounding
//! rectangle of the window's own content. Overlays in the picture itself
//! (the selection box, handles, the mesh) are the frame renderer's.

use catchlight_editor_workbench::{Mode, Replica, Tool};
use catchlight_ui::gpui::{
    AnyElement, Context, DispatchPhase, Div, ElementId, HitboxBehavior, InteractiveElement as _,
    IntoElement, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, ScrollEvent,
    Stateful, Styled as _, canvas, div, px,
};
use catchlight_ui::{Button, Icon, IconButton, Label, TOKENS, column, row};

use crate::input;
use crate::menus;
use crate::shell::{Placed, Shell};
use crate::view::{Seen, Shown};
use crate::wording;

/// Room between the viewport's edge and its chrome.
const INSET: f32 = 10.0;

/// An opaque, square-cornered box over the viewport that takes the pointer
/// from it.
fn island(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .bg(TOKENS.surface)
        .border_1()
        .border_color(TOKENS.border_strong)
        .occlude()
}

impl Shell {
    pub(crate) fn viewport_area(&self, seen: &Seen, cx: &mut Context<Self>) -> AnyElement {
        let Some(viewport) = &self.viewport else {
            let why = self.unavailable.clone().unwrap_or_default();
            return column()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .p(px(16.0))
                .child(Label::heading("Viewport unavailable"))
                .child(Label::hint(why))
                .into_any_element();
        };
        let cursor = input::cursor(
            seen.session
                .as_ref()
                .map_or(catchlight_editor_workbench::Cursor::Default, |shown| {
                    shown.cursor
                }),
        );
        let placed = self.placed.clone();
        let this = cx.entity().downgrade();
        let painted = this.clone();
        // Takes the viewport's place and size as laid out, and the pointer
        // over it: presses, wheels and hover where no chrome covers it, and
        // every move and release of a press that began there.
        let surface = canvas(
            move |bounds, window, cx| {
                let now = Placed::of(bounds, window.scale_factor());
                if placed.get() != Some(now) {
                    placed.set(Some(now));
                    cx.defer(move |cx| {
                        this.update(cx, Self::sync_viewport).ok();
                    });
                }
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |_, hitbox, window, _| {
                window.set_cursor_style(cursor, &hitbox);
                let (this, over) = (painted.clone(), hitbox.clone());
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && over.is_hovered(window) {
                        this.update(cx, |this, cx| this.pointer_down(event, window, cx))
                            .ok();
                    }
                });
                let (this, over) = (painted.clone(), hitbox.clone());
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let hovered = over.is_hovered(window);
                        this.update(cx, |this, cx| this.pointer_move(event, hovered, cx))
                            .ok();
                    }
                });
                let this = painted.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        this.update(cx, |this, cx| this.pointer_up(event, cx)).ok();
                    }
                });
                let this = painted;
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
                        this.update(cx, |this, cx| this.scroll(event, cx)).ok();
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let mut element = viewport
            .element()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .track_focus(&self.viewport_focus)
            .key_context("Viewport")
            .on_action(cx.listener(|this, _: &menus::Undo, _, cx| this.history_key(false, cx)))
            .on_action(cx.listener(|this, _: &menus::Redo, _, cx| this.history_key(true, cx)))
            .child(surface);
        element = match &seen.session {
            Some(shown) => element.children(self.chrome(shown, cx)),
            None => element.child(self.welcome(cx)),
        };
        element.into_any_element()
    }

    fn chrome(&self, shown: &Shown, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mode = shown.workspace.mode;
        let mode_button = |id: &'static str, label: &'static str, icon: Icon, to: Mode| {
            Button::new(id, label)
                .icon(icon)
                .selected(mode == to)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_mode(to, cx);
                    window.focus(&this.viewport_focus, cx);
                }))
        };
        let mut modes = island("modes")
            .child(mode_button(
                "mode-arrange",
                "Arrange",
                Icon::Select,
                Mode::Arrange,
            ))
            .child(mode_button("mode-mesh", "Mesh", Icon::Mesh, Mode::Mesh))
            .child(mode_button(
                "mode-record",
                "Record",
                Icon::Key,
                Mode::Record,
            ));
        if shown.recording {
            modes = modes.child(div().size(px(8.0)).mx(px(4.0)).bg(TOKENS.record));
        }
        let mut chrome =
            vec![
                // The row spans the top but paints nothing; only the island does.
                row()
                    .absolute()
                    .top(px(INSET))
                    .left_0()
                    .right_0()
                    .justify_center()
                    .child(modes.relative())
                    .into_any_element(),
                island("canvas-actions")
                    .top(px(INSET))
                    .right(px(INSET))
                    .child(
                        IconButton::new("grid", Icon::Grid, "Show grid (G)")
                            .selected(shown.grid)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.on_replica(cx, Replica::toggle_grid);
                                window.focus(&this.viewport_focus, cx);
                            })),
                    )
                    .child(
                        IconButton::new("focus-mode", Icon::Panel, "Focus mode (Shift F)")
                            .selected(self.layout.focus_mode)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.layout.focus_mode = !this.layout.focus_mode;
                                window.focus(&this.viewport_focus, cx);
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
                island("zoom")
                    .bottom(px(INSET))
                    .right(px(INSET))
                    .child(
                        IconButton::new("zoom-out", Icon::Minus, "Zoom out").on_click(
                            cx.listener(|this, _, _, cx| this.on_replica(cx, Replica::zoom_out)),
                        ),
                    )
                    .child(
                        Button::new("zoom", format!("{}%", shown.zoom))
                            .tooltip("Fit model in view")
                            .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
                    )
                    .child(IconButton::new("zoom-in", Icon::Plus, "Zoom in").on_click(
                        cx.listener(|this, _, _, cx| this.on_replica(cx, Replica::zoom_in)),
                    ))
                    .child(
                        IconButton::new("fit", Icon::Fit, "Fit model (F)")
                            .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
                    )
                    .into_any_element(),
            ];
        if shown.workspace.canvas_chrome {
            chrome.push(
                island("scene-label")
                    .top(px(INSET))
                    .left(px(INSET))
                    .px(px(8.0))
                    .h(px(28.0))
                    .gap(px(6.0))
                    .text_size(px(11.0))
                    .text_color(TOKENS.text_dim)
                    .child("SCENE")
                    .child("/")
                    .child(shown.title.clone())
                    .into_any_element(),
            );
            let tool_button = |id: &'static str, icon: Icon, label: &'static str, tool: Tool| {
                IconButton::new(id, icon, label)
                    .selected(shown.tool == tool)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_tool(tool, cx);
                        window.focus(&this.viewport_focus, cx);
                    }))
            };
            chrome.push(
                island("tools")
                    .bottom(px(INSET))
                    .left(px(INSET))
                    .child(tool_button(
                        "tool-select",
                        Icon::Select,
                        "Select and move (V)",
                        Tool::Select,
                    ))
                    .child(tool_button("tool-hand", Icon::Hand, "Pan (H)", Tool::Hand))
                    .into_any_element(),
            );
        }
        chrome.push(
            island("hint")
                .bottom(px(INSET))
                .left(px(92.0))
                .px(px(8.0))
                .h(px(30.0))
                .text_size(px(11.0))
                .text_color(TOKENS.text_dim)
                .child(wording::HINT)
                .into_any_element(),
        );
        chrome
    }

    fn welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        column()
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .child(
                column()
                    .id("welcome")
                    .items_center()
                    .gap(px(12.0))
                    .p(px(24.0))
                    .bg(TOKENS.surface)
                    .border_1()
                    .border_color(TOKENS.border_strong)
                    .occlude()
                    .child(Label::heading("No model open"))
                    .child(Label::hint("Create a model, or open a .clm file."))
                    .child(
                        row()
                            .gap(px(8.0))
                            .child(
                                Button::new("welcome-new", "Create a model")
                                    .icon(Icon::Plus)
                                    .variant(catchlight_ui::ButtonVariant::Primary)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.new_model(&menus::NewModel, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("welcome-open", "Open a model")
                                    .icon(Icon::Group)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_model(&menus::OpenModel, window, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
