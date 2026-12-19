//! How the window lays itself out, as the web editor's workspace: the
//! toolbar, the left panel, the viewport with the editing bars over it and
//! the dock under it, the right panel and the status bar.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::chrome::{
    CanvasChrome, Menus, PromptWording, StatusBar, Toolbar, WindowAction,
};
use catchlight_editor_workbench::palette::Palette;
use catchlight_editor_workbench::panels::brief::{BriefView, HowView};
use catchlight_editor_workbench::panels::character_job::{JobChip, JobPanelView};
use catchlight_editor_workbench::panels::review::{AgentPhase, ReviewStatus};
use catchlight_editor_workbench::panels::versions::Banner;
use catchlight_editor_workbench::room::view::{CompareMenu, CompareView};
use catchlight_editor_workbench::room::{ConnectCard, Instrument, RoomLayout, SettingsView};
use catchlight_editor_workbench::workspace::{
    DockPanel, DockTab, LeftTab, NoModel, TabButton, Workspace,
};
use catchlight_editor_workbench::{Cursor, Notice, Prompt, Replica, Workbench};
use catchlight_ui::gpui::prelude::FluentBuilder as _;
use catchlight_ui::gpui::{
    AnyElement, App, ClickEvent, Context, Div, ExternalPaths, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, px,
};
use catchlight_ui::{
    Button, ButtonVariant, CountBadge, Dock, DocumentTab, DocumentTabs, Edge, Icon, IconButton,
    Label, ScrollArea, Split, TOKENS, Tab, TabStrip, column, row,
};

use crate::controls;
use crate::menus;
use crate::panels::Slot;
use crate::panels::official::empty_state;
use crate::shell::Shell;

/// What the window shows of the workbench, read whenever the bench
/// notifies: the window draws again only when it changed, and never reads
/// the bench as it draws, which would draw it again on every notice.
#[derive(Clone, PartialEq)]
pub struct Seen {
    toolbar: Toolbar,
    menus: Menus,
    pub(crate) canvas: CanvasChrome,
    status: StatusBar,
    pub(crate) session: Option<Shown>,
    jobs: Vec<String>,
    /// The character jobs panel, while it is open.
    pub(crate) job_panel: Option<JobPanelView>,
    pub(crate) recent_projects:
        Option<catchlight_editor_workbench::panels::character_job::RecentProjectsView>,
    /// A run going on while the panel is hidden, in the top bar.
    job_chip: Option<JobChip>,
    /// The brief, while it is open.
    pub(crate) brief: Option<BriefView>,
    /// "How it was made", while it is open.
    pub(crate) how: Option<HowView>,
    /// The active tab's banner over the stage.
    pub(crate) banner: Option<Banner>,
    pub(crate) compare: Option<CompareView>,
    /// What the top bar's Compare button opens.
    pub(crate) compare_menu: Option<CompareMenu>,
    pub(crate) prompt: Option<(Prompt, PromptWording)>,
    pub(crate) notice: Option<Notice>,
    pub(crate) palette: Option<Palette>,
    /// The window's chrome while no model is open.
    pub(crate) no_model: Option<NoModel>,
    /// How to attach an agent, while asked for.
    pub(crate) connect: Option<ConnectCard>,
    pub(crate) settings: Option<SettingsView>,
    pub(crate) manual: bool,
}

/// The active tab as the panels around the viewport show it.
#[derive(Clone, PartialEq, Eq)]
pub struct Shown {
    /// The live session, which edits name; the panels read
    /// [`Workbench::shown`] for it.
    pub(crate) session: SessionId,
    pub(crate) workspace: Workspace,
    /// Over the replica the viewport shows.
    pub(crate) cursor: Cursor,
}

