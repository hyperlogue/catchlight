//! The Animations panel: the model's clips, each played in this tab only,
//! with the playing clip's place moving as frames are drawn.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::panels::animations::{AnimationsView, ClipRow, Playhead};
use catchlight_ui::gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Window, div, px,
};
use catchlight_ui::{Icon, IconButton, Label, TOKENS, alpha, column, row, tooltip};

use super::official::{empty_state, extension_warnings, id, unread, warning_mark};
use crate::bench::Bench;

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    /// The clips, and where the playing one is, which moves as each of its
    /// frames is drawn.
    watch: super::Watch<(AnimationsView, Option<Playhead>)>,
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

    fn data(&mut self, cx: &Context<Self>) -> Option<(AnimationsView, Option<Playhead>)> {
        self.watch.get(&self.bench, cx).map(|data| (*data).clone())
    }

    fn clip(&self, clip: &ClipRow, playhead: Option<&Playhead>, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let name = clip.name.clone();
        let play = IconButton::new(
            id(format!("clip {name} play")),
            if clip.playing { Icon::Stop } else { Icon::Play },
            clip.action.clone(),
        )
        .round(true)
        .selected(clip.playing)
        .on_click(cx.listener(move |this, _, _, cx| {
            let session = this.session;
            let name = name.clone();
            this.bench.update(cx, |bench, cx| {
                bench.act(cx, |workbench| workbench.toggle_clip(session, &name));
            });
        }));
        let time = match playhead.filter(|p| clip.playing && p.name == clip.name) {
            Some(at) => row()
                .flex_none()
                .gap(px(8.0))
                .child(Label::new(at.text.clone()).small(true).color(t.accent))
                .child(Label::new(at.frame_text.clone()).small(true).color(t.text_dim)),
            None => row()
                .flex_none()
                .child(Label::new(clip.length_text.clone()).small(true).color(t.text_secondary)),
        };
        let mut frame = row()
            .id(id(format!("clip {}", clip.name)))
            .gap(px(8.0))
            .min_w_0()
            .min_h(px(32.0))
            .pl(px(4.0))
            .pr(px(10.0))
            .rounded(t.radius)
            .border_1()
            .border_color(alpha(t.warn, 0.0));
        frame = if clip.playing {
            frame.bg(t.accent_soft)
        } else {
            frame.hover(|style| style.bg(TOKENS.row_hover))
        };
        if !clip.warnings.is_empty() {
            frame = frame.border_color(alpha(t.warn, 0.35));
        }
        frame
            .child(play)
            .child(
                div()
                    .id(id(format!("clip {} name", clip.name)))
                    .flex_shrink(1.0)
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text)
                    .tooltip(tooltip(clip.name.clone()))
                    .child(clip.name.clone()),
            )
            .children(warning_mark(format!("clip {} warned", clip.name), &clip.warnings))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(Label::new(clip.lanes.clone()).small(true).color(t.text_dim)),
            )
            .child(time)
            .into_any_element()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("animations");
        let Some((data, playhead)) = self.data(cx) else {
            return div().into_any_element();
        };
        let data = match data {
            AnimationsView::Unread(why) => return unread(&why).into_any_element(),
            AnimationsView::Read(data) => data,
        };
        let warnings = extension_warnings("animations", &data.warnings);
        let clips: Vec<AnyElement> = data
            .clips
            .iter()
            .map(|clip| self.clip(clip, playhead.as_ref(), cx))
            .collect();
        column()
            .pb(px(10.0))
            .child(warnings)
            .children(data.empty.as_ref().map(empty_state))
            .child(column().gap(px(1.0)).px(px(8.0)).children(clips))
            .into_any_element()
    }
}

/// The panel's data from the workbench.
fn read(workbench: &Workbench, session: SessionId) -> Option<(AnimationsView, Option<Playhead>)> {
    let replica = workbench.replica(session)?;
    Some((replica.animations(), replica.playhead()))
}
