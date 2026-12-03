//! How the window lays itself out, as the web editor's workspace: the
//! toolbar, the left panel, the viewport with the editing bars over it and
//! the dock under it, the right panel and the status bar.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::chrome::{CanvasChrome, StatusBar, Toolbar, WindowAction};
use catchlight_editor_workbench::workspace::{DockTab, LeftTab, TabButton, Workspace};
use catchlight_editor_workbench::{Cursor, Replica, Tool, Workbench};
use catchlight_ui::gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, SharedString, Styled as _, Window, div, px,
};
use catchlight_ui::{
    Button, ButtonVariant, Dock, DocumentTab, DocumentTabs, Edge, EmptyState, Icon, IconButton,
    Label, MenuBar, ScrollArea, Split, TOKENS, Tab, TabStrip, column, row,
};

use crate::menus;
use crate::panels::Slot;
use crate::shell::Shell;

/// What one render shows of the workbench, read before anything is built,
/// so building may change the window's own state.
pub struct Seen {
    toolbar: Toolbar,
    menu_bar: Option<MenuBar>,
    pub(crate) canvas: CanvasChrome,
    status: StatusBar,
    pub(crate) session: Option<Shown>,
    jobs: Vec<String>,
}

/// The active tab as the panels around the viewport show it.
pub struct Shown {
    /// The live session, which edits name; the panels read
    /// [`Workbench::shown`] for it.
    pub(crate) session: SessionId,
    pub(crate) workspace: Workspace,
    /// Over the replica the viewport shows.
    pub(crate) cursor: Cursor,
}

impl Seen {
    fn of(workbench: &Workbench) -> Self {
        let session = workbench.active_replica().map(|replica| Shown {
            session: replica.session(),
            workspace: replica.workspace(),
            cursor: workbench
                .shown(replica.session())
                .map_or(Cursor::Default, Replica::cursor),
        });
        Self {
            toolbar: workbench.toolbar(),
            menu_bar: Some(menus::menu_bar(workbench)),
            canvas: workbench.canvas_chrome(),
            status: workbench.status_bar(),
            session,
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
        let mut seen = Seen::of(self.bench.read(cx).workbench());
        let toolbar = self.toolbar(&mut seen, cx);
        let center = self.center(&seen, window, cx);
        let focus = seen
            .session
            .as_ref()
            .is_some_and(|shown| shown.workspace.focus);
        let body = if focus {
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
                this.on_shown(cx, Replica::zoom_in);
            }))
            .on_action(cx.listener(|this, _: &menus::ZoomOut, _, cx| {
                this.on_shown(cx, Replica::zoom_out);
            }))
            .on_action(cx.listener(|this, _: &menus::ToggleGrid, _, cx| {
                this.on_shown(cx, Replica::toggle_grid);
            }))
            .on_action(cx.listener(|this, _: &menus::ShowReview, window, cx| {
                this.run(WindowAction::ShowReview, window, cx);
            }))
            .on_action(cx.listener(|this, _: &menus::ResetPose, _, cx| {
                this.on_replica(cx, Replica::reset_pose);
            }))
            .on_action(cx.listener(|this, _: &menus::FocusMode, window, cx| {
                this.run(WindowAction::FocusMode, window, cx);
            }))
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(body))
            .child(status)
            .children(self.prompt_dialog(cx))
            .children(self.toast(cx))
    }
}

impl Shell {
    fn toolbar(&self, seen: &mut Seen, cx: &mut Context<Self>) -> AnyElement {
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
        if let Some(trigger) = &toolbar.versions {
            // The versions menu comes with the versions view.
            let label = [trigger.badge.as_deref(), trigger.label.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
            status = status.child(
                Button::new("versions", label)
                    .icon(Icon::History)
                    .tooltip(trigger.title)
                    .disabled(true),
            );
        }
        if let Some(review) = &toolbar.review {
            let label = if review.detail.is_empty() {
                review.label.clone()
            } else {
                format!("{} · {}", review.label, review.detail)
            };
            status = status.child(
                Button::new("review", label)
                    .icon(Icon::Comment)
                    .tooltip(review.title.clone())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run(WindowAction::ShowReview, window, cx);
                    })),
            );
        }
        let save_state = &toolbar.save_state;
        status = status
            .child(div().size(px(7.0)).rounded_full().bg(if save_state.dirty {
                TOKENS.warn
            } else {
                TOKENS.ok
            }))
            .child(Label::hint(save_state.text));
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
            .children(seen.menu_bar.take())
            .child(div().flex_shrink_1().min_w_0().child(tabs))
            .child(
                row()
                    .flex_none()
                    .gap(px(2.0))
                    .child(self.icon_button("undo", &toolbar.undo, cx))
                    .child(self.icon_button("redo", &toolbar.redo, cx)),
            )
            .child(div().flex_1())
            .child(status)
            .child(
                self.button("save", &toolbar.save, cx)
                    .variant(ButtonVariant::Primary),
            )
            .into_any_element()
    }

    fn left_panel(&mut self, seen: &Seen, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let left_tabs = seen
            .session
            .as_ref()
            .map_or(&[][..], |shown| &shown.workspace.left_tabs[..]);
        let chosen = left_tabs
            .iter()
            .find(|button| button.active)
            .map_or(LeftTab::Structure, |button| button.tab);
        let tabs = strip("left-tabs", left_tabs, |_| None).on_select(cx.listener(
            |this, value: &SharedString, _, cx| {
                let Some(index) = index_of(value) else {
                    return;
                };
                this.on_replica(cx, |replica| {
                    if let Some(button) = replica.workspace().left_tabs.get(index) {
                        replica.choose_left_tab(button.tab);
                    }
                });
            },
        ));
        let body = match &seen.session {
            Some(shown) => {
                let slot = Slot::left(chosen);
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
    let StatusBar { title, selection } = &seen.status;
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
                .child(div().text_color(TOKENS.text_secondary).child(title.clone()))
                .child(selection.clone()),
        )
        .child(
            row()
                .gap(px(16.0))
                .children(seen.jobs.iter().map(|job| format!("{job}…"))),
        )
        .into_any_element()
}
