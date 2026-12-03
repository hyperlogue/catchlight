//! [`Shell`]: the Editor's window. It shows what the workbench says and
//! hands every action to it; it holds only what the window itself needs:
//! split sizes, focus mode, and the viewport
//! with its render thread.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::{
    Button, Key, KeyEvent, Mode, Modifiers, PointerEvent, Replica, Tool, Workbench,
};
use catchlight_ui::TOKENS;
use catchlight_ui::gpui::{
    App, Bounds, Context, Entity, FocusHandle, KeyDownEvent, KeyUpEvent, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, ScrollEvent, SharedString,
    Subscription, Task, Window, px,
};
use catchlight_ui::viewport::Viewport;

use crate::bench::Bench;
use crate::input;
use crate::menus;
use crate::panels::Panels;
use crate::render::{RenderThread, Report};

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
    /// Shift+F: the side panels give the canvas their room.
    pub focus_mode: bool,
}

impl Default for Layout {
    fn default() -> Self {
        // The web editor's defaults (CatchlightEditor.tsx `usePanelSize`).
        Self {
            left: px(248.0),
            right: px(304.0),
            dock: px(220.0),
            focus_mode: false,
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
    /// The replica the render thread draws, by session: the active tab's,
    /// or the saved version it shows. `None` until it is first told.
    shown: Option<Option<SessionId>>,
    pub(crate) placed: Rc<Cell<Option<Placed>>>,
    /// What the shown tab's replica was last told of the viewport.
    applied: Option<(SessionId, [u32; 2], f32)>,
    pointer: Pointer,
    pub(crate) focus: FocusHandle,
    pub(crate) viewport_focus: FocusHandle,
    pub(crate) layout: Layout,
    pub(crate) panels: Panels,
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
    pub fn new(
        bench: Entity<Bench>,
        model: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let viewport_focus = cx.focus_handle();
        let mut tasks = Vec::new();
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
                    eprintln!("catchlight-editor-native: viewport unavailable: {error}");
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
                if !window.is_window_active() {
                    this.cancel_gesture(cx);
                }
            }),
        ];
        // The process exits as soon as quit handlers return, which would cut
        // the render thread off while it lets go of the GPU.
        cx.on_app_quit(|this, _| {
            this.render = None;
            async {}
        })
        .detach();
        let taken = if viewport.is_some() {
            viewport_focus.clone()
        } else {
            focus.clone()
        };
        window.focus(&taken, cx);
        let mut shell = Self {
            bench,
            render,
            viewport,
            unavailable,
            shown: None,
            placed: Rc::default(),
            applied: None,
            pointer: Pointer::default(),
            focus,
            viewport_focus,
            layout: Layout::default(),
            panels: Panels::default(),
            _tasks: tasks,
            _subscriptions: subscriptions,
        };
        if let Some(path) = model {
            shell.act(cx, |workbench| workbench.open_file(&path).ok());
        }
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

    /// Changes the replica the viewport shows: the active tab's, or the
    /// saved version it shows.
    pub(crate) fn on_shown(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Replica)) {
        self.on_active(cx, |workbench, session| {
            if let Some(replica) = workbench.shown_mut(session) {
                change(replica);
            }
        });
    }

    /// The workbench may have changed: the render thread follows the active
    /// tab and looks for a frame, the active replica learns the viewport's
    /// size, and the window redraws.
    fn bench_changed(&mut self, cx: &mut Context<Self>) {
        let (active, scene, open) = {
            let workbench = self.bench.read(cx).workbench();
            let shown = workbench
                .active()
                .and_then(|session| workbench.shown(session));
            let active = shown.map(Replica::session);
            let scene = shown.map(|replica| replica.scene().clone());
            let open: Vec<SessionId> = workbench.tabs().iter().map(|tab| tab.session).collect();
            (active, scene, open)
        };
        if self.shown != Some(active) {
            self.shown = Some(active);
            if let Some(render) = &self.render {
                render.show(scene);
            }
        }
        self.panels.retain(|session| open.contains(&session));
        self.sync_viewport(cx);
        if let Some(render) = &self.render {
            render.poke();
        }
        cx.notify();
    }

    /// Tells the active replica the viewport's size and scale, once per
    /// change of either or of the tab.
    pub(crate) fn sync_viewport(&mut self, cx: &mut Context<Self>) {
        let (Some(placed), Some(session)) = (self.placed.get(), self.active(cx)) else {
            return;
        };
        let Some(drawn) = self.shown.flatten() else {
            return;
        };
        let key = (drawn, placed.size, placed.scale);
        if self.applied == Some(key) {
            return;
        }
        self.applied = Some(key);
        self.act(cx, |workbench| {
            if let Some(replica) = workbench.shown_mut(session) {
                replica.set_scale_factor(placed.scale);
                replica.set_viewport(placed.size);
            }
        });
    }

    fn heard(&mut self, report: Report, cx: &mut Context<Self>) {
        match report {
            Report::Presenting {
                format,
                present_mode,
                adapter,
            } => eprintln!(
                "catchlight-editor-native: viewport presenting {format:?} with {present_mode:?} on {adapter}"
            ),
            Report::Unavailable(why) => {
                self.render = None;
                self.viewport = None;
                self.unavailable = Some(unavailable(&why));
                cx.notify();
            }
            Report::Drawn => self.bench.update(cx, Bench::frame_drawn),
        }
    }

    fn cancel_gesture(&mut self, cx: &mut Context<Self>) {
        self.pointer.pressed = None;
        self.on_active(cx, |workbench, session| {
            workbench.viewport_cancel(session).ok();
        });
    }
}

