//! [`Shell`]: the Editor's window. It shows what the workbench says and
//! hands every action to it; it holds only what the window itself needs:
//! split sizes, focus mode, and the viewport
//! with its render thread.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::panels::character_job::{Dropped, opens_model};
use catchlight_editor_workbench::{
    Button, JobId, NoticeLevel, Panes, PointerEvent, Replica, Workbench,
};
use catchlight_ui::gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, KeyDownEvent, KeyUpEvent,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, ScrollEvent,
    SharedString, Subscription, Task, Window, px,
};
use catchlight_ui::viewport::Viewport;
use catchlight_ui::{TOKENS, TextFieldState};

use crate::bench::Bench;
use crate::corners::Rounding;
use crate::export::Wanted;
use crate::input;
use crate::panels::Panels;
use crate::render::{RenderThread, Report};
use crate::view::Seen;

/// Where the viewport sits in the window, as its last layout placed it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// Its top-left corner in the window, in logical pixels.
    pub origin: Point<Pixels>,
    /// In device pixels, as the viewport's surface has it.
    pub size: [u32; 2],
    pub scale: f32,
}

impl Placed {
    pub fn of(bounds: Bounds<Pixels>, scale: f32) -> Self {
        let device = bounds.to_device_pixels(scale);
        Self {
            origin: bounds.origin,
            size: [
                u32::try_from(device.size.width.0).unwrap_or(0),
                u32::try_from(device.size.height.0).unwrap_or(0),
            ],
            scale,
        }
    }
}

/// What the window lays out as the person arranged it.
#[derive(Debug)]
pub struct Layout {
    pub left: Pixels,
    pub right: Pixels,
    pub dock: Pixels,
    /// The review room's left panel, once dragged; until then the width
    /// the workbench remembers.
    pub room_left: Option<Pixels>,
    /// Inspect's height, once dragged, atop the review room's left panel.
    pub inspect: Option<Pixels>,
}

impl Default for Layout {
    fn default() -> Self {
        // The web editor's defaults (CatchlightEditor.tsx `usePanelSize`).
        Self {
            left: px(248.0),
            right: px(304.0),
            dock: px(220.0),
            room_left: None,
            inspect: None,
        }
    }
}

/// The pointer over the viewport.
#[derive(Debug, Default)]
struct Pointer {
    /// The button whose press over the viewport has not been released; the
    /// gesture it started sees every move and its release, wherever they
    /// happen.
    pressed: Option<Button>,
    over: bool,
}

pub struct Shell {
    pub(crate) bench: Entity<Bench>,
    /// Declared before the viewport, so the thread lets go of its surface
    /// before the viewport goes.
    render: Option<RenderThread>,
    pub(crate) viewport: Option<Viewport>,
    pub(crate) unavailable: Option<SharedString>,
    /// The scenes the render thread draws: the active tab's model on
    /// show, or a compare's sides. `None` until it is first told.
    shown: Option<Panes>,
    pub(crate) placed: Rc<Cell<Option<Placed>>>,
    /// What the render thread was last told of the viewport's corners.
    rounded: Option<Rounding>,
    pointer: Pointer,
    /// Sessions whose export frame the render thread is drawing.
    exporting: Vec<SessionId>,
    pub(crate) focus: FocusHandle,
    pub(crate) layout: Layout,
    pub(crate) panels: Panels,
    pub(crate) versions: Entity<crate::versions::Menu>,
    /// Compare's menu under the top bar's button is open.
    pub(crate) compare_open: bool,
    /// The side whose choices Compare's menu has unfolded.
    pub(crate) compare_side_open: Option<catchlight_editor_workbench::room::view::Which>,
    pub(crate) characters: crate::characters::Characters,
    pub(crate) brief_fields: crate::brief::BriefFields,
    /// What the person has typed into the command palette while it is open.
    pub(crate) palette_query: SharedString,
    /// The tree's search field while no model is open, which takes text
    /// as the web's does.
    pub(crate) no_model_search: TextFieldState,
    /// What the window last drew of the workbench.
    seen: Option<Rc<Seen>>,
    /// Files named on the command line after models, dropped once the
    /// jobs opening those models have ended.
    after_opening: Option<(Vec<JobId>, Vec<PathBuf>)>,
    /// The start-up check, while it runs.
    pub(crate) check: Option<crate::check::Check>,
    /// The workbench let a quit go ahead and the app was told.
    quit: bool,
    /// Remembers the left panel's width once a drag rests.
    pub(crate) remember_left: Option<Task<()>>,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl std::fmt::Debug for Shell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shell")
            .field("viewport", &self.viewport)
            .field("unavailable", &self.unavailable)
            .field("layout", &self.layout)
            .finish_non_exhaustive()
    }
}

