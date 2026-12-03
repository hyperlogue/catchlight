//! What the structure, artwork, properties, params and bindings views share:
//! acting on the workbench from an element's handler, and parts composed
//! from library controls where the library has no part of its own. Each
//! composed part says so.

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::panels::review::ReviewBadge;
use catchlight_editor_workbench::{Replica, Workbench};
use catchlight_ui::gpui::{
    AnyElement, App, Div, ElementId, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use catchlight_ui::{CountBadge, Icon, TOKENS, tooltip};

use crate::bench::Bench;

/// A view's way to the workbench from an element's handler, which hears
/// `&mut App` rather than the view's context. Every action pumps.
#[derive(Clone)]
pub struct Acts {
    bench: Entity<Bench>,
    session: SessionId,
}

impl Acts {
    pub const fn new(bench: Entity<Bench>, session: SessionId) -> Self {
        Self { bench, session }
    }

    pub const fn session(&self) -> SessionId {
        self.session
    }

    /// Runs a workbench action on this tab. A refusal is already a notice,
    /// or is a state the view shows held, so it is dropped here.
    pub fn bench<R>(&self, cx: &mut App, action: impl FnOnce(&mut Workbench, SessionId) -> R) -> R {
        let session = self.session;
        self.bench.update(cx, |bench, cx| {
            bench.act(cx, |workbench| action(workbench, session))
        })
    }

    /// Changes what the tab shows: the saved version on show, else the
    /// live replica. Panel state and poses live there.
    pub fn shown(&self, cx: &mut App, change: impl FnOnce(&mut Replica)) {
        self.bench(cx, |workbench, session| {
            if let Some(replica) = workbench.shown_mut(session) {
                change(replica);
            }
        });
    }

    /// Reads what the tab shows: the saved version on show, else the live
    /// replica.
    pub fn read<R>(&self, cx: &App, read: impl FnOnce(&Replica) -> R) -> Option<R> {
        self.bench
            .read(cx)
            .workbench()
            .shown(self.session)
            .map(read)
    }

    /// Shows the newest thread a badge counts, in the review.
    pub fn read_thread(&self, cx: &mut App, badge: &ReviewBadge) {
        let thread = badge.newest;
        self.bench(cx, |workbench, session| {
            workbench.focus_thread(session, Some(thread)).ok();
        });
    }
}

/// The web's `ReviewBadge`: the open threads' count after a comment icon,
/// which focuses the newest.
pub fn review_badge(id: impl Into<ElementId>, badge: &ReviewBadge, acts: &Acts) -> AnyElement {
    let (acts, read) = (acts.clone(), badge.clone());
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.0))
        .cursor_pointer()
        .tooltip(tooltip(badge.label.clone()))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            acts.read_thread(cx, &read);
        })
        .child(Icon::Comment.sized(px(12.0)).text_color(TOKENS.text_dim))
        .child(CountBadge::new(badge.count).attention(badge.attention || badge.working))
        .into_any_element()
}

/// Text that takes the remaining width and ends in an ellipsis.
pub fn clipped(text: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .child(text.into())
}
