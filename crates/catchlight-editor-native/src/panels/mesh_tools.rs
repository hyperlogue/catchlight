//! Mesh mode's tools above the viewport: move, add and connect, what the
//! canvas shows, the artwork's opacity, and deleting the selected vertices.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::Replica;
use catchlight_editor_workbench::mesh::{MeshCanvasView, MeshTools, ToolButton};
use catchlight_ui::gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use catchlight_ui::{Button, Icon, IconButton, Keys, Label, Slider, TOKENS, row, tooltip};

use crate::bench::Bench;
use crate::controls::icon;

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    seen: Option<(u64, Option<(MeshTools, MeshCanvasView)>)>,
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

    fn data(&mut self, cx: &Context<Self>) -> Option<(MeshTools, MeshCanvasView)> {
        let workbench = self.bench.read(cx).workbench();
        let changes = workbench.changes();
        if let Some((at, data)) = &self.seen
            && *at == changes
        {
            return data.clone();
        }
        let data = workbench
            .replica(self.session)
            .and_then(Replica::mesh_view)
            .map(|view| (view.tools, view.canvas));
        self.seen = Some((changes, data.clone()));
        data
    }

    fn on_replica(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Replica)) {
        let session = self.session;
        self.bench.update(cx, |bench, cx| {
            bench.act(cx, |workbench| {
                if let Some(replica) = workbench.replica_mut(session) {
                    action(replica);
                }
            });
        });
    }

    fn tool(&self, button: &ToolButton, cx: &mut Context<Self>) -> Button {
        let tool = button.tool;
        Button::new(SharedString::from(button.label), button.label)
            .icon(icon(button.icon).unwrap_or(Icon::Select))
            .selected(button.pressed)
            .disabled(!button.enabled)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(tool) = tool {
                    this.on_replica(cx, |replica| {
                        replica.set_mesh_tool(tool);
                    });
                }
            }))
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::renders::note("mesh_tools");
        let Some((tools, canvas)) = self.data(cx) else {
            return div();
        };
        let t = &TOKENS;
        let buttons: Vec<Button> = tools.tools.iter().map(|b| self.tool(b, cx)).collect();
        let delete = &tools.delete;
        let delete_label = match delete.shortcut {
            Some(shortcut) => format!(
                "{} ({})",
                delete.label,
                shortcut.text(matches!(Keys::native(), Keys::Mac))
            ),
            None => delete.label.to_owned(),
        };
        // The web shows the caption and the opacity over its mesh canvas
        // (mesh-editor.tsx:420-444); nothing of ours sits over the viewport.
        let text = format!("{} · {}", canvas.caption, canvas.subcaption);
        // Truncated to fit the bar; the whole of it shows on hover.
        let caption = row()
            .min_w_0()
            .gap(px(6.0))
            .child(
                icon(canvas.caption_icon)
                    .unwrap_or(Icon::Part)
                    .sized(px(13.0))
                    .text_color(t.text_dim)
                    .flex_none(),
            )
            .child(
                div()
                    .id("mesh caption")
                    .tooltip(tooltip(text.clone()))
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(
                        Label::hint(text)
                            .small(true),
                    ),
            );
        let opacity = &canvas.opacity;
        let slider = row()
            .flex_none()
            .gap(px(8.0))
            .child(Label::hint(opacity.label).small(true))
            .child(
                div().w(px(120.0)).child(
                    Slider::new(
                        "artwork opacity",
                        f64::from(opacity.value),
                        f64::from(opacity.min),
                        f64::from(opacity.max),
                    )
                    .step(f64::from(opacity.step))
                    .on_change(cx.listener(|this, value: &f64, _, cx| {
                        this.on_replica(cx, |replica| {
                            replica.set_artwork_opacity(*value as f32);
                        });
                    })),
                ),
            );
        row()
            .flex_wrap()
            .gap(px(6.0))
            .py(px(8.0))
            .px(px(12.0))
            .children(buttons)
            .child(div().flex_1().min_w(px(12.0)).overflow_hidden().child(caption))
            .child(slider)
            .child(
                IconButton::new(
                    "delete vertices",
                    icon(delete.icon).unwrap_or(Icon::Trash),
                    delete_label,
                )
                .disabled(!delete.enabled)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.on_replica(cx, |replica| {
                        replica.delete_selected_vertices();
                    });
                })),
            )
    }
}