impl Shell {
    fn face_download_prompt(
        host: &catchlight_editor_server::Editor,
        window: &Window,
        cx: &App,
    ) -> Task<()> {
        use catchlight_ui::gpui::PromptLevel;
        use std::sync::mpsc;

        let (ask, requests) = async_channel::bounded::<mpsc::Sender<bool>>(1);
        let ui = std::thread::current().id();
        host.on_face_download(move |_| {
            // Rig jobs run off the UI thread. Never wait for a window on its own thread.
            if std::thread::current().id() == ui {
                return false;
            }
            let (answer, receive) = mpsc::channel();
            ask.try_send(answer).is_ok() && receive.recv() == Ok(true)
        });
        window.spawn(cx, async move |cx| {
            while let Ok(answer) = requests.recv().await {
                let Ok(choice) = cx.update(|window, cx| {
                    window.prompt(
                        PromptLevel::Info,
                        "Download the 39 MB face landmark model from Hugging Face?",
                        Some("Catchlight saves the model for future rigs. If you cancel, the rig keeps its default head motion."),
                        &["Cancel", "Download"],
                        cx,
                    )
                }) else { break };
                let _ = answer.send(matches!(choice.await, Ok(1)));
            }
        })
    }

    pub fn new(
        bench: Entity<Bench>,
        files: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let mut tasks = vec![Self::face_download_prompt(
            bench.read(cx).workbench().host(),
            window,
            cx,
        )];
        let (viewport, unavailable) = match Viewport::new(window, cx) {
            Ok(viewport) => (Some(viewport), None),
            Err(error) => (None, Some(unavailable(&error.to_string()))),
        };
        let render = viewport.as_ref().and_then(|viewport| {
            let (reporter, reports) = async_channel::bounded(16);
            let background = [TOKENS.bg.r, TOKENS.bg.g, TOKENS.bg.b].map(f64::from);
            match RenderThread::start(viewport.target(), background, reporter) {
                Ok(render) => {
                    tasks.push(cx.spawn(async move |this, cx| {
                        while let Ok(report) = reports.recv().await {
                            if this.update(cx, |this, cx| this.heard(report, cx)).is_err() {
                                break;
                            }
                        }
                    }));
                    Some(render)
                }
                Err(error) => {
                    eprintln!("catchlight-editor: viewport unavailable: {error}");
                    None
                }
            }
        });
        let viewport = render.as_ref().and(viewport);
        let unavailable = match (&viewport, unavailable) {
            (None, None) => Some(SharedString::from("the render thread could not start")),
            (_, unavailable) => unavailable,
        };
        let subscriptions = vec![
            cx.observe(&bench, |this, _, cx| this.bench_changed(cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                let active = window.is_window_active();
                this.act(cx, |workbench| workbench.set_window_active(active));
                if !active {
                    this.cancel_gesture(cx);
                }
            }),
            // A focused field that goes away (a panel swapped, a mode left,
            // a prompt closed) leaves nothing focused, and gpui then sends
            // keys to no element's handlers: the root takes them back.
            cx.on_focus_lost(window, |this, window, cx| window.focus(&this.focus, cx)),
        ];
        // The process exits as soon as quit handlers return, which would cut
        // the render thread off while it lets go of the GPU.
        cx.on_app_quit(|this, _| {
            this.render = None;
            async {}
        })
        .detach();
        window.focus(&focus, cx);
        let versions = cx.new(|cx| crate::versions::Menu::new(bench.clone(), window, cx));
        let panels = Panels::new(bench.read(cx).shown());
        let mut shell = Self {
            bench,
            render,
            viewport,
            unavailable,
            shown: None,
            placed: Rc::default(),
            rounded: None,
            pointer: Pointer::default(),
            exporting: Vec::new(),
            focus,
            layout: Layout::default(),
            panels,
            versions,
            compare_open: false,
            compare_side_open: None,
            characters: crate::characters::Characters::default(),
            brief_fields: crate::brief::BriefFields::default(),
            palette_query: SharedString::default(),
            no_model_search: TextFieldState::new(
                catchlight_editor_workbench::panels::structure::NODE_SEARCH_PLACEHOLDER,
                window,
                cx,
            ),
            seen: None,
            after_opening: None,
            check: None,
            quit: false,
            remember_left: None,
            _tasks: tasks,
            _subscriptions: subscriptions,
        };
        // Each model opens in its tab; the rest go together, as one drop
        // once those tabs have opened, so artwork has a model to join.
        let (models, rest): (Vec<PathBuf>, Vec<PathBuf>) = files
            .into_iter()
            .partition(|path| opens_model(std::slice::from_ref(path)).is_some());
        let opening: Vec<JobId> = models
            .into_iter()
            .filter_map(|model| {
                match shell.act(cx, |workbench| workbench.drop_files(vec![model])) {
                    Ok(Dropped::Model(job)) => job,
                    _ => None,
                }
            })
            .collect();
        if !rest.is_empty() {
            shell.after_opening = Some((opening, rest));
        }
        let active = window.is_window_active();
        shell.act(cx, |workbench| workbench.set_window_active(active));
        shell.bench_changed(cx);
        shell
    }

