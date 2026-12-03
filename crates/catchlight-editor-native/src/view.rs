//! How the window lays itself out, as the web editor's workspace: the
//! toolbar, the left panel, the viewport with the editing bars over it and
//! the dock under it, the right panel and the status bar.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::workspace::{DockTab, TabButton, Workspace};
use catchlight_editor_workbench::{Background, Cursor, Replica, Tool, Workbench};
use catchlight_ui::gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, SharedString, Styled as _, Window, div, px,
};
use catchlight_ui::{
    Button, ButtonVariant, Dock, DocumentTab, DocumentTabs, Edge, EmptyState, Icon, IconButton,
    Label, ScrollArea, Split, TOKENS, Tab, TabStrip, column, row,
};

use crate::menus::{self, Offered};
use crate::panels::Slot;
use crate::shell::{LeftTab, Shell};
use crate::wording;

/// What one render shows of the workbench, read before anything is built,
/// so building may change the window's own state.
pub struct Seen {
    tabs: Vec<(SessionId, String, bool)>,
    pub(crate) session: Option<Shown>,
    save_state: &'static str,
    unsaved: bool,
    jobs: Vec<String>,
    offered: Offered,
}

/// The active tab as the viewport and the panels around it show it.
pub struct Shown {
    pub(crate) session: SessionId,
    pub(crate) title: String,
    pub(crate) workspace: Workspace,
    pub(crate) tool: Tool,
    pub(crate) zoom: u32,
    pub(crate) grid: bool,
    pub(crate) recording: bool,
    pub(crate) cursor: Cursor,
    selection: String,
}

impl Seen {
    fn of(workbench: &Workbench) -> Self {
        let replica = workbench.active_replica();
        let structure = replica.map(Replica::structure_panel);
        let session = replica.map(|replica| Shown {
            session: replica.session(),
            title: replica.title().to_owned(),
            workspace: replica.workspace(),
            tool: replica.tool(),
            zoom: replica.zoom_percent(),
            grid: replica.scene().lock().background() == Background::Dots,
            recording: replica.recording(),
            cursor: replica.cursor(),
            selection: wording::selection(replica.selection()),
        });
        let offered = Offered {
            session: replica.is_some(),
            undo: replica.is_some_and(Replica::can_undo),
            redo: replica.is_some_and(Replica::can_redo),
            duplicate: structure.as_ref().is_some_and(|tree| tree.can_duplicate),
            delete: structure.as_ref().is_some_and(|tree| tree.can_delete),
            reset_pose: session
                .as_ref()
                .is_some_and(|shown| shown.workspace.reset_pose),
        };
        Self {
            tabs: workbench
                .tabs()
                .iter()
                .map(|tab| (tab.session, tab.title.clone(), tab.dirty))
                .collect(),
            session,
            save_state: wording::save_state(workbench),
            unsaved: replica.is_some_and(wording::unsaved),
            jobs: workbench
                .jobs()
                .iter()
                .map(|job| job.label.clone())
                .collect(),
            offered,
        }
    }
}

/// A tab strip's value for the tab at `index` of its list.
fn index_value(index: usize) -> SharedString {
    index.to_string().into()
}

fn index_of(value: &SharedString) -> Option<usize> {
    value.parse().ok()
}

fn session_value(session: SessionId) -> SharedString {
    session.0.to_string().into()
}

fn session_of(value: &SharedString) -> Option<SessionId> {
    value.parse().ok().map(SessionId)
}

/// A strip of the workbench's tabs, with `chosen` hearing the one picked.
fn strip<T: Copy + 'static>(
    id: &'static str,
    tabs: &[TabButton<T>],
    icon: impl Fn(T) -> Option<Icon>,
) -> TabStrip {
    let mut strip = TabStrip::new(id);
    for (index, button) in tabs.iter().enumerate() {
        let mut tab = Tab::new(index_value(index), button.label).disabled(!button.enabled);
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
    })
}

