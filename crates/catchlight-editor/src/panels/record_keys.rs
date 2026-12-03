//! Record mode's Keypoints tab: the destination's params posed from
//! sliders, and its key positions as a strip, a matrix for a pair, or
//! steppers when there are too many to show.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::{Replica, Workbench};
use catchlight_editor_workbench::record::{
    KeyButton, KeyLayout, KeyMatrix, KeyShelf, KeySlider, KeyStepper, KeysView, Step,
};
use catchlight_ui::gpui::{
    AnyElement, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, relative,
};
use catchlight_ui::{
    Button, Icon, Label, NumberField, ScrollArea, ScrollAxis, Slider, TOKENS, alpha, column, row, tooltip,
};

use super::official::{empty_state, id};
use crate::bench::Bench;

/// The narrowest either side of a shelf with a matrix gets before the
/// matrix wraps below the sliders: the web wraps them in a container
/// narrower than 500 px, and its 24 px gap leaves 238 px a side.
const SIDE_MIN: f32 = 238.0;

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    watch: super::Watch<KeysView>,
}

impl View {
    pub fn new(
        bench: Entity<Bench>,
        session: SessionId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            watch: super::Watch::new(session, read).observe(&bench, cx),
            bench,
            session,
        }
    }

    fn data(&mut self, cx: &Context<Self>) -> Option<KeysView> {
        self.watch.get(&self.bench, cx).map(|data| (*data).clone())
    }

    fn act<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.bench.update(cx, |bench, cx| bench.act(cx, action))
    }

    fn shelf(&self, shelf: &KeyShelf, cx: &mut Context<Self>) -> Div {
        let t = &TOKENS;
        let mut controls = column()
            .flex_1()
            .min_w_0()
            .children(shelf.sliders.iter().map(|slider| self.slider(slider, cx)));
        let mut matrix = None;
        match &shelf.keys {
            KeyLayout::Strip(keys) => {
                controls = controls.child(
                    row()
                        .gap(px(8.0))
                        .pb(px(4.0))
                        .children(keys.iter().map(|key| self.key(key, false, cx))),
                );
            }
            KeyLayout::Matrix(keys) => {
                controls = controls.min_w(px(SIDE_MIN));
                matrix = Some(self.matrix(keys, cx));
            }
            KeyLayout::Steppers { hint, steppers } => {
                controls = controls
                    .child(pose_hint(hint))
                    .children(steppers.iter().map(|stepper| self.stepper(stepper, cx)));
            }
        }
        column()
            .pt(px(14.0))
            .px(px(20.0))
            .pb(px(16.0))
            .child(
                row()
                    .justify_between()
                    .gap(px(16.0))
                    .pb(px(14.0))
                    .child(
                        row()
                            .min_w_0()
                            .child(
                                div().child(Label::new(shelf.node.clone()).small(true).color(t.text_secondary))
                                    .font_weight(FontWeight::MEDIUM),
                            )
                            .child(div().child(Label::new(format!(" / {}", shelf.what)).small(true).color(t.text_dim))),
                    )
                    .child(div().child(Label::new(shelf.legend).small(true).color(t.text_dim)).whitespace_nowrap()),
            )
            .child(
                row()
                    .items_start()
                    .flex_wrap()
                    .gap(px(24.0))
                    .child(controls.child(pose_hint(shelf.hint)))
                    .children(matrix),
            )
    }

    fn slider(&self, slider: &KeySlider, cx: &mut Context<Self>) -> Div {
        let session = self.session;
        let (dragged, typed) = (slider.param.clone(), slider.param.clone());
        row()
            .gap(px(14.0))
            .mb(px(14.0))
            .child(
                div()
                    .w(px(90.0))
                    .flex_none()
                    .text_size(px(12.0))
                    .line_height(relative(1.4))
                    .child(slider.name.clone()),
            )
            .child(
                div().flex_1().min_w(px(40.0)).child(
                    Slider::new(
                        id(format!("record slider {}", slider.param)),
                        f64::from(slider.value),
                        f64::from(slider.min),
                        f64::from(slider.max),
                    )
                    .on_change(cx.listener(move |this, value: &f64, _, cx| {
                        let param = dragged.clone();
                        this.act(cx, |wb| wb.set_record_value(session, &param, *value as f32))
                            .ok();
                    })),
                ),
            )
            .child(
                div().w(px(64.0)).flex_none().child(
                    NumberField::new(
                        id(format!("record value {}", slider.param)),
                        slider.value_label.clone(),
                        f64::from(slider.value),
                    )
                    .min(f64::from(slider.min))
                    .max(f64::from(slider.max))
                    .on_commit(cx.listener(move |this, value: &f64, _, cx| {
                        let param = typed.clone();
                        this.act(cx, |wb| wb.set_record_value(session, &param, *value as f32))
                            .ok();
                    })),
                ),
            )
    }

    /// A key position. Composed here: the library's buttons have one line
    /// and no authored mark.
    fn key(&self, key: &KeyButton, matrix: bool, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session;
        let t = &TOKENS;
        let (x, y) = (key.x, key.y);
        let mark = if key.authored || key.selected {
            t.record_marker
        } else {
            t.text_dim
        };
        let mut frame = div()
            .id(id(format!("record key {x} {y}")))
            .flex()
            .rounded(t.radius)
            .border_1()
            .border_color(alpha(t.accent, 0.0))
            .bg(t.surface)
            .cursor_pointer()
            .tooltip(tooltip(key.label.clone()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.act(cx, |wb| wb.choose_key(session, x, y)).ok();
            }));
        frame = if key.selected {
            frame.bg(t.accent_soft).border_color(t.accent)
        } else {
            frame.hover(|style| style.bg(t.surface_raised))
        };
        let diamond = if key.authored {
            Icon::Key.filled(px(13.0))
        } else {
            Icon::Key.sized(px(13.0))
        }
        .text_color(mark)
        .flex_none();
        if matrix {
            return frame
                .flex_1()
                .min_w(px(34.0))
                .min_h(px(30.0))
                .p(px(6.0))
                .items_center()
                .justify_center()
                .child(diamond)
                .into_any_element();
        }
        frame
            .flex_1()
            .min_w(px(72.0))
            .flex_col()
            .gap(px(3.0))
            .py(px(8.0))
            .px(px(12.0))
            .child(
                row().gap(px(7.0)).child(diamond).child(
                    div()
                        .text_size(px(13.0))
                        .text_color(t.text)
                        .child(key.value.clone()),
                ),
            )
            .child(div().child(Label::new(key.state).small(true).color(t.text_secondary)))
            .into_any_element()
    }

    fn matrix(&self, matrix: &KeyMatrix, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let label = |text: String| {
            div().child(Label::new(text).small(true).color(t.text_dim))
                .w(px(42.0))
                .flex_none()
                .text_center()
        };
        let header = row()
            .gap(px(6.0))
            .child(div().w(px(42.0)).flex_none())
            .children(matrix.columns.iter().map(|column| {
                div().child(Label::new(column.clone()).small(true).color(t.text_dim))
                    .flex_1()
                    .min_w(px(34.0))
                    .text_center()
                    .whitespace_nowrap()
            }));
        let rows = matrix.rows.iter().map(|matrix_row| {
            row()
                .gap(px(6.0))
                .child(label(matrix_row.label.clone()))
                .children(matrix_row.keys.iter().map(|key| self.key(key, true, cx)))
        });
        let rows: Vec<Div> = rows.collect();
        // Half the shelf beside the sliders, as the web's, or all of it
        // once wrapped below them; the matrix scrolls inside.
        column()
            .flex_1()
            .min_w(px(SIDE_MIN))
            .child(
                row()
                    .justify_between()
                    .gap(px(12.0))
                    .px(px(2.0))
                    .pb(px(8.0))
                    .child(div().child(Label::new(matrix.y_label.clone()).small(true).color(t.text_secondary)))
                    .child(div().child(Label::new(matrix.x_label.clone()).small(true).color(t.text_secondary))),
            )
            .child(
                ScrollArea::new("record matrix")
                    .axis(ScrollAxis::Both)
                    .max_h(px(210.0))
                    .child(
                        column()
                            .min_w(relative(1.0))
                            .gap(px(6.0))
                            .px(px(2.0))
                            .pb(px(3.0))
                            .child(header)
                            .children(rows),
                    ),
            )
            .into_any_element()
    }

    fn stepper(&self, stepper: &KeyStepper, cx: &mut Context<Self>) -> Div {
        let session = self.session;
        let axis = stepper.axis;
        let step = |label: &'static str, step: Step, enabled: bool| {
            Button::new(id(format!("{} {label}", stepper.label)), label)
                .disabled(!enabled)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |wb| wb.step_key(session, axis, step)).ok();
                }))
        };
        row()
            .gap(px(8.0))
            .mt(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.0))
                    .child(stepper.label.clone()),
            )
            .child(step(stepper.previous_label, Step::Previous, stepper.previous))
            .child(step(stepper.next_label, Step::Next, stepper.next))
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("record_keys");
        match self.data(cx) {
            Some(KeysView::Shelf(shelf)) => self.shelf(&shelf, cx),
            Some(KeysView::Empty(empty)) => column().child(empty_state(&empty)),
            None => div(),
        }
    }
}

fn pose_hint(text: &'static str) -> Div {
    div().child(Label::new(text).small(true).color(TOKENS.text_dim))
        .mt(px(10.0))
        .line_height(relative(1.6))
}

/// The panel's data from the workbench.
fn read(workbench: &Workbench, session: SessionId) -> Option<KeysView> {
    workbench
        .replica(session)
        .and_then(Replica::record_dock)
        .map(|dock| dock.keys)
}
