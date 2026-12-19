//! The viewport, its input, and the chrome over it: the mode bar or a held
//! version's banner, the tool bar, the zoom cluster, the scene label, the
//! hint and a compare's pane labels.
//!
//! Everything gpui draws over the viewport is an opaque rectangle: on X11
//! without a compositing manager anything else shows as its bounding
//! rectangle of the window's own content. Overlays in the picture itself
//! (the selection box, handles, the mesh) are the frame renderer's.

use catchlight_editor_workbench::chrome::{CanvasChrome, Welcome, WindowAction};
use catchlight_ui::gpui::{
    AnyElement, Context, DispatchPhase, Div, ElementId, FontWeight, HitboxBehavior,
    InteractiveElement as _, IntoElement, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, ScrollEvent, Stateful, Styled as _, canvas, div, px,
};
use catchlight_ui::{Button, ButtonVariant, Label, TOKENS, column, row};

use crate::controls;
use crate::input;
use crate::shell::{Placed, Shell};
use crate::view::{Seen, takes_drops};

/// Room between the viewport's edge and its chrome.
pub const INSET: f32 = 10.0;

/// An opaque, square-cornered box over the viewport that takes the pointer
/// from it.
pub fn island(id: impl Into<ElementId>, cx: &mut Context<Shell>) -> Stateful<Div> {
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
        .on_drop(takes_drops(cx))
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
            self.pressed(),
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
                    // Chrome that depends on the viewport's width was laid
                    // out against the old one.
                    cx.defer(move |cx| {
                        this.update(cx, |this, cx| {
                            this.sync_viewport(cx);
                            cx.notify();
                        })
                        .ok();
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

        // The viewport's surface hides the window's drop handler beneath it.
        let mut element = viewport
            .element()
            .on_drop(takes_drops(cx))
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(surface);
        if let Some((compare, shown)) = seen.compare.as_ref().zip(seen.session.as_ref()) {
            element = element.children(self.compare_chrome(compare, shown.session, cx));
        }
        element = element.children(self.chrome(seen, cx));
        if let Some(welcome) = &seen.canvas.welcome {
            element = element.child(self.welcome(welcome, cx));
        }
        element.into_any_element()
    }

    fn chrome(&self, seen: &Seen, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let canvas = &seen.canvas;
        // Atop the stage, centred, as the web's banner.
        let banner = seen
            .banner
            .as_ref()
            .zip(seen.session.as_ref())
            .map(|(banner, shown)| {
                crate::versions::banner(banner, &self.bench, shown.session, takes_drops(cx))
            });
        let look = canvas.look.as_ref().map(|look| self.look_tools(look, cx));
        let nudge = seen
            .session
            .as_ref()
            .and_then(|shown| shown.workspace.room.as_ref()?.nudge.as_ref())
            .map(|bar| self.nudge_bar(bar, cx));
        let mut chrome = vec![self.top_bar(canvas, look, [nudge, banner], cx)];
        let zoom = &canvas.zoom;
        let fit = zoom.fit.action;
        chrome.push(
            island("zoom", cx)
                .bottom(px(INSET))
                .right(px(INSET))
                .child(self.icon_button("zoom-out", &zoom.zoom_out, cx))
                .child(
                    Button::new("zoom", zoom.readout.clone())
                        .tooltip(zoom.readout_title)
                        .disabled(!zoom.fit.enabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(fit, window, cx);
                        })),
                )
                .child(self.icon_button("zoom-in", &zoom.zoom_in, cx))
                .child(self.icon_button("fit", &zoom.fit, cx))
                .into_any_element(),
        );

        if let Some([select, hand]) = &canvas.tools {
            chrome.push(
                island("tools", cx)
                    .bottom(px(INSET))
                    .left(px(INSET))
                    .child(self.icon_button("tool-select", select, cx))
                    .child(self.icon_button("tool-hand", hand, cx))
                    .into_any_element(),
            );
        }
        // theme.css hides the hint in a viewport narrower than this.
        let narrow = self
            .placed
            .get()
            .is_some_and(|placed| (placed.size[0] as f32) < 730.0 * placed.scale);
        if let Some(hint) = canvas.hint.as_ref().filter(|_| !narrow) {
            // Mesh mode and the review room have no canvas tools to the
            // hint's left.
            let left = if hint.over_mesh || canvas.tools.is_none() {
                INSET
            } else {
                92.0
            };
            chrome.push(
                island("hint", cx)
                    .bottom(px(INSET))
                    .left(px(left))
                    .h(px(30.0))
                    .text_size(px(11.0))
                    .px(px(8.0))
                    .gap(px(6.0))
                    .text_color(TOKENS.text_dim)
                    .child(
                        div()
                            .px(px(4.0))
                            .border_1()
                            .border_color(TOKENS.border_strong)
                            .text_color(TOKENS.text_secondary)
                            .child(hint.key),
                    )
                    .child(hint.key_text)
                    .child("·")
                    .child(hint.wheel_text)
                    .into_any_element(),
            );
        }
        chrome
    }

    /// The row atop the viewport, laid out as the web's canvas toolbar: the
    /// scene label, the mode bar or a held version's banner centred and the
    /// canvas actions at the right. The label gives way to the middle, cut
    /// short; a viewport as narrow as theme.css's 500 px container drops it
    /// and stacks the actions under the middle. In the review room the row
    /// is the look tools, which never move, a middle strip holding Nudge's
    /// bar and the banner, which takes the room left and gives it up, and
    /// the canvas actions.
    fn top_bar(
        &self,
        canvas: &CanvasChrome,
        look: Option<Stateful<Div>>,
        middle: [Option<AnyElement>; 2],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let narrow = self
            .placed
            .get()
            .is_some_and(|placed| (placed.size[0] as f32) <= 500.0 * placed.scale);
        let modes = canvas.modes.as_ref().map(|modes| {
            let mut bar = island("modes", cx).relative().flex_none();
            for button in modes {
                let mode = button.mode;
                let mut entry = Button::new(button.label, button.label)
                    .tooltip(button.title)
                    .selected(button.pressed)
                    .disabled(!button.enabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(WindowAction::SetMode(mode), window, cx);
                    }));
                if let Some(icon) = controls::icon(button.icon) {
                    entry = entry.icon(icon);
                }
                bar = bar.child(entry);
                if button.recording {
                    bar = bar.child(div().size(px(8.0)).mx(px(4.0)).bg(TOKENS.record));
                }
            }
            bar
        });
        let actions = island("canvas-actions", cx)
            .relative()
            .flex_none()
            .child(self.icon_button("grid", &canvas.grid, cx))
            .child(self.icon_button("focus-mode", &canvas.focus, cx));
        // The rows span the top but paint nothing; only the islands do.
        let bar = div()
            .absolute()
            .top(px(INSET))
            .left(px(INSET))
            .right(px(INSET))
            .flex()
            .gap(px(8.0));
        let [nudge, banner] = middle;
        if narrow {
            return bar
                .flex_col()
                .children(look.map(|look| row().child(look)))
                .children(modes.map(|modes| row().justify_center().child(modes)))
                .children(nudge.map(|nudge| row().min_w_0().child(nudge)))
                .children(banner.map(|banner| row().min_w_0().justify_center().child(banner)))
                .child(row().justify_end().child(actions))
                .into_any_element();
        }
        if let Some(look) = look {
            let strip = div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(8.0))
                .justify_center()
                .children(nudge)
                .children(banner);
            return bar
                .items_start()
                .child(look)
                .child(strip)
                .child(actions)
                .into_any_element();
        }
        let label = canvas.scene_label.as_ref().map(|label| {
            island("scene-label", cx)
                .relative()
                .min_w_0()
                .px(px(8.0))
                .h(px(28.0))
                .text_size(px(11.0))
                .text_color(TOKENS.text_dim)
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(label.clone()),
                )
        });
        bar.items_start()
            .child(row().flex_1().gap(px(8.0)).children(label))
            .children(modes)
            .children(banner)
            .child(row().flex_1().min_w_0().justify_end().child(actions))
            .into_any_element()
    }

    fn welcome(&self, welcome: &Welcome, cx: &mut Context<Self>) -> AnyElement {
        let mut actions = row().gap(px(8.0)).justify_center();
        for (index, control) in welcome.actions.iter().enumerate() {
            actions = actions.child(self.button(("welcome", index), control, cx));
        }
        let create = self
            .button("welcome-create", &welcome.create, cx)
            .variant(ButtonVariant::Primary);
        let [lead, emphasis] = welcome.headline;
        column()
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .child(
                column()
                    .id("welcome")
                    .w(px(520.0))
                    .items_center()
                    .gap(px(12.0))
                    .p(px(26.0))
                    .bg(TOKENS.surface)
                    .border_1()
                    .border_color(TOKENS.border_strong)
                    .occlude()
                    .on_drop(takes_drops(cx))
                    .child(Label::hint(welcome.eyebrow))
                    .child(
                        column()
                            .items_center()
                            .text_size(px(22.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(lead)
                            .child(div().text_color(TOKENS.accent).child(emphasis)),
                    )
                    .child(
                        column()
                            .w_full()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(18.0))
                            .py(px(22.0))
                            .rounded(px(12.0))
                            .bg(TOKENS.well)
                            .border_1()
                            .border_dashed()
                            .border_color(TOKENS.border_strong)
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(welcome.drop_title),
                            )
                            .child(Label::hint(welcome.drop_text))
                            .child(div().pt(px(8.0)).child(create)),
                    )
                    .child(actions)
                    .child(Label::hint(welcome.footnote)),
            )
            .into_any_element()
    }
}