impl Seen {
    /// `query` is what the palette's field holds.
    pub(crate) fn of(workbench: &Workbench, query: &str) -> Self {
        let session = workbench.active_replica().and_then(|replica| {
            Some(Shown {
                session: replica.session(),
                workspace: workbench.workspace(replica.session())?,
                cursor: workbench.cursor(replica.session()),
            })
        });
        let banner = workbench
            .active()
            .and_then(|session| workbench.versions_view(session, 0))
            .and_then(|view| view.banner);
        let active = workbench.active();
        let prompt = workbench.prompts().next().map(|prompt| {
            let wording = workbench.prompt_wording(prompt);
            (prompt.clone(), wording)
        });
        Self {
            toolbar: workbench.toolbar(),
            menus: workbench.menus(),
            banner,
            compare: active.and_then(|session| workbench.compare_view(session)),
            compare_menu: active.and_then(|session| workbench.compare_menu(session)),
            prompt,
            notice: workbench.notices().last().cloned(),
            palette: workbench.palette(query),
            no_model: workbench.no_model(),
            connect: workbench.connect_card(),
            settings: workbench.settings_view(),
            manual: workbench.manual_mode(),
            canvas: workbench.canvas_chrome(),
            status: workbench.status_bar(),
            session,
            job_panel: workbench.job_panel_view(),
            recent_projects: workbench.recent_projects_view(),
            job_chip: workbench.job_chip(),
            brief: workbench.brief_view(),
            how: workbench.how_view(),
            jobs: workbench
                .jobs()
                .iter()
                .map(|job| job.label.clone())
                .collect(),
        }
    }
}

/// A tab strip's value for the tab at `index` of its list.
fn index_value(index: usize) -> SharedString {
    index.to_string().into()
}

pub fn index_of(value: &SharedString) -> Option<usize> {
    value.parse().ok()
}

fn session_value(session: SessionId) -> SharedString {
    session.0.to_string().into()
}

fn session_of(value: &SharedString) -> Option<SessionId> {
    value.parse().ok().map(SessionId)
}

/// A strip of the workbench's tabs, with `chosen` hearing the one picked.
pub fn strip<T: Copy + 'static>(
    id: &'static str,
    tabs: &[TabButton<T>],
    icon: impl Fn(T) -> Option<Icon>,
) -> TabStrip {
    let mut strip = TabStrip::new(id);
    for (index, button) in tabs.iter().enumerate() {
        let mut tab = Tab::new(index_value(index), button.label)
            .disabled(!button.enabled)
            .count((button.count > 0).then_some(button.count))
            .attention(button.attention);
        if let Some(icon) = icon(button.tab) {
            tab = tab.icon(icon);
        }
        strip = strip.tab(tab);
        if button.active {
            strip = strip.selected(index_value(index));
        }
    }
    strip
}

const fn dock_icon(tab: DockTab) -> Option<Icon> {
    Some(match tab {
        DockTab::Params => Icon::Settings,
        DockTab::Bindings => Icon::Link,
        DockTab::Controls => Icon::Control,
        DockTab::Expressions => Icon::Face,
        DockTab::Animations => Icon::Film,
        DockTab::Scene => Icon::Composite,
    })
}

const fn instrument_icon(instrument: Instrument) -> Option<Icon> {
    Some(match instrument {
        Instrument::Clip => Icon::Film,
        Instrument::Pose => Icon::Control,
    })
}

