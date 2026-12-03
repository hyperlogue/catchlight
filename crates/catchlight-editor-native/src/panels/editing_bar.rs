//! The bar over the viewport outside arrange mode: mesh mode's draft with
//! cancel and apply, or record mode's destination with its record button.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::mesh::MeshBar;
use catchlight_editor_workbench::record::{EditingBar, RecordButton};
use catchlight_ui::gpui::{
    App, ClickEvent, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Rgba, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px, relative,
};
use catchlight_ui::{Button, ButtonVariant, Icon, Label, TOKENS, alpha, row};

use crate::bench::Bench;
use crate::controls::icon;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Bar {
    Mesh(MeshBar),
    Record(EditingBar),
}

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    seen: Option<(u64, Option<Bar>)>,
    _observing: Subscription,
}

impl View {
    pub fn new(
        bench: Entity<Bench>,
        session: SessionId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _observing: cx.observe(&bench, |_, _, cx| cx.notify()),
            bench,
            session,
            seen: None,
        }
    }

    fn data(&mut self, cx: &Context<Self>) -> Option<Bar> {
        let workbench = self.bench.read(cx).workbench();
        let changes = workbench.changes();
        if let Some((at, data)) = &self.seen
            && *at == changes
        {
            return data.clone();
        }
        let data = workbench.replica(self.session).and_then(|replica| {
            if let Some(dock) = replica.record_dock() {
                return Some(Bar::Record(dock.bar));
            }
            replica.mesh_view().map(|view| Bar::Mesh(view.bar))
        });
        self.seen = Some((changes, data.clone()));
        data
    }

    fn act<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.bench.update(cx, |bench, cx| bench.act(cx, action))
    }

    fn mesh(&self, bar: &MeshBar, cx: &mut Context<Self>) -> Div {
        let session = self.session;
        let t = &TOKENS;
        frame(alpha(t.accent, 0.09))
            .child(title(
                icon(bar.icon).unwrap_or(Icon::Mesh),
                t.accent,
                bar.title,
                &bar.node,
                bar.detail,
                None,
            ))
            .child(state(bar.state))
            .child(
                row()
                    .flex_none()
                    .gap(px(6.0))
                    .child(
                        Button::new("mesh cancel", bar.cancel.label)
                            .disabled(!bar.cancel.enabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.act(cx, |wb| wb.cancel_mesh(session)).ok();
                            })),
                    )
                    .child(
                        div().min_w(px(88.0)).child(
                            Button::new("mesh apply", bar.apply.label)
                                .variant(ButtonVariant::Primary)
                                .full_width(true)
                                .disabled(!bar.apply.enabled)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    // A refusal is also the draft's error,
                                    // which the inspector shows.
                                    this.act(cx, |wb| wb.apply_mesh(session)).ok();
                                })),
                        ),
                    ),
            )
    }

    fn record(&self, bar: &EditingBar, cx: &mut Context<Self>) -> Div {
        let session = self.session;
        let t = &TOKENS;
        let recording = bar.button.recording;
        let (background, mark) = if recording {
            (t.record_soft, t.record_text)
        } else {
            (alpha(t.accent, 0.09), t.record)
        };
        frame(background)
            .child(title(
                Icon::Key,
                mark,
                bar.title,
                &bar.node,
                &bar.detail,
                recording.then_some(t.record_text),
            ))
            .child(state(bar.state))
            .child(record_button(
                &bar.button,
                cx.listener(move |this, _, _, cx| {
                    this.act(cx, |wb| wb.toggle_record(session)).ok();
                }),
            ))
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.data(cx) {
            Some(Bar::Mesh(bar)) => self.mesh(&bar, cx),
            Some(Bar::Record(bar)) => self.record(&bar, cx),
            None => div(),
        }
    }
}

fn frame(background: Rgba) -> Div {
    row()
        .flex_wrap()
        .gap(px(12.0))
        .py(px(8.0))
        .px(px(12.0))
        .min_h(px(52.0))
        .bg(background)
}

/// The mode's icon, its title and node, and the line under them; all in
/// `recording` colour while recording.
fn title(
    icon: Icon,
    mark: Rgba,
    title: &str,
    node: &str,
    detail: &str,
    recording: Option<Rgba>,
) -> Div {
    let t = &TOKENS;
    row()
        .flex_1()
        .min_w_0()
        .gap(px(10.0))
        .child(icon.sized(px(16.0)).text_color(mark).flex_none())
        .child(
            div()
                .min_w_0()
                .child(
                    row()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(recording.unwrap_or(t.text))
                        .child(SharedString::from(title.to_owned()))
                        .child(
                            div()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(recording.unwrap_or(t.text_secondary))
                                .child(SharedString::from(format!(" · {node}"))),
                        ),
                )
                .child(
                    div().child(Label::new(detail.to_owned()).small(true).color(recording.unwrap_or(t.text_secondary)))
                        .mt(px(3.0))
                        .line_height(relative(1.5)),
                ),
        )
}

fn state(text: &'static str) -> Div {
    div().child(Label::new(text).small(true).color(TOKENS.text_dim)).flex_none().whitespace_nowrap()
}

/// The web's record button: solid record red with a dot, square while
/// recording. Composed here: the library's buttons have no record colour.
fn record_button(
    button: &RecordButton,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let t = &TOKENS;
    let frame = row()
        .id("record button")
        .flex_none()
        .justify_center()
        .gap(px(7.0))
        .min_w(px(136.0))
        .min_h(px(30.0))
        .px(px(12.0))
        .rounded(t.radius)
        .bg(t.record)
        .text_color(t.on_accent)
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(
            div()
                .size(px(9.0))
                .flex_none()
                .bg(t.on_accent)
                .rounded(if button.recording { px(1.0) } else { px(4.5) }),
        )
        .child(button.label);
    if button.enabled {
        frame
            .cursor_pointer()
            .hover(|style| style.bg(TOKENS.record_hover))
            .on_click(on_click)
    } else {
        frame.opacity(0.45)
    }
}