    /// Runs `action` on the workbench and pumps.
    pub(crate) fn act<R>(
        &self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Workbench) -> R,
    ) -> R {
        self.bench.update(cx, |bench, cx| bench.act(cx, action))
    }

    pub(crate) fn active(&self, cx: &App) -> Option<SessionId> {
        self.bench.read(cx).workbench().active()
    }

    /// Runs `action` on the active tab, if there is one.
    pub(crate) fn on_active(
        &self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Workbench, SessionId),
    ) {
        if let Some(session) = self.active(cx) {
            self.act(cx, |workbench| action(workbench, session));
        }
    }

    /// Changes the active tab's replica, if there is one.
    pub(crate) fn on_replica(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Replica)) {
        self.act(cx, |workbench| {
            if let Some(replica) = workbench.active_replica_mut() {
                change(replica);
            }
        });
    }

    /// What the window shows of the workbench.
    pub(crate) fn seen(&mut self, cx: &App) -> Rc<Seen> {
        self.seen
            .get_or_insert_with(|| {
                Rc::new(Seen::of(
                    self.bench.read(cx).workbench(),
                    &self.palette_query,
                ))
            })
            .clone()
    }

    /// The workbench may have changed: the render thread follows the active
    /// tab and looks for a frame, the active replica learns the viewport's
    /// size, and the window redraws if what it shows changed.
    pub(crate) fn bench_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_viewport(cx);
        let (panes, open) = {
            let workbench = self.bench.read(cx).workbench();
            let open: Vec<SessionId> = workbench.tabs().iter().map(|tab| tab.session).collect();
            (workbench.viewport_panes(), open)
        };
        if self.shown.as_ref() != Some(&panes) {
            if let Some(render) = &self.render {
                render.show(panes.clone());
            }
            self.shown = Some(panes);
        }
        self.panels.retain(|session| open.contains(&session));
        let opened = self.after_opening.as_ref().is_some_and(|(opening, _)| {
            let running = self.bench.read(cx).workbench().jobs();
            !running.iter().any(|job| opening.contains(&job.id))
        });
        if opened && let Some((_, files)) = self.after_opening.take() {
            self.dropped(files, cx);
        }
        if !self.bench.read(cx).workbench().palette_open() {
            self.palette_query = SharedString::default();
        }
        self.ask_export(&open, cx);
        if let Some(render) = &self.render {
            render.poke();
        }
        let seen = {
            let _timed = crate::frames::timed("shell data");
            Seen::of(self.bench.read(cx).workbench(), &self.palette_query)
        };
        if self.seen.as_deref() != Some(&seen) {
            self.seen = Some(Rc::new(seen));
            cx.notify();
        }
        self.sync_rounding();
        self.check_progress(cx);
        if !self.quit && self.bench.read(cx).workbench().may_quit() {
            self.quit = true;
            cx.quit();
        }
    }

    /// The person asked to quit, which the workbench lets go ahead once
    /// nothing unsaved is left to ask about.
    pub(crate) fn quit_asked(&self, cx: &mut Context<Self>) {
        self.act(cx, Workbench::quit);
    }

    /// Tells the workbench the viewport's size and scale; it tells each
    /// model on show its part, changing only what differs.
    pub(crate) fn sync_viewport(&mut self, cx: &mut Context<Self>) {
        self.sync_rounding();
        let Some(placed) = self.placed.get() else {
            return;
        };
        self.act(cx, |workbench| {
            workbench.place_viewport(placed.size, placed.scale);
        });
    }

    /// Tells the render thread which of the viewport's corners meet the
    /// centre column's rounded ones, as laid out last.
    fn sync_rounding(&mut self) {
        let (Some(render), Some(placed)) = (&self.render, self.placed.get()) else {
            return;
        };
        let above = self
            .seen
            .as_ref()
            .and_then(|seen| seen.session.as_ref())
            .is_some_and(|shown| shown.workspace.editing_bar || shown.workspace.mesh_tools);
        let rounding = Rounding::column(above, placed.scale);
        if self.rounded != Some(rounding) {
            self.rounded = Some(rounding);
            render.round(rounding);
        }
    }

    fn heard(&mut self, report: Report, cx: &mut Context<Self>) {
        match report {
            Report::Presenting {
                format,
                present_mode,
                adapter,
            } => eprintln!(
                "catchlight-editor: viewport presenting {format:?} with {present_mode:?} on {adapter}"
            ),
            Report::OnCpu(why) => {
                let text = format!("Drawing on the CPU: {why}");
                eprintln!("catchlight-editor: {text}");
                self.act(cx, |workbench| {
                    workbench.notify(NoticeLevel::Warning, None, text);
                });
            }
            Report::Unavailable(why) => {
                self.render = None;
                self.viewport = None;
                self.unavailable = Some(unavailable(&why));
                cx.notify();
                self.check_progress(cx);
            }
            Report::ModelPresented => self.model_presented(cx),
            Report::ModelFailed(why) => self.model_failed(&why, cx),
            Report::Drawn => {
                if let Some(render) = &self.render {
                    render.drawn_heard();
                }
                self.bench.update(cx, Bench::frame_drawn);
            }
            Report::Exported {
                session,
                size,
                rgba,
            } => {
                self.exporting.retain(|&s| s != session);
                self.act(cx, |workbench| match rgba {
                    Ok(rgba) => drop(workbench.deliver_export_frame(session, size, rgba)),
                    Err(why) => export_failed(workbench, session, &why),
                });
            }
        }
    }

    /// Hands the render thread each frame the workbench wants exported.
    fn ask_export(&mut self, open: &[SessionId], cx: &mut Context<Self>) {
        let wanted: Vec<_> = {
            let workbench = self.bench.read(cx).workbench();
            open.iter()
                .filter(|session| !self.exporting.contains(session))
                .filter_map(|&session| workbench.export_frame(session))
                .collect()
        };
        for request in wanted {
            let session = request.session;
            if let Some(render) = &self.render {
                self.exporting.push(session);
                render.export(Wanted {
                    session,
                    scene: request.scene,
                    size: request.size,
                    look: request.look,
                });
            } else {
                self.act(cx, |workbench| {
                    export_failed(workbench, session, "the viewport is unavailable");
                });
            }
        }
    }

    fn cancel_gesture(&mut self, cx: &mut Context<Self>) {
        self.pointer.pressed = None;
        self.on_active(cx, |workbench, session| {
            workbench.viewport_cancel(session).ok();
        });
    }
}