/// A side panel's frame, as the web's `data-catchlight-panel`.
pub fn panel_frame() -> Div {
    column()
        .size_full()
        .min_h_0()
        .bg(TOKENS.mantle)
        .border_1()
        .border_color(TOKENS.border)
        .rounded(TOKENS.radius_large)
        .overflow_hidden()
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::frames::timed("shell");
        let seen = self.seen(cx);
        if seen.job_panel.is_none() && seen.recent_projects.is_none() {
            self.release_job_pictures(cx);
        }
        self.panels.begin();
        let toolbar = self.toolbar(&seen, cx);
        let center = self.center(&seen, window, cx);
        let focus = seen
            .session
            .as_ref()
            .is_some_and(|shown| shown.workspace.focus);
        let room = seen
            .session
            .as_ref()
            .and_then(|shown| shown.workspace.room.clone());
        // With no model open outside Manual mode the welcome card stands
        // alone.
        let alone = seen.session.is_none() && !seen.manual;
        let body = if focus || alone {
            center
        } else if let Some(room) = room {
            self.room_body(&seen, &room, center, window, cx)
        } else {
            let left = self.left_panel(&seen, window, cx);
            let right = self.right_panel(&seen, window, cx);
            Split::new("left-split", Edge::Left, self.layout.left)
                .limits(px(180.0), px(400.0))
                .default_size(px(248.0))
                .gap(TOKENS.gutter)
                .on_resize(cx.listener(|this, size: &Pixels, _, cx| {
                    this.layout.left = *size;
                    cx.notify();
                }))
                .pane(left)
                .rest(
                    Split::new("right-split", Edge::Right, self.layout.right)
                        .limits(px(256.0), px(460.0))
                        .default_size(px(304.0))
                        .gap(TOKENS.gutter)
                        .on_resize(cx.listener(|this, size: &Pixels, _, cx| {
                            this.layout.right = *size;
                            cx.notify();
                        }))
                        .pane(right)
                        .rest(center),
                )
                .into_any_element()
        };
        let status = status_bar(&seen);
        let editor = column()
            .id("editor")
            .key_context("Editor")
            .track_focus(&self.focus)
            .size_full()
            .px(TOKENS.gutter)
            .bg(TOKENS.crust)
            .text_color(TOKENS.text)
            .text_size(TOKENS.font_size)
            .on_drop(takes_drops(cx))
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up));
        menus::on_actions(editor, cx)
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(body))
            .child(status)
            .children(self.characters_panel(seen.job_panel.as_ref(), window, cx))
            .children(self.recent_projects_dialog(seen.recent_projects.as_ref(), cx))
            .children(self.connect_card(seen.connect.as_ref(), cx))
            .children(self.settings_dialog(seen.settings.as_ref(), cx))
            .children(self.brief_dialog(seen.brief.as_ref(), window, cx))
            .children(self.how_dialog(seen.how.as_ref(), cx))
            .children(self.prompt_dialog(&seen, cx))
            .children(self.palette(&seen, cx))
            .children(self.toast(&seen, cx))
    }
}

/// Files dropped on the window go to the workbench. An element that
/// occludes hides the window's own handler beneath it, so each takes this
/// too.
pub fn takes_drops(
    cx: &mut Context<Shell>,
) -> impl Fn(&ExternalPaths, &mut Window, &mut App) + 'static {
    cx.listener(|this, dropped: &ExternalPaths, _, cx| {
        cx.stop_propagation();
        this.dropped(dropped.paths().to_vec(), cx);
    })
}

