//! The Animations panel: the model's clips, each played in this tab only,
//! with the playing clip's place moving as frames are drawn.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::panels::animations::{AnimationsView, ClipRow, Playhead};
use catchlight_ui::gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px,
};
use catchlight_ui::{Icon, IconButton, TOKENS, column, row, tooltip};

use super::official::{
    alpha, empty_state, extension_warnings, hover_tint, id, small, unread, warning_mark,
};
use crate::bench::Bench;

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    /// The panel's data as of [`Workbench::changes`] and the clip then
    /// playing, which a clip that ends changes without an edit.
    ///
    /// [`Workbench::changes`]: catchlight_editor_workbench::Workbench::changes
    seen: Option<((u64, Option<String>), AnimationsView)>,
    warnings_open: Option<bool>,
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
            // The bench also notifies as each frame of a playing clip is
            // drawn, which moves the playhead.
            _observing: cx.observe(&bench, |_, _, cx| cx.notify()),
            bench,
            session,
            seen: None,
            warnings_open: None,
        }
    }

    fn data(&mut self, cx: &Context<Self>) -> Option<(AnimationsView, Option<Playhead>)> {
        let workbench = self.bench.read(cx).workbench();
        let replica = workbench.replica(self.session)?;
        let playhead = replica.playhead();
        let key = (workbench.changes(), playhead.as_ref().map(|p| p.name.clone()));
        if let Some((at, data)) = &self.seen
            && *at == key
        {
            return Some((data.clone(), playhead));
        }
        let data = replica.animations();
        self.seen = Some((key, data.clone()));
        Some((data, playhead))
    }

    fn clip(&self, clip: &ClipRow, playhead: Option<&Playhead>, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let name = clip.name.clone();
        let play = IconButton::new(
            id(format!("clip {name} play")),
            if clip.playing { Icon::Stop } else { Icon::Play },
            clip.action.clone(),
        )
        .compact(true)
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
                .child(small(at.text.clone(), t.accent))
                .child(small(at.frame_text.clone(), t.text_dim)),
            None => row()
                .flex_none()
                .child(small(clip.length_text.clone(), t.text_secondary)),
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
            frame.hover(|style| style.bg(hover_tint()))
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
                small(clip.lanes.clone(), t.text_dim)
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis(),
            )
            .child(time)
            .into_any_element()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((data, playhead)) = self.data(cx) else {
            return div().into_any_element();
        };
        let data = match data {
            AnimationsView::Unread(why) => return unread(&why).into_any_element(),
            AnimationsView::Read(data) => data,
        };
        let warnings = extension_warnings(
            "animations",
            &data.warnings,
            self.warnings_open,
            cx.listener(|this, open: &bool, _, cx| {
                this.warnings_open = Some(*open);
                cx.notify();
            }),
        );
        let clips: Vec<AnyElement> = data
            .clips
            .iter()
            .map(|clip| self.clip(clip, playhead.as_ref(), cx))
            .collect();
        column()
            .pb(px(10.0))
            .children(warnings)
            .children(data.empty.as_ref().map(empty_state))
            .child(column().gap(px(1.0)).px(px(8.0)).children(clips))
            .into_any_element()
    }
}