fn export_failed(workbench: &mut Workbench, session: SessionId, why: &str) {
    workbench.cancel_export(session);
    workbench.notify(
        NoticeLevel::Error,
        Some(session),
        format!("The preview could not be exported: {why}"),
    );
}

/// Prints why there is no viewport, for whoever started the Editor from a
/// terminal, and keeps it for the window.
fn unavailable(why: &str) -> SharedString {
    eprintln!("catchlight-editor: viewport unavailable: {why}");
    SharedString::from(why.to_owned())
}

/// Pointer and keys over the viewport.
impl Shell {
    /// A press over the viewport is held.
    pub(crate) const fn pressed(&self) -> bool {
        self.pointer.pressed.is_some()
    }

    pub(crate) fn pointer_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A press on the canvas takes the keys back from a field.
        window.focus(&self.focus, cx);
        let (Some(button), Some(placed)) = (input::button(event.button), self.placed.get()) else {
            return;
        };
        if self.pointer.pressed.is_none() {
            self.pointer.pressed = Some(button);
        }
        let event = PointerEvent {
            position: input::position(event.position, placed.origin),
            button,
            modifiers: input::modifiers(&event.modifiers, event.modifiers.secondary(cx)),
        };
        self.on_active(cx, |workbench, session| {
            workbench.pointer_down(session, event).ok();
        });
    }

    pub(crate) fn pointer_move(
        &mut self,
        event: &MouseMoveEvent,
        over: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(placed) = self.placed.get() else {
            return;
        };
        let was_over = std::mem::replace(&mut self.pointer.over, over);
        if !over && self.pointer.pressed.is_none() {
            if was_over {
                self.on_active(cx, |workbench, session| {
                    workbench.pointer_leave(session).ok();
                });
            }
            return;
        }
        let button = event
            .pressed_button
            .and_then(input::button)
            .unwrap_or(Button::Primary);
        let event = PointerEvent {
            position: input::position(event.position, placed.origin),
            button,
            modifiers: input::modifiers(&event.modifiers, event.modifiers.secondary(cx)),
        };
        self.on_active(cx, |workbench, session| {
            workbench.pointer_move(session, event).ok();
        });
    }

    pub(crate) fn pointer_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let (Some(button), Some(placed)) = (input::button(event.button), self.placed.get()) else {
            return;
        };
        if self.pointer.pressed != Some(button) {
            return;
        }
        self.pointer.pressed = None;
        let event = PointerEvent {
            position: input::position(event.position, placed.origin),
            button,
            modifiers: input::modifiers(&event.modifiers, event.modifiers.secondary(cx)),
        };
        self.on_active(cx, |workbench, session| {
            workbench.pointer_up(session, event).ok();
        });
    }

    pub(crate) fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(placed) = self.placed.get() else {
            return;
        };
        let event = input::wheel(input::position(event.position, placed.origin), event.delta);
        self.on_active(cx, |workbench, session| {
            workbench.wheel(session, event).ok();
        });
    }

    /// Plain keys reach the workbench unless a text control takes them; it
    /// refuses them itself while a prompt waits.
    fn takes_keys(window: &Window, cx: &App) -> bool {
        !catchlight_ui::is_typing(window, cx)
    }

    pub(crate) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !Self::takes_keys(window, cx) {
            return;
        }
        let secondary = event.keystroke.modifiers.secondary(cx);
        let Some(key) = input::key(&event.keystroke, secondary) else {
            return;
        };
        let Some(session) = self.active(cx) else {
            return;
        };
        let used = self
            .act(cx, |workbench| workbench.key_down(session, key))
            .unwrap_or(false);
        if used {
            cx.stop_propagation();
        }
    }

    pub(crate) fn key_up(
        &mut self,
        event: &KeyUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !Self::takes_keys(window, cx) {
            return;
        }
        let secondary = event.keystroke.modifiers.secondary(cx);
        let (Some(key), Some(session)) = (input::key(&event.keystroke, secondary), self.active(cx))
        else {
            return;
        };
        self.act(cx, |workbench| workbench.key_up(session, key).ok());
    }
}