impl Shell {
    fn toolbar(&self, seen: &Seen, cx: &mut Context<Self>) -> AnyElement {
        let toolbar = &seen.toolbar;
        let tabs = toolbar
            .tabs
            .iter()
            .fold(DocumentTabs::new("model-tabs"), |tabs, tab| {
                tabs.tab(
                    DocumentTab::new(session_value(tab.session), tab.title.clone())
                        .close_label(tab.close_label.clone())
                        .dirty(tab.dirty),
                )
            })
            .current(
                toolbar
                    .tabs
                    .iter()
                    .find(|tab| tab.current)
                    .map(|tab| session_value(tab.session)),
            )
            .on_select(cx.listener(|this, value: &SharedString, _, cx| {
                if let Some(session) = session_of(value) {
                    this.act(cx, |workbench| workbench.switch_to(session).ok());
                }
            }))
            .on_close(cx.listener(|this, value: &SharedString, _, cx| {
                if let Some(session) = session_of(value) {
                    this.act(cx, |workbench| workbench.close(session).ok());
                }
            }));
        let new_model = toolbar.new_model;
        let tabs = tabs.on_new(
            new_model.label,
            cx.listener(move |this, _, window, cx| this.run(new_model.action, window, cx)),
        );
        let mut status = row().flex_none().gap(px(6.0));
        if toolbar.versions.is_some() {
            status = status.child(self.versions.clone());
        }
        if let (Some(compare), Some(session)) = (&toolbar.compare, self.active(cx)) {
            let flip = seen.compare.as_ref().and_then(|c| c.flip.as_ref());
            status = status.child(self.compare_button(
                compare,
                seen.compare_menu.as_ref(),
                flip,
                session,
                cx,
            ));
        }
        if let Some(review) = &toolbar.review {
            status = status.child(self.review_status(review, cx));
        }
        status = status.child(self.manual_switch(&toolbar.manual, cx));
        row()
            .flex_none()
            .h(px(44.0))
            .gap(px(10.0))
            .px(px(6.0))
            .child(
                div()
                    .flex_none()
                    .text_size(px(15.0))
                    .font_weight(catchlight_ui::gpui::FontWeight::SEMIBOLD)
                    .child("catchlight"),
            )
            .child(menus::menu_bar(&seen.menus))
            // Sets the menus apart from the model tabs: 12 px clear of
            // each, less the row's own gap.
            .child(
                div()
                    .flex_none()
                    .mx(px(2.0))
                    .w(px(1.0))
                    .h(px(20.0))
                    .bg(TOKENS.border_strong),
            )
            .child(div().flex_shrink_1().min_w(px(140.0)).child(tabs))
            .child(
                row()
                    .flex_none()
                    .gap(px(2.0))
                    .children(
                        toolbar
                            .undo
                            .as_ref()
                            .map(|undo| self.icon_button("undo", undo, cx)),
                    )
                    .children(
                        toolbar
                            .redo
                            .as_ref()
                            .map(|redo| self.icon_button("redo", redo, cx)),
                    ),
            )
            .child(div().flex_1())
            .children(seen.job_chip.as_ref().map(|chip| Self::job_chip(chip, cx)))
            .child(status)
            .children(
                toolbar
                    .edit_copy
                    .as_ref()
                    .map(|control| self.button("edit-copy", control, cx)),
            )
            .into_any_element()
    }

