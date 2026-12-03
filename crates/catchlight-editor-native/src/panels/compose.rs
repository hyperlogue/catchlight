//! What the structure, artwork, properties, params and bindings views share:
//! acting on the workbench from an element's handler, and parts composed
//! from library controls where the library has no part of its own. Each
//! composed part says so.

use std::rc::Rc;
use std::sync::Arc;

use catchlight_editor_workbench::chrome::ArtworkImport;
use catchlight_editor_protocol::{ReviewTarget, SessionId};
use catchlight_editor_workbench::panels::params::KeyMarker;
use catchlight_editor_workbench::panels::review::{CommentButton, ReviewBadge};
use catchlight_editor_workbench::{Replica, Workbench};
use catchlight_ui::gpui::{
    AnyElement, App, AppContext as _, Bounds, DefiniteLength, Div, ElementId, Empty as Nothing,
    Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px,
    relative,
};
use catchlight_ui::{Button, CountBadge, Field, Icon, IconButton, TOKENS, alpha, row, tooltip};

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

    /// The workbench's "Import artwork" button, as
    /// [`Workbench::artwork_import`] gives it. It sends the File menu's
    /// action up to the window, which opens the dialog.
    pub fn import_artwork(id: &'static str, import: &ArtworkImport) -> Button {
        let action = import.control.action;
        let mut button = Button::new(id, import.control.label)
            .full_width(true)
            .disabled(!import.control.enabled)
            .on_click(move |_, window, cx| window.dispatch_action(crate::menus::boxed(action), cx));
        if let Some(icon) = crate::controls::icon(import.control.icon) {
            button = button.icon(icon);
        }
        if let Some(title) = import.title {
            button = button.tooltip(title);
        }
        button
    }

    /// Starts a comment on `target`, in the review.
    pub fn comment(&self, cx: &mut App, target: ReviewTarget) {
        self.bench(cx, |workbench, session| {
            workbench.compose(session, Some(target)).ok();
        });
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

/// What a disabled control's opacity drops to, as the library's.
pub const DISABLED_OPACITY: f32 = 0.35;

/// A labelled row of one or more controls.
pub fn field(
    label: impl Into<SharedString>,
    controls: impl IntoIterator<Item = AnyElement>,
) -> Field {
    Field::new(label, row().w_full().gap(px(6.0)).children(controls))
}

/// The web's `ReviewCommentButton`.
pub fn comment_button(
    id: impl Into<ElementId>,
    comment: &CommentButton,
    acts: &Acts,
) -> IconButton {
    let (acts, target) = (acts.clone(), comment.target.clone());
    IconButton::new(id, Icon::Comment, comment.label.clone())
        .compact(true)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            acts.comment(cx, target.clone());
        })
}

pub type KeyPress = Rc<dyn Fn(usize, &mut Window, &mut App)>;
pub type KeyDrag = Rc<dyn Fn(f32, &mut Window, &mut App)>;
pub type KeyRelease = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a marker's drag carries: the track it belongs to, since every
/// track hears every drag of this type.
struct KeyDragged(ElementId);

/// Composed: the web's `ParamKeysRoot` track, a line with a square marker
/// at each key position, the current one filled. A press on a marker calls
/// `press`; with `drag`, moving it reports where along the track it is
/// held, and letting go anywhere calls `release`.
pub fn key_track(
    id: impl Into<ElementId>,
    markers: &[KeyMarker],
    press: KeyPress,
    drag: Option<(KeyDrag, KeyRelease)>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let t = &TOKENS;
    let id: ElementId = id.into();
    // Whether a marker of this track is held, so that a release elsewhere
    // in the window means nothing to it.
    let held = window.use_keyed_state(
        ElementId::NamedChild(Arc::new(id.clone()), "held".into()),
        cx,
        |_, _| false,
    );
    let mut track = div()
        .id(id.clone())
        .relative()
        .h(px(14.0))
        .mx(px(8.0))
        .border_t_1()
        .border_color(t.border_strong);
    if let Some((dragged, _)) = &drag {
        let (dragged, own) = (dragged.clone(), id.clone());
        track = track.on_drag_move::<KeyDragged>(move |event, window, cx| {
            if event.drag(cx).0 != own {
                return;
            }
            let at = fraction_across(event.bounds, event.event.position.x, px(0.0));
            dragged(at, window, cx);
        });
    }
    for marker in markers {
        let index = marker.index;
        let mut key = div()
            .id(("key", index))
            .absolute()
            .top(px(-8.0))
            .left(along(marker.position))
            .ml(px(-7.0))
            .size(px(14.0))
            .rounded(px(3.0))
            .border_1()
            .border_color(alpha(t.accent, 0.267))
            .bg(if marker.current { t.accent } else { t.surface })
            .tooltip(tooltip(marker.title.clone()));
        if marker.dragging {
            key = key.border_color(t.accent);
        }
        let (pressed, grip) = (press.clone(), held.clone());
        key = key.on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            grip.update(cx, |held, _| *held = true);
            pressed(index, window, cx);
        });
        if let Some((_, release)) = &drag {
            let (up, up_out) = (release.clone(), release.clone());
            let (grip, grip_out) = (held.clone(), held.clone());
            let let_go = move |grip: &Entity<bool>,
                               release: &KeyRelease,
                               window: &mut Window,
                               cx: &mut App| {
                if std::mem::take(&mut *grip.as_mut(cx)) {
                    release(window, cx);
                }
            };
            key = key
                .cursor_ew_resize()
                .on_drag(KeyDragged(id.clone()), |_, _, _, cx| cx.new(|_| Nothing))
                .on_mouse_up(MouseButton::Left, move |_, window, cx| {
                    let_go(&grip, &up, window, cx);
                })
                .on_mouse_up_out(MouseButton::Left, move |_, window, cx| {
                    let_go(&grip_out, &up_out, window, cx);
                });
        } else {
            key = key.cursor_pointer();
        }
        track = track.child(key);
    }
    track
}

/// `x` as a fraction of the way across `bounds`, less `inset` at each end.
pub fn fraction_across(bounds: Bounds<Pixels>, x: Pixels, inset: Pixels) -> f32 {
    let width = f32::from(bounds.size.width - inset * 2.0);
    if width <= 0.0 {
        return 0.0;
    }
    (f32::from(x - bounds.origin.x - inset) / width).clamp(0.0, 1.0)
}

/// A fraction as gpui's relative length.
pub const fn along(fraction: f32) -> DefiniteLength {
    relative(fraction.clamp(0.0, 1.0))
}

/// Composed: a small text button, as the web's reset under a param's
/// slider: no frame, dim text that brightens under the pointer.
pub fn text_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let t = &TOKENS;
    let button = div()
        .id(id)
        .px(px(4.0))
        .rounded(px(4.0))
        .text_size(px(10.5))
        .text_color(t.text_dim)
        .child(label.into());
    if disabled {
        return button.opacity(DISABLED_OPACITY);
    }
    button
        .cursor_pointer()
        .hover(|style| style.text_color(TOKENS.text).bg(TOKENS.surface_raised))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_click(window, cx))
}