/// What the menus' actions need of this window.
impl Shell {
    pub(crate) fn open_model(&mut self, cx: &mut Context<Self>) {
        let dialog = self.bench.read(cx).workbench().model_open().dialog;
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(dialog.into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = match chosen.await {
                Ok(Ok(chosen)) => chosen,
                Ok(Err(error)) => {
                    this.update(cx, |this, cx| this.could_not_ask(&error, cx))
                        .ok();
                    return;
                }
                Err(_) => return,
            };
            let Some(path) = chosen.and_then(|paths| paths.into_iter().next()) else {
                return;
            };
            this.update(cx, |this, cx| {
                this.act(cx, |workbench| workbench.open_file(&path).ok());
            })
            .ok();
        })
        .detach();
    }

    /// A file dialog could not open, as on Linux without a desktop portal.
    pub(crate) fn could_not_ask(&self, error: &dyn std::fmt::Display, cx: &mut Context<Self>) {
        let error = error.to_string();
        self.act(cx, |workbench| workbench.file_dialog_failed(None, &error));
    }

    /// Files dropped on the window, or named on the command line: a model
    /// opens, a drawing or layers open the character jobs panel, artwork
    /// joins the active model.
    pub(crate) fn dropped(&self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.act(cx, |workbench| take_files(workbench, paths));
    }

    /// Asks for artwork and adds it to the active model. gpui's dialog
    /// takes no file types, so the workbench refuses any other file with a
    /// notice.
    pub(crate) fn import_artwork(&self, cx: &mut Context<Self>) {
        let dialog = self.bench.read(cx).workbench().artwork_import().dialog;
        crate::files::pick(
            &self.bench,
            crate::files::Want::Files,
            dialog,
            cx,
            |workbench, paths| {
                if let Some(session) = workbench.active() {
                    drop(workbench.import_artwork(session, paths));
                }
            },
        );
    }

    pub(crate) fn save_as(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.active(cx) else {
            return;
        };
        self.choose_save_path(Some(session), None, cx, move |this, path, cx| {
            if let Some(path) = path {
                this.act(cx, |workbench| workbench.save_as(session, &path).ok());
            }
        });
    }

    /// Asks where to export, then writes the accepted version if there is
    /// one, or with `live`, the live model.
    pub(crate) fn export_model(&mut self, cx: &mut Context<Self>, live: bool) {
        let Some(session) = self.active(cx) else {
            return;
        };
        let Some(export) = self.bench.read(cx).workbench().model_export(session) else {
            return;
        };
        let chosen = cx.prompt_for_new_path(&export.directory, Some(&export.file_name));
        cx.spawn(async move |this, cx| {
            let chosen = chosen.await;
            this.update(cx, |this, cx| match chosen {
                Ok(Ok(Some(path))) => {
                    this.act(cx, |workbench| {
                        if live {
                            workbench.export_live_clm(session, &path).ok()
                        } else {
                            workbench.export_clm(session, &path).ok()
                        }
                    });
                }
                Ok(Err(error)) => this.could_not_ask(&error, cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// Opens the system's save dialog where the workbench says, suggesting
    /// `name` or else the workbench's name, and hands `then` the path
    /// chosen, or `None`.
    pub(crate) fn choose_save_path(
        &self,
        session: Option<SessionId>,
        name: Option<String>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<PathBuf>, &mut Context<Self>) + 'static,
    ) {
        let save = session.and_then(|session| self.bench.read(cx).workbench().model_save(session));
        let (directory, name) = match save {
            Some(save) => (save.directory, name.or(Some(save.file_name))),
            None => (PathBuf::from("."), name),
        };
        let chosen = cx.prompt_for_new_path(&directory, name.as_deref());
        cx.spawn(async move |this, cx| {
            let chosen = chosen.await;
            this.update(cx, |this, cx| match chosen {
                Ok(Ok(path)) => then(this, path, cx),
                Ok(Err(error)) => {
                    this.could_not_ask(&error, cx);
                    then(this, None, cx);
                }
                Err(_) => then(this, None, cx),
            })
            .ok();
        })
        .detach();
    }
}

/// Dropped or chosen files: a model opens, a drawing or layers open the
/// character jobs panel, artwork joins the active model.
fn take_files(workbench: &mut Workbench, paths: Vec<PathBuf>) {
    if let Ok(Dropped::Artwork(paths)) = workbench.drop_files(paths)
        && let Some(session) = workbench.active()
    {
        drop(workbench.import_artwork(session, paths));
    }
}