    /// The agent's state, as the web's `ReviewStatus`: opening it shows the
    /// review tab, and its send button sends what waits.
    fn review_status(&self, review: &ReviewStatus, cx: &mut Context<Self>) -> Div {
        let working = review.phase == AgentPhase::Working;
        let dot = match review.phase {
            AgentPhase::Absent => TOKENS.text_dim,
            AgentPhase::Away => TOKENS.warn,
            AgentPhase::Listening => TOKENS.ok,
            AgentPhase::Working => TOKENS.agent,
        };
        let agent = row()
            .id("review")
            .h(px(28.0))
            .px(px(8.0))
            .gap(px(6.0))
            .rounded(TOKENS.radius)
            .border_1()
            .border_color(if working { TOKENS.agent } else { TOKENS.border })
            .bg(if working {
                TOKENS.agent_soft
            } else {
                TOKENS.well
            })
            .cursor_pointer()
            .tooltip(catchlight_ui::tooltip(review.title.clone()))
            .on_click({
                let action = if review.connect {
                    WindowAction::ConnectAgent
                } else {
                    WindowAction::ShowReview
                };
                cx.listener(move |this, _, window, cx| this.run(action, window, cx))
            })
            .child(div().flex_none().size(px(7.0)).rounded_full().bg(dot))
            .child(review.label.clone())
            .when(!review.detail.is_empty(), |agent| {
                agent.child(
                    div()
                        .text_size(TOKENS.font_size_small)
                        .text_color(TOKENS.text_dim)
                        .child(review.detail.clone()),
                )
            })
            .when(review.replied > 0, |agent| {
                agent.child(CountBadge::new(review.replied).attention(review.attention))
            });
        let mut status = row().flex_none().gap(px(4.0)).child(agent);
        if let Some(send) = &review.send {
            status = status.child(
                Button::new("review-send", send.label.clone())
                    .icon(Icon::Send)
                    .variant(ButtonVariant::Primary)
                    .disabled(!send.enabled)
                    .tooltip(send.title)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run(WindowAction::SendReview, window, cx);
                    })),
            );
        }
        status
    }

    fn left_panel(&mut self, seen: &Seen, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let left_tabs = match (&seen.session, &seen.no_model) {
            (Some(shown), _) => &shown.workspace.left_tabs[..],
            (None, Some(none)) => &none.left_tabs[..],
            (None, None) => &[][..],
        };
        let chosen = left_tabs
            .iter()
            .find(|button| button.active)
            .map_or(LeftTab::Structure, |button| button.tab);
        let tabs = strip("left-tabs", left_tabs, |_| None).on_select(cx.listener(
            |this, value: &SharedString, _, cx| {
                let Some(index) = index_of(value) else {
                    return;
                };
                this.act(cx, |workbench| {
                    if let Some(tab) = tab_at(workbench, index, |w| &w.left_tabs, |n| &n.left_tabs)
                    {
                        workbench.choose_left_tab(tab);
                    }
                });
            },
        ));
        let body = match &seen.session {
            Some(shown) => {
                let slot = Slot::left(chosen);
                let view = self
                    .panels
                    .view(slot, shown.session, &self.bench, window, cx)
                    .into_any_element();
                let view = if slot.scrolls_itself() {
                    div().size_full().child(view).into_any_element()
                } else {
                    ScrollArea::new("left-scroll")
                        .size_full()
                        .child(view)
                        .into_any_element()
                };
                let mut body = div().relative().flex_1().min_h_0().child(view);
                if shown.workspace.structure_inert {
                    // Mesh mode holds the panel: it shows, and takes nothing.
                    body = body.opacity(0.5).child(
                        div()
                            .id("left-held")
                            .absolute()
                            .inset_0()
                            .occlude()
                            .on_drop(takes_drops(cx)),
                    );
                }
                body.into_any_element()
            }
            None => match &seen.no_model {
                Some(none) => self.no_model_left(&none.left),
                None => div().into_any_element(),
            },
        };
        panel_frame().child(tabs).child(body)
    }

    fn right_panel(&mut self, seen: &Seen, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let side_tabs = match (&seen.session, &seen.no_model) {
            (Some(shown), _) => &shown.workspace.side_tabs[..],
            (None, Some(none)) => &none.side_tabs[..],
            (None, None) => &[][..],
        };
        let in_room = seen
            .session
            .as_ref()
            .is_some_and(|shown| shown.workspace.room.is_some());
        let tabs = strip("side-tabs", side_tabs, |_| None).on_select(cx.listener(
            |this, value: &SharedString, _, cx| {
                let Some(index) = index_of(value) else {
                    return;
                };
                this.act(cx, |workbench| {
                    if let Some(tab) = tab_at(workbench, index, |w| &w.side_tabs, |n| &n.side_tabs)
                    {
                        workbench.choose_side_tab(tab);
                    }
                });
            },
        ));
        let Some(shown) = &seen.session else {
            let empty = seen.no_model.as_ref().map(|none| empty_state(&none.side));
            return panel_frame().child(tabs).children(empty);
        };
        let view = self.panels.view(
            Slot::side(shown.workspace.side),
            shown.session,
            &self.bench,
            window,
            cx,
        );
        let mut body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(ScrollArea::new("right-scroll").size_full().child(view));
        if shown.workspace.side_inert {
            // A saved version on show holds the panel: it shows, and takes
            // nothing.
            body = body.opacity(0.5).child(
                div()
                    .id("right-held")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_drop(takes_drops(cx)),
            );
        }
        if in_room {
            return panel_frame().child(body);
        }
        panel_frame().child(tabs).child(body)
    }

    /// The review room: the left panel with Inspect and the Clip and Pose
    /// tabs, the stage, and the conversation at the right.
    fn room_body(
        &mut self,
        seen: &Seen,
        room: &RoomLayout,
        center: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let right = self.right_panel(seen, window, cx);
        let width = self
            .bench
            .read(cx)
            .workbench()
            .right_panel_width()
            .map_or(ROOM_SIDE, |width| px(width as f32));
        let rest = Split::new("room-right-split", Edge::Right, width)
            .limits(px(280.0), px(560.0))
            .default_size(ROOM_SIDE)
            .gap(TOKENS.gutter)
            .on_resize(cx.listener(|this, size: &Pixels, _, cx| {
                let width = f32::from(*size).round() as u32;
                this.act(cx, |workbench| workbench.remember_right_panel(width));
                cx.notify();
            }))
            .pane(right)
            .rest(center)
            .into_any_element();
        let Some(shown) = &seen.session else {
            return rest;
        };
        let left = self.room_left(shown, room, window, cx);
        let (min, max) = crate::room_left::LEFT_LIMITS;
        Split::new("room-left-split", Edge::Left, self.room_left_width(cx))
            .limits(px(min), px(max))
            .default_size(px(crate::room_left::LEFT_WIDTH))
            .gap(TOKENS.gutter)
            .on_resize(cx.listener(|this, size: &Pixels, _, cx| {
                this.resize_room_left(*size, cx);
            }))
            .pane(left)
            .rest(rest)
            .into_any_element()
    }

    fn center(&mut self, seen: &Seen, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut stage = column().size_full().min_h_0();
        // gpui clips children to a rectangle, so those at the column's
        // rounded corners round their own; the viewport's are the render
        // thread's (`corners`).
        let inner = TOKENS.radius_large - px(1.0);
        let mut first = true;
        if let Some(shown) = &seen.session {
            for (shows, slot) in [
                (shown.workspace.editing_bar, Slot::EditingBar),
                (shown.workspace.mesh_tools, Slot::MeshTools),
            ] {
                if shows {
                    let view = self
                        .panels
                        .view(slot, shown.session, &self.bench, window, cx);
                    let bar = div().when(first, |bar| bar.rounded_t(inner));
                    first = false;
                    stage = stage.child(
                        bar.flex_none()
                            .bg(TOKENS.mantle)
                            .border_b_1()
                            .border_color(TOKENS.border)
                            .child(view),
                    );
                }
            }
        }
        let nudge = seen
            .session
            .as_ref()
            .and_then(|shown| shown.workspace.room.as_ref()?.nudge.as_ref());
        if let Some(nudge) = nudge {
            let bar = div().when(first, |bar| bar.rounded_t(inner));
            stage = stage.child(
                bar.flex_none()
                    .bg(TOKENS.mantle)
                    .border_b_1()
                    .border_color(TOKENS.border)
                    .child(self.nudge_bar(nudge, cx)),
            );
        }
        stage = stage.child(self.viewport_area(seen, cx));
        let room = seen
            .session
            .as_ref()
            .and_then(|shown| Some((shown.session, shown.workspace.room.as_ref()?)));
        // The review room has no dock: a held clip's rail, or nothing, and
        // with no model open the welcome card alone.
        if room.is_some() || (seen.session.is_none() && !seen.manual) {
            let rail = room.filter(|(_, room)| room.clip_rail).map(|(session, _)| {
                div()
                    .flex_none()
                    .bg(TOKENS.mantle)
                    .border_t_1()
                    .border_color(TOKENS.border)
                    .rounded_b(inner)
                    .child(
                        self.panels
                            .view(Slot::Timeline, session, &self.bench, window, cx),
                    )
            });
            return column()
                .size_full()
                .min_w_0()
                .bg(TOKENS.bg)
                .border_1()
                .border_color(TOKENS.border)
                .rounded(TOKENS.radius_large)
                .overflow_hidden()
                .child(stage)
                .children(rail)
                .into_any_element();
        }
        let dock = self.dock(seen, window, cx).bottom_radius(inner);
        let open = match (&seen.session, &seen.no_model) {
            (Some(shown), _) => shown.workspace.dock_open,
            (None, Some(none)) => none.dock_open,
            (None, None) => true,
        };
        column()
            .size_full()
            .min_w_0()
            .bg(TOKENS.bg)
            .border_1()
            .border_color(TOKENS.border)
            .rounded(TOKENS.radius_large)
            .overflow_hidden()
            .child(
                Split::new("dock-split", Edge::Bottom, self.layout.dock)
                    .limits(px(110.0), px(420.0))
                    .default_size(px(220.0))
                    .collapsed(!open)
                    .on_resize(cx.listener(|this, size: &Pixels, _, cx| {
                        this.layout.dock = *size;
                        cx.notify();
                    }))
                    .rest(stage)
                    .pane(dock),
            )
            .into_any_element()
    }

    fn dock(&mut self, seen: &Seen, window: &mut Window, cx: &mut Context<Self>) -> Dock {
        let (dock_tabs, open, sweep, clip_stop, motion, reset_pose) =
            match (&seen.session, &seen.no_model) {
                (Some(shown), _) => {
                    let workspace = &shown.workspace;
                    (
                        &workspace.dock_tabs[..],
                        workspace.dock_open,
                        &workspace.sweep,
                        workspace.clip_stop.as_ref(),
                        workspace.motion.as_ref(),
                        workspace.reset_pose,
                    )
                }
                (None, Some(none)) => (
                    &none.dock_tabs[..],
                    none.dock_open,
                    &none.sweep,
                    None,
                    None,
                    none.reset_pose,
                ),
                (None, None) => return Dock::new("dock"),
            };
        let room = seen
            .session
            .as_ref()
            .and_then(|shown| shown.workspace.room.as_ref());
        let tabs = match room {
            Some(room) => {
                let instruments: Vec<Instrument> =
                    room.instruments.iter().map(|button| button.tab).collect();
                strip("instrument-tabs", &room.instruments, instrument_icon).on_select(cx.listener(
                    move |this, value: &SharedString, _, cx| {
                        let Some(&instrument) = index_of(value).and_then(|i| instruments.get(i))
                        else {
                            return;
                        };
                        this.act(cx, |workbench| workbench.choose_instrument(instrument));
                    },
                ))
            }
            None => strip("dock-tabs", dock_tabs, dock_icon).on_select(cx.listener(
                |this, value: &SharedString, _, cx| {
                    let Some(index) = index_of(value) else {
                        return;
                    };
                    this.act(cx, |workbench| {
                        if let Some(tab) =
                            tab_at(workbench, index, |w| &w.dock_tabs, |n| &n.dock_tabs)
                        {
                            workbench.choose_dock_tab(tab);
                        }
                    });
                },
            )),
        };
        let body = match (&seen.session, &seen.no_model) {
            (Some(shown), _) => match (Slot::dock(shown.workspace.dock), shown.workspace.dock) {
                (Some(slot), _) => {
                    let view = self
                        .panels
                        .view(slot, shown.session, &self.bench, window, cx);
                    if slot.scrolls_itself() {
                        // Out of the dock's scrolling content, which then
                        // never overflows, and as tall as the dock shows.
                        div().absolute().inset_0().child(view).into_any_element()
                    } else {
                        view.into_any_element()
                    }
                }
                (None, DockPanel::Held(message)) => dock_line(message),
                (None, _) => div().into_any_element(),
            },
            (None, Some(none)) => dock_line(none.dock),
            (None, None) => div().into_any_element(),
        };
        // The tabs and the actions share the header; in a narrower dock the
        // actions show their icon alone, so the tab labels fit.
        let narrow = self
            .placed
            .get()
            .is_some_and(|placed| (placed.size[0] as f32) < 1000.0 * placed.scale);
        let sweep_button = DockAction {
            id: "sweep",
            label: sweep.label.into(),
            icon: sweep.icon,
            title: sweep.title.map(SharedString::from),
            selected: sweep.playing,
            enabled: sweep.enabled,
        }
        .build(
            narrow,
            cx.listener(|this, _, _, cx| {
                this.on_replica(cx, Replica::toggle_sweep);
            }),
        );
        let clip_stop = clip_stop.map(|stop| {
            DockAction {
                id: "clip-stop",
                label: stop.label.clone().into(),
                icon: stop.icon,
                title: Some(stop.title.clone().into()),
                selected: false,
                enabled: true,
            }
            .build(
                narrow,
                cx.listener(|this, _, _, cx| {
                    this.on_replica(cx, Replica::stop);
                }),
            )
        });
        let motion = motion.map(|motion| {
            let pause = !motion.active;
            DockAction {
                id: "motion",
                label: motion.label.into(),
                icon: motion.icon,
                title: Some(motion.title.into()),
                selected: motion.active,
                enabled: motion.enabled,
            }
            .build(
                narrow,
                cx.listener(move |this, _, _, cx| {
                    this.on_replica(cx, |replica| replica.pause_motion(pause));
                }),
            )
        });
        Dock::new("dock")
            .open(open)
            .tabs(tabs)
            .action(sweep_button)
            .when_some(clip_stop, Dock::action)
            .when_some(motion, Dock::action)
            .action(
                IconButton::new("reset-pose", Icon::Reset, "Reset pose")
                    .disabled(!reset_pose)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run(WindowAction::ResetPose, window, cx);
                    })),
            )
            .action(
                IconButton::new(
                    "collapse-dock",
                    if open { Icon::Down } else { Icon::Chevron },
                    if open {
                        "Collapse posing tools"
                    } else {
                        "Expand posing tools"
                    },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.act(cx, |workbench| workbench.set_dock_open(!open));
                })),
            )
            .body(body)
    }
}

