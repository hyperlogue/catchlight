//! A view's data from the workbench, read whenever the bench notifies, so
//! that the view draws again only when its data changed.
//!
//! gpui draws a view again when an entity it read while drawing notifies,
//! so a view that reads the bench as it draws is drawn on every notice. And
//! inside a view drawn again, it builds a nested view again if that view's
//! entity was updated since, as an observer of the view's own updates it.
//! So the data is read outside the view, and the view is touched only when
//! the data changed.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::Workbench;
use catchlight_ui::gpui::{App, Context, Entity, EntityId, Subscription};

use crate::bench::Bench;

/// The panel views the window shows, which the window fills as it draws
/// and each panel's [`Watch`] reads; other panel views read nothing.
#[derive(Debug, Clone, Default)]
pub struct Shown(Rc<RefCell<HashSet<EntityId>>>);

impl Shown {
    /// Forgets which panel views show, before the window says again.
    pub fn forget(&self) {
        self.0.borrow_mut().clear();
    }

    /// The panel view `view` shows.
    pub fn insert(&self, view: EntityId) {
        self.0.borrow_mut().insert(view);
    }

    fn contains(&self, view: EntityId) -> bool {
        self.0.borrow().contains(&view)
    }
}

type Read<T> = Box<dyn Fn(&Workbench) -> Option<T>>;

struct State<T> {
    read: Read<T>,
    /// Read whether or not the view is among the panels shown.
    always: bool,
    /// The panels shown, from the bench once observed.
    shown: Shown,
    data: Option<Rc<T>>,
    /// The workbench may have changed while the view did not show.
    stale: bool,
}

impl<T: PartialEq> State<T> {
    fn heard(&mut self, view: EntityId, workbench: &Workbench) -> bool {
        if !self.always && !self.shown.contains(view) {
            self.stale = true;
            return false;
        }
        let _timed = crate::frames::timed("view data");
        self.stale = false;
        let data = (self.read)(workbench);
        if data.as_ref() == self.data.as_deref() {
            return false;
        }
        self.data = data.map(Rc::new);
        true
    }
}

/// A view's data, as the view last drew it.
pub struct Watch<T> {
    state: Rc<RefCell<State<T>>>,
    _observing: Option<Subscription>,
}

impl<T: PartialEq + 'static> Watch<T> {
    /// A panel's data on the session's tab, read while the panel shows.
    pub fn new(session: SessionId, read: fn(&Workbench, SessionId) -> Option<T>) -> Self {
        Self::of(Box::new(move |workbench| read(workbench, session)), false)
    }

    /// The data of a view that always shows.
    pub fn always(read: impl Fn(&Workbench) -> Option<T> + 'static) -> Self {
        Self::of(Box::new(read), true)
    }

    fn of(read: Read<T>, always: bool) -> Self {
        Self {
            state: Rc::new(RefCell::new(State {
                read,
                always,
                shown: Shown::default(),
                data: None,
                stale: true,
            })),
            _observing: None,
        }
    }

    /// Reads the data again whenever the bench notifies, and draws the view
    /// again when it changed.
    #[must_use]
    pub fn observe<V: 'static>(mut self, bench: &Entity<Bench>, cx: &mut Context<V>) -> Self {
        self.state.borrow_mut().shown = bench.read(cx).shown();
        let (id, view, state) = (cx.entity_id(), cx.weak_entity(), self.state.clone());
        let observing = App::observe(cx, bench, move |bench, cx| {
            let changed = state.borrow_mut().heard(id, bench.read(cx).workbench());
            if changed {
                view.update(cx, |_, cx| cx.notify()).ok();
            }
        });
        self._observing = Some(observing);
        self
    }

    /// Reads the data again for the view `view`, for a view that observes
    /// the bench itself, and says whether it changed.
    pub fn heard(&self, view: EntityId, workbench: &Workbench) -> bool {
        self.state.borrow_mut().heard(view, workbench)
    }

    /// Whether the data waits to be read for a panel that did not show.
    pub fn stale(&self) -> bool {
        self.state.borrow().stale
    }

    /// The data to draw. A view that has not drawn it since it last showed
    /// reads it here, from the bench.
    pub fn get(&self, bench: &Entity<Bench>, cx: &App) -> Option<Rc<T>> {
        let mut state = self.state.borrow_mut();
        if state.stale {
            state.stale = false;
            state.data = (state.read)(bench.read(cx).workbench()).map(Rc::new);
        }
        state.data.clone()
    }
}
