//! The Clip instrument: the round's review clips and the model's animations
//! beside the held clip's transport and timeline, where a drag chooses a
//! span and the comments on the clip show as markers.

use std::cell::Cell;
use std::rc::Rc;

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::room::clips::{
    ClipCamera, ClipItem, ClipList, ClipRef, Looping, Marker, MarkerState, Speed, Timeline,
    Transport,
};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, AppContext as _, Bounds, Context, Div, Empty, Entity, FontWeight,
    InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Render, Rgba,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px, relative,
};
use catchlight_ui::{
    Button, ButtonVariant, Icon, IconButton, Label, Segment, Segmented, TOKENS, column, row,
    tooltip,
};

use super::official::id;
use crate::bench::Bench;

pub struct View {
    bench: Entity<Bench>,
    session: SessionId,
    watch: super::Watch<Timeline>,
    /// Where the track was last laid out, in the window.
    track: Rc<Cell<Option<Bounds<Pixels>>>>,
}

/// What a drag on the track carries.
struct Scrub;

const TRACK_HEIGHT: f32 = 30.0;

const fn speed_value(speed: Speed) -> &'static str {
    match speed {
        Speed::Quarter => "quarter",
        Speed::Half => "half",
        Speed::Full => "full",
    }
}

const fn loop_value(looping: Looping) -> &'static str {
    match looping {
        Looping::Off => "off",
        Looping::Whole => "whole",
        Looping::Span => "span",
    }
}

const fn marker_color(state: MarkerState) -> Rgba {
    match state {
        MarkerState::Unsent => TOKENS.warn,
        MarkerState::Sent => TOKENS.accent,
        MarkerState::Answered => TOKENS.agent,
    }
}

/// Seconds at window `x` along a track of `bounds` showing `length` seconds.
fn seconds_at(bounds: Bounds<Pixels>, x: Pixels, length: f32) -> f32 {
    let width = f32::from(bounds.size.width);
    if width <= 0.0 {
        return 0.0;
    }
    (f32::from(x - bounds.origin.x) / width).clamp(0.0, 1.0) * length
}

