//! [`Bench`]: the window's [`Workbench`] as a gpui entity, pumped on the UI
//! thread whenever its waker or its timer says so, and after every action.

use std::sync::Arc;
use std::time::Instant;

use catchlight_editor_server::Editor;
use catchlight_editor_workbench::{Grants, SystemClock, Workbench};
use catchlight_ui::gpui::{
    App, AppContext as _, Context, Entity, ScrollHandle, SystemNotification, Task,
};

use crate::wake::WakeTimer;
use crate::watch::Shown;

/// Views read the workbench through [`Bench::workbench`] when it notifies,
/// never while they render (see [`crate::watch`]), and change it through
/// [`Bench::act`]. Observers of the entity are
/// notified whenever [`Workbench::changes`] moved.
pub struct Bench {
    workbench: Workbench,
    seen: u64,
    timer: WakeTimer,
    timer_task: Option<Task<()>>,
    shown: Shown,
    sound: crate::sound::Sound,
    /// The right panel's scrolling, which the Review panel moves to bring
    /// a comment form into view.
    side_scroll: ScrollHandle,
    _waking: Task<()>,
}

impl std::fmt::Debug for Bench {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bench")
            .field("workbench", &self.workbench)
            .finish_non_exhaustive()
    }
}

/// A workbench made before the window, so the agents' door can open on it
/// first, and what wakes it.
#[derive(Debug)]
pub struct Unshown {
    pub workbench: Workbench,
    woken: async_channel::Receiver<()>,
}

impl Unshown {
    /// A workbench over `host`, which reaches the files the person hands
    /// over through `grants`.
    pub fn new(host: Arc<Editor>, grants: Arc<dyn Grants>) -> Self {
        // One wake waiting is enough: a pump drains everything that came.
        let (wake, woken) = async_channel::bounded::<()>(1);
        let workbench = Workbench::new(
            host,
            grants,
            Arc::new(SystemClock),
            Arc::new(move || {
                wake.try_send(()).ok();
            }),
        );
        Self { workbench, woken }
    }
}

impl Bench {
    pub fn over(unshown: Unshown, cx: &mut App) -> Entity<Self> {
        let Unshown { workbench, woken } = unshown;
        cx.new(|cx| {
            let waking = cx.spawn(async move |this, cx| {
                while woken.recv().await.is_ok() {
                    if this
                        .update(cx, |this: &mut Self, cx| this.pump(cx))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            Self {
                seen: workbench.changes(),
                workbench,
                timer: WakeTimer::default(),
                timer_task: None,
                shown: Shown::default(),
                sound: crate::sound::Sound::default(),
                side_scroll: ScrollHandle::new(),
                _waking: waking,
            }
        })
    }

    pub const fn workbench_mut(&mut self) -> &mut Workbench {
        &mut self.workbench
    }

    #[must_use]
    pub const fn workbench(&self) -> &Workbench {
        &self.workbench
    }

    /// Runs `action` on the workbench, then pumps, so whatever it started
    /// shows at once.
    pub fn act<R>(
        &mut self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Workbench) -> R,
    ) -> R {
        let result = action(&mut self.workbench);
        self.pump(cx);
        result
    }

    #[must_use]
    pub fn side_scroll(&self) -> ScrollHandle {
        self.side_scroll.clone()
    }

    /// The panel views the window shows, shared by the window and the
    /// panels' watches.
    #[must_use]
    pub fn shown(&self) -> Shown {
        self.shown.clone()
    }

    pub fn pump(&mut self, cx: &mut Context<Self>) {
        {
            let _timed = crate::frames::timed("pump");
            self.workbench.pump();
        }
        let cue = self
            .workbench
            .active()
            .and_then(|session| self.workbench.clip_sound(session));
        self.sound.follow(cue);
        for notification in self.workbench.take_desktop_notifications() {
            cx.show_system_notification(SystemNotification {
                tag: notification.tag.into(),
                title: notification.title.into(),
                body: notification.body.into(),
                actions: Vec::new(),
            });
        }
        if self.workbench.take_raise() {
            cx.defer(|cx| {
                cx.activate(true);
                for window in cx.windows() {
                    window
                        .update(cx, |_, window, _| window.activate_window())
                        .ok();
                }
            });
        }
        let changes = self.workbench.changes();
        if changes != self.seen {
            self.seen = changes;
            cx.notify();
        }
        if let Some(at) = self.timer.offer(self.workbench.next_wake()) {
            let wait = at.saturating_duration_since(Instant::now());
            self.timer_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| {
                    this.timer.fired();
                    this.pump(cx);
                })
                .ok();
            }));
        }
    }

    /// The render thread drew a frame of a moving puppet, or one that
    /// changed what the views show: the pump takes its results, and
    /// notifies only if they changed what the views show.
    pub fn frame_drawn(&mut self, cx: &mut Context<Self>) {
        self.pump(cx);
    }
}