/// The review room's side panel width until the person drags it.
const ROOM_SIDE: Pixels = px(380.0);

/// The model and its selection at the left; what runs, and whether the
/// edits are kept, at the right.
fn status_bar(seen: &Seen) -> AnyElement {
    let StatusBar {
        title,
        selection,
        save,
    } = &seen.status;
    row()
        .flex_none()
        .h(px(24.0))
        .px(px(8.0))
        .justify_between()
        .gap(px(12.0))
        .text_size(px(11.0))
        .text_color(TOKENS.text_dim)
        .child(
            row()
                .gap(px(6.0))
                .min_w_0()
                .child(div().text_color(TOKENS.text_secondary).child(title.clone()))
                .children(
                    selection
                        .iter()
                        .flat_map(|name| [SharedString::from("·"), name.clone().into()]),
                ),
        )
        .child(
            row()
                .gap(px(16.0))
                .children(seen.jobs.iter().map(|job| format!("{job}…")))
                .children(save.as_ref().map(|save| {
                    row()
                        .gap(px(6.0))
                        .child(div().size(px(7.0)).rounded_full().bg(if save.dirty {
                            TOKENS.warn
                        } else {
                            TOKENS.ok
                        }))
                        .child(save.text.clone())
                })),
        )
        .into_any_element()
}