fn fraction(time: f32, length: f32) -> f32 {
    if length > 0.0 {
        (time / length).clamp(0.0, 1.0)
    } else {
        0.0
    }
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
            track: Rc::default(),
        }
    }

    fn act<R>(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Workbench) -> R) -> R {
        self.bench
            .update(cx, |bench, cx| bench.act(cx, |workbench| action(workbench)))
    }

    fn item(&self, item: &ClipItem, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let session = self.session;
        let clip = item.clip.clone();
        let key = match &item.clip {
            ClipRef::Review(clip) => format!("review {clip}"),
            ClipRef::Animation(name) => format!("animation {name}"),
        };
        let mut line = row()
            .id(id(format!("clip item {key}")))
            .gap(px(6.0))
            .min_w_0()
            .h(px(26.0))
            .px(px(6.0))
            .rounded(t.radius)
            .cursor_pointer()
            .when(item.selected, |line| line.bg(t.accent_soft))
            .when(!item.selected, |line| line.hover(|style| style.bg(TOKENS.row_hover)))
            .on_click(cx.listener(move |this, _, _, cx| {
                let clip = clip.clone();
                this.act(cx, |workbench| {
                    let holding = workbench
                        .clip_timeline(session)
                        .and_then(|timeline| timeline.transport)
                        .is_some_and(|transport| transport.clip == clip);
                    if holding {
                        drop(workbench.toggle_clip_play(session));
                    } else if workbench.hold_clip(session, clip).is_ok() {
                        drop(workbench.play_clip(session));
                    }
                });
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.0))
                    .text_color(if item.selected { t.text } else { t.text_secondary })
                    .child(item.title.clone()),
            );
        if let Some(note) = &item.note {
            line = line.tooltip(tooltip(note.clone()));
        }
        if item.comments > 0 {
            line = line.child(
                row()
                    .gap(px(2.0))
                    .child(Icon::Comment.sized(px(11.0)).text_color(t.text_dim))
                    .child(Label::new(item.comments.to_string()).small(true).color(t.text_dim)),
            );
        }
        line.child(
            Label::new(item.length_text.clone())
                .small(true)
                .color(t.text_dim),
        )
        .into_any_element()
    }

    fn list(&self, list: &ClipList, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let heading = |text: String| {
            div()
                .px(px(6.0))
                .pt(px(6.0))
                .pb(px(2.0))
                .text_size(px(11.0))
                .text_color(t.text_dim)
                .child(text)
        };
        let mut items = column()
            .id("clip-list")
            .w(px(240.0))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .pr(px(6.0))
            .border_r_1()
            .border_color(t.divider);
        if let Some(empty) = list.empty {
            items = items.child(div().p(px(6.0)).child(Label::hint(empty).small(true)));
        }
        for group in &list.groups {
            items = items.child(heading(group.heading.clone()));
            for item in &group.clips {
                items = items.child(self.item(item, cx));
            }
        }
        if !list.animations.is_empty() {
            items = items.child(heading("The model's animations".to_owned()));
            for item in &list.animations {
                items = items.child(self.item(item, cx));
            }
        }
        items.into_any_element()
    }

    fn controls(&self, transport: &Transport, cx: &mut Context<Self>) -> Div {
        let t = &TOKENS;
        let session = self.session;
        let play = IconButton::new(
            "timeline-play",
            if transport.playing {
                Icon::Pause
            } else {
                Icon::Play
            },
            transport.play.title,
        )
        .round(true)
        .selected(transport.playing)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.act(cx, |workbench| drop(workbench.toggle_clip_play(session)));
        }));
        let step = |key: &'static str, glyph: &'static str, title: &'static str, by: i32| {
            Button::new(key, glyph)
                .compact(true)
                .tooltip(title)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| drop(workbench.step_clip(session, by)));
                }))
        };
        let mut speeds = Segmented::new("timeline-speed").compact(true);
        for chip in &transport.speeds {
            speeds = speeds.segment(Segment::new(speed_value(chip.speed), chip.label));
            if chip.active {
                speeds = speeds.selected(speed_value(chip.speed));
            }
        }
        let speeds = speeds.on_change(cx.listener(move |this, value: &SharedString, _, cx| {
            let Some(speed) = Speed::ALL
                .into_iter()
                .find(|s| speed_value(*s) == value.as_ref())
            else {
                return;
            };
            this.act(cx, |workbench| drop(workbench.set_clip_speed(session, speed)));
        }));
        let mut loops = Segmented::new("timeline-loop").compact(true);
        for chip in &transport.loops {
            loops = loops.segment(
                Segment::new(loop_value(chip.looping), chip.label).disabled(!chip.enabled),
            );
            if chip.active {
                loops = loops.selected(loop_value(chip.looping));
            }
        }
        let loops = loops.on_change(cx.listener(move |this, value: &SharedString, _, cx| {
            let looping = match value.as_ref() {
                "off" => Looping::Off,
                "whole" => Looping::Whole,
                _ => Looping::Span,
            };
            this.act(cx, |workbench| drop(workbench.set_clip_loop(session, looping)));
        }));
        let camera = transport.camera.as_ref().map(|toggle| {
            Segmented::new("timeline-camera")
                .compact(true)
                .segment(Segment::new("clip", toggle.clip_label))
                .segment(Segment::new("mine", toggle.mine_label))
                .selected(match toggle.camera {
                    ClipCamera::Clip => "clip",
                    ClipCamera::Mine => "mine",
                })
                .on_change(cx.listener(move |this, value: &SharedString, _, cx| {
                    let camera = if value.as_ref() == "clip" {
                        ClipCamera::Clip
                    } else {
                        ClipCamera::Mine
                    };
                    this.act(cx, |workbench| drop(workbench.set_clip_camera(session, camera)));
                }))
        });
        row()
            .gap(px(8.0))
            .flex_wrap()
            .child(play)
            .child(step(
                "timeline-back",
                "‹",
                transport.step_back.title,
                -1,
            ))
            .child(step(
                "timeline-forward",
                "›",
                transport.step_forward.title,
                1,
            ))
            .child(
                div()
                    .min_w(px(92.0))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text)
                    .child(transport.time_text.clone()),
            )
            .child(Label::new(transport.frame_text.clone()).small(true).color(t.text_dim))
            .child(speeds)
            .child(loops)
            .children(camera)
    }

    fn marker(&self, marker: &Marker, length: f32, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session;
        let color = marker_color(marker.state);
        let (thread, comment) = (marker.thread, marker.comment);
        let left = relative(fraction(marker.from, length));
        let mut mark = div()
            .id(id(format!("marker {}", marker.comment)))
            .absolute()
            .left(left)
            .cursor_pointer()
            .tooltip(tooltip(marker.title.clone()))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.act(cx, |workbench| drop(workbench.open_marker(session, thread, comment)));
            }));
        mark = match marker.to {
            Some(to) => mark
                .top(px(TRACK_HEIGHT - 9.0))
                .w(relative(fraction(to, length) - fraction(marker.from, length)))
                .h(px(6.0))
                .rounded(px(3.0))
                .bg(color),
            None => mark
                .top(px(TRACK_HEIGHT - 11.0))
                .ml(px(-5.0))
                .size(px(10.0))
                .rounded_full()
                .bg(color),
        };
        if marker.focused {
            mark = mark.border_2().border_color(TOKENS.text);
        }
        mark.into_any_element()
    }

    fn track(&self, transport: &Transport, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let session = self.session;
        let length = transport.length.max(transport.timestep);
        let probe = {
            let track = self.track.clone();
            canvas(move |bounds, _, _| track.set(Some(bounds)), |_, (), _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full()
        };
        let mut lane = div()
            .id("timeline-track")
            .relative()
            .h(px(TRACK_HEIGHT))
            .rounded(t.radius)
            .bg(t.well)
            .cursor_pointer()
            .child(probe);
        if let Some(span) = &transport.span {
            lane = lane.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(fraction(span.from, length)))
                    .w(relative(fraction(span.to, length) - fraction(span.from, length)))
                    .bg(t.accent_soft)
                    .border_l_1()
                    .border_r_1()
                    .border_color(t.accent),
            );
        }
        for tick in &transport.ticks {
            lane = lane.child(
                div()
                    .absolute()
                    .left(relative(fraction(tick.time, length)))
                    .top_0()
                    .h(px(8.0))
                    .w(px(1.0))
                    .bg(t.border_strong),
            );
            // The last label sits before its tick, inside the track.
            let at = fraction(tick.time, length);
            let label = div()
                .absolute()
                .top(px(1.0))
                .whitespace_nowrap()
                .text_size(px(9.5))
                .text_color(t.text_dim)
                .child(tick.label.clone());
            lane = lane.child(if at > 0.97 {
                label.right(relative(1.0 - at)).mr(px(3.0))
            } else {
                label.left(relative(at)).ml(px(3.0))
            });
        }
        for marker in &transport.markers {
            lane = lane.child(self.marker(marker, length, cx));
        }
        lane = lane.child(
            div()
                .absolute()
                .top(px(-2.0))
                .bottom(px(-2.0))
                .left(relative(fraction(transport.time, length)))
                .ml(px(-1.0))
                .w(px(2.0))
                .bg(t.text),
        );
        let pressed = self.track.clone();
        lane.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                let Some(bounds) = pressed.get() else {
                    return;
                };
                let at = seconds_at(bounds, event.position.x, length);
                this.act(cx, |workbench| drop(workbench.timeline_press(session, at)));
            }),
        )
        .on_drag(Scrub, |_, _, _, cx| cx.new(|_| Empty))
        .on_drag_move::<Scrub>(cx.listener(move |this, event: &catchlight_ui::gpui::DragMoveEvent<Scrub>, _, cx| {
            let at = seconds_at(event.bounds, event.event.position.x, length);
            this.act(cx, |workbench| drop(workbench.timeline_drag(session, at)));
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.act(cx, |workbench| drop(workbench.timeline_release(session)));
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.act(cx, |workbench| drop(workbench.timeline_release(session)));
            }),
        )
        .into_any_element()
    }

    fn transport(&self, transport: &Transport, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let session = self.session;
        let head = row()
            .gap(px(8.0))
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text)
                    .child(transport.title.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .children(
                        transport
                            .note
                            .clone()
                            .map(|note| Label::new(note).small(true).color(t.text_dim)),
                    ),
            )
            .child(
                Button::new("timeline-comment", transport.comment.clone())
                    .icon(Icon::Comment)
                    .compact(true)
                    .variant(ButtonVariant::Primary)
                    .disabled(matches!(transport.clip, ClipRef::Animation(_)))
                    .tooltip(transport.comment_title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(cx, |workbench| drop(workbench.comment_at_playhead(session)));
                    })),
            );
        let mut foot = row().gap(px(8.0)).min_h(px(22.0));
        if let Some(span) = &transport.span {
            foot = foot
                .child(Label::new(span.text.clone()).small(true).color(t.accent))
                .child(
                    Button::new("timeline-span-clear", span.clear)
                        .compact(true)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(cx, |workbench| drop(workbench.clear_span(session)));
                        })),
                );
        }
        if let Some(silent) = transport.silent {
            foot = foot.child(Label::hint(silent).small(true));
        }
        column()
            .flex_1()
            .min_w_0()
            .gap(px(8.0))
            .pl(px(10.0))
            .child(head)
            .child(self.controls(transport, cx))
            .child(self.track(transport, cx))
            .child(foot)
            .into_any_element()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("timeline");
        let Some(timeline) = self.watch.get(&self.bench, cx) else {
            return div().into_any_element();
        };
        let timeline = (*timeline).clone();
        let right = match (&timeline.transport, timeline.pick) {
            (Some(transport), _) => self.transport(transport, cx),
            (None, pick) => div()
                .flex_1()
                .p(px(12.0))
                .children(pick.map(Label::hint))
                .into_any_element(),
        };
        row()
            .size_full()
            .items_start()
            .p(px(8.0))
            .child(self.list(&timeline.list, cx))
            .child(right)
            .into_any_element()
    }
}

/// The instrument's data from the workbench.
fn read(workbench: &Workbench, session: SessionId) -> Option<Timeline> {
    workbench.clip_timeline(session)
}