/// A side panel's frame, as the web's `data-catchlight-panel`.
fn panel_frame() -> Div {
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
        let seen = Seen::of(self.bench.read(cx).workbench());
        let toolbar = self.toolbar(&seen, cx);
        let center = self.center(&seen, window, cx);
        let body = if self.layout.focus_mode {
            center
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
        column()
            .id("editor")
            .key_context("Editor")
            .track_focus(&self.focus)
            .size_full()
            .px(TOKENS.gutter)
            .bg(TOKENS.crust)
            .text_color(TOKENS.text)
            .text_size(TOKENS.font_size)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_action(cx.listener(Self::new_model))
            .on_action(cx.listener(Self::open_model))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::duplicate))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(|this, _: &menus::Arrange, _, cx| {
                this.set_mode(catchlight_editor_workbench::Mode::Arrange, cx);
            }))
            .on_action(cx.listener(|this, _: &menus::EditMesh, _, cx| {
                this.set_mode(catchlight_editor_workbench::Mode::Mesh, cx);
            }))
            .on_action(cx.listener(|this, _: &menus::Record, _, cx| {
                this.set_mode(catchlight_editor_workbench::Mode::Record, cx);
            }))
            .on_action(cx.listener(|this, _: &menus::SelectTool, _, cx| {
                this.set_tool(Tool::Select, cx);
            }))
            .on_action(cx.listener(|this, _: &menus::HandTool, _, cx| {
                this.set_tool(Tool::Hand, cx);
            }))
            .on_action(cx.listener(|this, _: &menus::FitView, _, cx| this.fit(cx)))
            .on_action(cx.listener(|this, _: &menus::ZoomIn, _, cx| {
                this.on_replica(cx, Replica::zoom_in);
            }))
            .on_action(cx.listener(|this, _: &menus::ZoomOut, _, cx| {
                this.on_replica(cx, Replica::zoom_out);
            }))
            .on_action(cx.listener(|this, _: &menus::ToggleGrid, _, cx| {
                this.on_replica(cx, Replica::toggle_grid);
            }))
            .on_action(cx.listener(|this, _: &menus::ResetPose, _, cx| {
                this.on_replica(cx, Replica::reset_pose);
            }))
            .on_action(cx.listener(|this, _: &menus::FocusMode, _, cx| {
                this.layout.focus_mode = !this.layout.focus_mode;
                cx.notify();
            }))
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(body))
            .child(status)
            .children(self.prompt_dialog(cx))
            .children(self.toast(cx))
    }
}