/// One of the dock's labelled actions.
struct DockAction {
    id: &'static str,
    label: SharedString,
    /// The workbench's icon name.
    icon: &'static str,
    title: Option<SharedString>,
    selected: bool,
    enabled: bool,
}

impl DockAction {
    /// The action as a labelled button, or, `narrow`, as its icon alone
    /// with the title, or else the label, as its tooltip.
    fn build(
        self,
        narrow: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let icon = controls::icon(self.icon);
        if narrow && let Some(icon) = icon {
            return IconButton::new(self.id, icon, self.title.unwrap_or(self.label))
                .selected(self.selected)
                .disabled(!self.enabled)
                .on_click(on_click)
                .into_any_element();
        }
        let mut button = Button::new(self.id, self.label)
            .compact(true)
            .selected(self.selected)
            .disabled(!self.enabled)
            .on_click(on_click);
        if let Some(icon) = icon {
            button = button.icon(icon);
        }
        if let Some(title) = self.title {
            button = button.tooltip(title);
        }
        button.into_any_element()
    }
}

/// A line said in the dock in place of a panel.
fn dock_line(message: &'static str) -> AnyElement {
    div()
        .p(px(14.0))
        .child(Label::hint(message))
        .into_any_element()
}

/// The tab at `index` of a strip, as the active tab's workspace or the
/// window with no model open lists it.
fn tab_at<T: Copy>(
    workbench: &Workbench,
    index: usize,
    open: impl Fn(&Workspace) -> &[TabButton<T>],
    none: impl Fn(&NoModel) -> &[TabButton<T>],
) -> Option<T> {
    let button = match workbench.active() {
        Some(session) => open(&workbench.workspace(session)?).get(index)?.tab,
        None => none(&workbench.no_model()?).get(index)?.tab,
    };
    Some(button)
}