/// Prints why there is no viewport, for whoever started the Editor from a
/// terminal, and keeps it for the window.
fn unavailable(why: &str) -> SharedString {
    eprintln!("catchlight-editor-native: viewport unavailable: {why}");
    SharedString::from(why.to_owned())
}

/// Pointer and keys over the viewport.
impl Shell {
    pub(crate) fn pointer_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.viewport_focus, cx);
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

    /// Plain keys reach the viewport while it, or nothing in particular,
    /// has the focus; not while a field or a dialog has it.
    fn takes_keys(&self, window: &Window, cx: &App) -> bool {
        window
            .focused(cx)
            .is_none_or(|focused| focused == self.focus || focused == self.viewport_focus)
    }

    pub(crate) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.takes_keys(window, cx) {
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
            return;
        }
        // What the web editor's window does with a key its canvas left.
        match (key.key, key.modifiers) {
            (Key::Char('f' | 'F'), Modifiers { shift: true, .. }) => {
                self.layout.focus_mode = !self.layout.focus_mode;
                cx.notify();
            }
            (Key::Delete | Key::Backspace, Modifiers { command: false, .. }) => {
                self.act(cx, |workbench| workbench.delete_selected(session).ok());
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(crate) fn key_up(
        &mut self,
        event: &KeyUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.takes_keys(window, cx) {
            return;
        }
        let secondary = event.keystroke.modifiers.secondary(cx);
        let (Some(key), Some(session)) = (input::key(&event.keystroke, secondary), self.active(cx))
        else {
            return;
        };
        self.act(cx, |workbench| workbench.key_up(session, key).ok());
    }

    /// An undo or redo asked for with the viewport focused goes through its
    /// keys, so one during a drag only cancels the drag.
    pub(crate) fn history_key(&mut self, redo: bool, cx: &mut Context<Self>) {
        let key = KeyEvent::new(
            Key::Char('z'),
            Modifiers {
                shift: redo,
                alt: false,
                command: true,
            },
        );
        self.on_active(cx, |workbench, session| {
            workbench.key_down(session, key).ok();
        });
    }
}

/// The menus' actions.
impl Shell {
    pub(crate) fn new_model(
        &mut self,
        _: &menus::NewModel,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.act(cx, |workbench| workbench.new_tab().ok());
    }

    pub(crate) fn open_model(
        &mut self,
        _: &menus::OpenModel,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open model".into()),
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
        let text = format!("The file dialog could not open: {error}");
        self.act(cx, |workbench| {
            workbench.notify(catchlight_editor_workbench::NoticeLevel::Error, None, text);
        });
    }

    pub(crate) fn save(&mut self, _: &menus::Save, _: &mut Window, cx: &mut Context<Self>) {
        self.on_active(cx, |workbench, session| {
            workbench.save(session).ok();
        });
    }

    pub(crate) fn save_as(&mut self, _: &menus::SaveAs, _: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.active(cx) else {
            return;
        };
        self.choose_save_path(session, None, cx, move |this, path, cx| {
            if let Some(path) = path {
                this.act(cx, |workbench| workbench.save_as(session, &path).ok());
            }
        });
    }

    /// Opens the system's save dialog beside the tab's file, or in the
    /// current directory, suggesting `name`, or else the file's name or the
    /// tab's title, and hands `then` the path chosen, or `None`.
    pub(crate) fn choose_save_path(
        &self,
        session: SessionId,
        name: Option<String>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<PathBuf>, &mut Context<Self>) + 'static,
    ) {
        let (directory, name) = {
            let workbench = self.bench.read(cx).workbench();
            let tab = workbench.tabs().iter().find(|tab| tab.session == session);
            let file = tab.and_then(|tab| tab.file.as_deref()).map(Path::new);
            let directory = file
                .and_then(Path::parent)
                .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
            let name = name.or_else(|| {
                file.and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned())
                    .or_else(|| tab.map(|tab| tab.title.clone()))
            });
            (directory, name)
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

    pub(crate) fn close_tab(
        &mut self,
        _: &menus::CloseTab,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_active(cx, |workbench, session| {
            workbench.close(session).ok();
        });
    }

    pub(crate) fn undo(&mut self, _: &menus::Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.on_active(cx, |workbench, session| {
            workbench.undo(session).ok();
        });
    }

    pub(crate) fn redo(&mut self, _: &menus::Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.on_active(cx, |workbench, session| {
            workbench.redo(session).ok();
        });
    }

    pub(crate) fn duplicate(
        &mut self,
        _: &menus::Duplicate,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_active(cx, |workbench, session| {
            workbench.duplicate_selected(session).ok();
        });
    }

    pub(crate) fn delete(&mut self, _: &menus::Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.on_active(cx, |workbench, session| {
            workbench.delete_selected(session).ok();
        });
    }

    pub(crate) fn set_mode(&self, mode: Mode, cx: &mut Context<Self>) {
        self.on_active(cx, |workbench, session| {
            workbench.set_mode(session, mode).ok();
        });
    }

    pub(crate) fn set_tool(&self, tool: Tool, cx: &mut Context<Self>) {
        self.on_shown(cx, |replica| replica.set_tool(tool));
    }

    pub(crate) fn fit(&self, cx: &mut Context<Self>) {
        self.on_shown(cx, |replica| {
            replica.fit_view();
        });
    }
}
