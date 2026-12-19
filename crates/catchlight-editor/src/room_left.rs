//! The review room's left panel: Inspect folded atop the Clip and Pose
//! tabs, each scrolling on its own; and the look tools at the viewport's
//! top-left corner.

use catchlight_editor_workbench::Replica;
use catchlight_editor_workbench::chrome::{Control, WindowAction};
use catchlight_editor_workbench::room::{InspectTab, Instrument, RoomLayout};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use catchlight_ui::{Edge, Icon, IconButton, Split, TOKENS, column, row, tooltip};

use crate::chrome::island;
use crate::controls;
use crate::panels::Slot;
use crate::shell::Shell;
use crate::view::{Shown, index_of, panel_frame, strip};

/// The left panel's width, and the least and most a drag gives it.
pub const LEFT_WIDTH: f32 = 280.0;
pub const LEFT_LIMITS: (f32, f32) = (220.0, 420.0);

/// Inspect's share of the panel's height as it unfolds.
const INSPECT_SHARE: f32 = 0.45;
const HEADER_HEIGHT: f32 = 32.0;

impl Shell {
    /// The left panel's width: the person's, once dragged and remembered.
    pub(crate) fn room_left_width(&self, cx: &Context<Self>) -> Pixels {
        self.layout.room_left.unwrap_or_else(|| {
            px(self
                .bench
                .read(cx)
                .workbench()
                .left_panel_width()
                .map_or(LEFT_WIDTH, |width| width as f32))
        })
    }