impl Shell {
    fn toolbar(&self, seen: &Seen, cx: &mut Context<Self>) -> AnyElement {
        let current = seen
            .session
            .as_ref()
            .map(|shown| session_value(shown.session));
        let tabs = seen
            .tabs
            .iter()
            .fold(
                DocumentTabs::new("model-tabs"),
                |tabs, (session, title, dirty)| {
                    tabs.tab(DocumentTab::new(session_value(*session), title.clone()).dirty(*dirty))
                },
            )
            .current(current)
            .on_select(cx.listener(|this, value: &SharedString, _, cx| {
                if let Some(session) = session_of(value) {
                    this.act(cx, |workbench| workbench.switch_to(session).ok());
                }
            }))
            .on_close(cx.listener(|this, value: &SharedString, _, cx| {
                if let Some(session) = session_of(value) {
                    this.act(cx, |workbench| workbench.close(session).ok());
                }
            }))
            .on_new(
                "New model",
                cx.listener(|this, _, window, cx| this.new_model(&menus::NewModel, window, cx)),
            );
        let offered = seen.offered;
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
            .child(menus::menu_bar(offered))
            .child(div().flex_shrink_1().min_w_0().child(tabs))
            .child(
                row()
                    .flex_none()
                    .gap(px(2.0))
                    .child(
                        IconButton::new("undo", Icon::Undo, "Undo")
                            .disabled(!offered.undo)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.undo(&menus::Undo, window, cx);
                            })),
                    )
                    .child(
                        IconButton::new("redo", Icon::Redo, "Redo")
                            .disabled(!offered.redo)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.redo(&menus::Redo, window, cx);
                            })),
                    ),
            )
            .child(div().flex_1())
            .child(
                row()
                    .flex_none()
                    .gap(px(6.0))
                    .child(div().size(px(7.0)).rounded_full().bg(if seen.unsaved {
                        TOKENS.warn
                    } else {
                        TOKENS.ok
                    }))
                    .child(Label::hint(seen.save_state)),
            )
            .child(
                Button::new("save", "Save model")
                    .icon(Icon::Save)
                    .variant(ButtonVariant::Primary)
                    .disabled(!offered.session)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.save(&menus::Save, window, cx);
                    })),
            )
            .into_any_element()
    }

    fn left_panel(&mut self, seen: &Seen, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let chosen = self.layout.left_tab;
        let tabs = TabStrip::new("left-tabs")
            .tab(Tab::new("structure", "Structure"))
            .tab(Tab::new("artwork", "Artwork"))
            .selected(match chosen {
                LeftTab::Structure => "structure",
                LeftTab::Artwork => "artwork",
            })
            .on_select(cx.listener(|this, value: &SharedString, _, cx| {
                this.layout.left_tab = if value.as_ref() == "artwork" {
                    LeftTab::Artwork
                } else {
                    LeftTab::Structure
                };
                cx.notify();
            }));
        let body = match &seen.session {
            Some(shown) => {
                let slot = match chosen {
                    LeftTab::Structure => Slot::Structure,
                    LeftTab::Artwork => Slot::Artwork,
                };
                let view = self
                    .panels
                    .view(slot, shown.session, &self.bench, window, cx);
                let mut body = div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(ScrollArea::new("left-scroll").size_full().child(view));
                if shown.workspace.structure_inert {
                    // Mesh mode holds the panel: it shows, and takes nothing.
                    body = body
                        .opacity(0.5)
                        .child(div().id("left-held").absolute().inset_0().occlude());
                }
                body.into_any_element()
            }
            None => EmptyState::new(Icon::Group, "No model open")
                .body("Open or create a model to inspect its node tree.")
                .into_any_element(),
        };
        panel_frame().child(tabs).child(body)
    }

    fn right_panel(&mut self, seen: &Seen, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(shown) = &seen.session else {
            return panel_frame().child(
                EmptyState::new(Icon::Settings, "No model open")
                    .body("Node properties and model diagnostics appear here."),
            );
        };
        let tabs = strip("side-tabs", &shown.workspace.side_tabs, |_| None).on_select(cx.listener(
            |this, value: &SharedString, _, cx| {
                let Some(index) = index_of(value) else {
                    return;
                };
                this.on_replica(cx, |replica| {
                    if let Some(button) = replica.workspace().side_tabs.get(index) {
                        replica.choose_side_tab(button.tab);
                    }
                });
            },
        ));
        let view = self.panels.view(
            Slot::side(shown.workspace.side),
            shown.session,
            &self.bench,
            window,
            cx,
        );
        panel_frame()
            .child(tabs)
            .child(ScrollArea::new("right-scroll").flex_1().child(view))
    }

    fn center(&mut self, seen: &Seen, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut stage = column().size_full().min_h_0();
        if let Some(shown) = &seen.session {
            for (shows, slot) in [
                (shown.workspace.editing_bar, Slot::EditingBar),
                (shown.workspace.mesh_tools, Slot::MeshTools),
            ] {
                if shows {
                    let view = self
                        .panels
                        .view(slot, shown.session, &self.bench, window, cx);
                    stage = stage.child(
                        div()
                            .flex_none()
                            .bg(TOKENS.mantle)
                            .border_b_1()
                            .border_color(TOKENS.border)
                            .child(view),
                    );
                }
            }
        }
        stage = stage.child(self.viewport_area(seen, cx));
        let dock = self.dock(seen, window, cx);
        let open = seen
            .session
            .as_ref()
            .is_none_or(|shown| shown.workspace.dock_open);
        column()
            .size_full()
            .min_w_0()
            .bg(TOKENS.bg)
            .border_1()
            .border_color(TOKENS.border)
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
        let Some(shown) = &seen.session else {
            return Dock::new("dock").body(div().p(px(14.0)).child(Label::hint(
                "Open a model to edit params, bindings, and controls.",
            )));
        };
        let workspace = &shown.workspace;
        let open = workspace.dock_open;
        let tabs = strip("dock-tabs", &workspace.dock_tabs, dock_icon).on_select(cx.listener(
            |this, value: &SharedString, _, cx| {
                let Some(index) = index_of(value) else {
                    return;
                };
                this.on_replica(cx, |replica| {
                    if let Some(button) = replica.workspace().dock_tabs.get(index) {
                        replica.choose_dock_tab(button.tab);
                    }
                });
            },
        ));
        let body = match Slot::dock(workspace.dock) {
            Some(slot) => self
                .panels
                .view(slot, shown.session, &self.bench, window, cx)
                .into_any_element(),
            None => {
                let message = match workspace.dock {
                    catchlight_editor_workbench::workspace::DockPanel::Held(message) => message,
                    _ => "",
                };
                div()
                    .p(px(14.0))
                    .child(Label::hint(message))
                    .into_any_element()
            }
        };
        Dock::new("dock")
            .open(open)
            .tabs(tabs)
            .action(
                IconButton::new("reset-pose", Icon::Reset, "Reset pose")
                    .disabled(!workspace.reset_pose)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.on_replica(cx, Replica::reset_pose);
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
                    this.on_replica(cx, |replica| replica.set_dock_open(!open));
                })),
            )
            .body(body)
    }
}

fn status_bar(seen: &Seen) -> AnyElement {
    let title = seen
        .session
        .as_ref()
        .map_or("No model open", |shown| shown.title.as_str())
        .to_owned();
    let selection = seen.session.as_ref().map(|shown| shown.selection.clone());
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
                .gap(px(16.0))
                .min_w_0()
                .child(div().text_color(TOKENS.text_secondary).child(title))
                .children(selection),
        )
        .child(
            row()
                .gap(px(16.0))
                .children(seen.jobs.iter().map(|job| format!("{job}…"))),
        )
        .into_any_element()
}