    /// Keeps the width the person dragged to, and remembers it once the
    /// drag rests.
    pub(crate) fn resize_room_left(&mut self, width: Pixels, cx: &mut Context<Self>) {
        self.layout.room_left = Some(width);
        cx.notify();
        self.remember_left = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(400))
                .await;
            this.update(cx, |this, cx| {
                this.act(cx, |workbench| {
                    workbench.remember_left_panel(f32::from(width).round() as u32);
                });
            })
            .ok();
        }));
    }

    pub(crate) fn room_left(
        &mut self,
        shown: &Shown,
        room: &RoomLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let header = self.inspect_header(room, cx);
        let tabs = self.instruments(shown, room, window, cx);
        if !room.inspect {
            return panel_frame().child(header).child(tabs);
        }
        let slot = match room.inspect_tab {
            InspectTab::Model => Slot::Inspect,
            InspectTab::History => Slot::History,
        };
        let view = self
            .panels
            .view(slot, shown.session, &self.bench, window, cx);
        let inspect = column()
            .size_full()
            .min_h_0()
            .child(header)
            .child(div().flex_1().min_h_0().child(view));
        // The body under the top bar and over the status bar, less the
        // panel's own frame.
        let tall = f32::from(window.viewport_size().height) - 44.0 - 24.0 - 2.0;
        let height = self
            .layout
            .inspect
            .unwrap_or_else(|| px((tall * INSPECT_SHARE).round()));
        panel_frame().child(
            Split::new("inspect-split", Edge::Top, height)
                .limits(px(HEADER_HEIGHT * 3.0), px((tall - 140.0).max(160.0)))
                .default_size(px((tall * INSPECT_SHARE).round()))
                .on_resize(cx.listener(|this, size: &Pixels, _, cx| {
                    this.layout.inspect = Some(*size);
                    cx.notify();
                }))
                .pane(inspect)
                .rest(
                    column()
                        .size_full()
                        .min_h_0()
                        .border_t_1()
                        .border_color(TOKENS.border)
                        .child(tabs),
                ),
        )
    }

    /// Inspect's row: its chevron and name fold it, and unfolded its Model
    /// and History tabs follow.
    fn inspect_header(&self, room: &RoomLayout, cx: &mut Context<Self>) -> AnyElement {
        let t = &TOKENS;
        let open = room.inspect;
        let fold = row()
            .id("inspect-fold")
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(6.0))
            .px(px(8.0))
            .cursor_pointer()
            .hover(|style| style.bg(TOKENS.row_hover))
            .tooltip(tooltip(room.inspect_title))
            .on_click(cx.listener(|this, _, window, cx| {
                this.run(WindowAction::Inspect, window, cx);
            }))
            .child(
                if open { Icon::Down } else { Icon::Chevron }
                    .sized(px(12.0))
                    .text_color(t.text_dim),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(catchlight_ui::gpui::FontWeight::MEDIUM)
                    .text_color(if open { t.text } else { t.text_secondary })
                    .child("Inspect"),
            );
        let tabs = open.then(|| {
            strip("inspect-tabs", &room.inspect_tabs, |_| None).on_select(cx.listener(
                |this, value: &SharedString, _, cx| {
                    let Some(index) = index_of(value) else {
                        return;
                    };
                    this.act(cx, |workbench| {
                        let tab = workbench
                            .room_layout()
                            .and_then(|room| room.inspect_tabs.get(index).map(|b| b.tab));
                        if let Some(tab) = tab {
                            workbench.choose_inspect_tab(tab);
                        }
                    });
                },
            ))
        });
        row()
            .flex_none()
            .h(px(HEADER_HEIGHT))
            .items_center()
            .border_b_1()
            .border_color(t.border)
            .child(fold)
            .children(tabs.map(|tabs| div().flex_none().pr(px(4.0)).child(tabs)))
            .into_any_element()
    }

    /// The Clip and Pose tabs, the chosen one's panel under them.
    fn instruments(
        &mut self,
        shown: &Shown,
        room: &RoomLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let instruments: Vec<Instrument> =
            room.instruments.iter().map(|button| button.tab).collect();
        let tabs = strip("instrument-tabs", &room.instruments, |instrument| {
            Some(match instrument {
                Instrument::Clip => Icon::Film,
                Instrument::Pose => Icon::Control,
            })
        })
        .on_select(cx.listener(move |this, value: &SharedString, _, cx| {
            let Some(&instrument) = index_of(value).and_then(|i| instruments.get(i)) else {
                return;
            };
            this.act(cx, |workbench| workbench.choose_instrument(instrument));
        }));
        let slot = match room.instrument {
            Instrument::Clip => Slot::Clips,
            Instrument::Pose => Slot::Pose,
        };
        let view = self
            .panels
            .view(slot, shown.session, &self.bench, window, cx);
        column()
            .flex_1()
            .size_full()
            .min_h_0()
            .child(tabs)
            .when(room.instrument == Instrument::Pose, |column| {
                column.child(self.pose_actions(shown, cx))
            })
            .child(div().flex_1().min_h_0().child(view))
            .into_any_element()
    }

    /// Play sweep, Pause motion and Reset pose, as icons.
    fn pose_actions(&self, shown: &Shown, cx: &mut Context<Self>) -> AnyElement {
        let workspace = &shown.workspace;
        let sweep = &workspace.sweep;
        let mut actions = row()
            .flex_none()
            .gap(px(2.0))
            .px(px(8.0))
            .pt(px(6.0))
            .child(
                IconButton::new(
                    "pose-sweep",
                    controls::icon(sweep.icon).unwrap_or(Icon::Play),
                    sweep.title.unwrap_or(sweep.label),
                )
                .selected(sweep.playing)
                .disabled(!sweep.enabled)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.on_replica(cx, Replica::toggle_sweep);
                })),
            );
        if let Some(motion) = &workspace.motion {
            let pause = !motion.active;
            actions = actions.child(
                IconButton::new(
                    "pose-motion",
                    controls::icon(motion.icon).unwrap_or(Icon::Pause),
                    motion.title,
                )
                .selected(motion.active)
                .disabled(!motion.enabled)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.on_replica(cx, |replica| replica.pause_motion(pause));
                })),
            );
        }
        actions
            .child(
                IconButton::new("pose-reset", Icon::Reset, "Reset pose")
                    .disabled(!workspace.reset_pose)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run(WindowAction::ResetPose, window, cx);
                    })),
            )
            .into_any_element()
    }

    /// Look and Nudge at the viewport's top-left corner.
    /// The look tools' island, which the viewport's top bar places at its
    /// left so the held-version banner beside it never covers it.
    pub(crate) fn look_tools(&self, tools: &[Control; 2], cx: &mut Context<Self>) -> Stateful<Div> {
        let mut bar = island("look-tools", cx).relative().flex_none();
        for (index, control) in tools.iter().enumerate() {
            let shortcut = control
                .shortcut
                .map_or_else(String::new, |s| format!(" ({})", s.key));
            bar = bar.child(
                self.button(("look-tool", index), control, cx)
                    .tooltip(format!("{}{shortcut}", control.label)),
            );
        }
        bar
    }
}
