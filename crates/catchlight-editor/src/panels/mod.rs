//! The panels around the viewport, each hosted in a [`Slot`].
//!
//! A panel's view is a gpui entity made once per slot and tab, and kept
//! while the tab is open, so it can hold UI-only state such as a scroll
//! position or text being typed. To give a slot its real view, add a file
//! here and name it in the `hosted!` list below:
//!
//! ```text
//! hosted! {
//!     Params => params,
//! }
//! ```
//!
//! The file declares a `View` with
//! `fn new(bench: Entity<Bench>, session: SessionId, window: &mut Window,
//! cx: &mut Context<Self>) -> Self` and implements `Render`. It draws from
//! the workbench's data in a [`Watch`], never from the bench (see
//! [`crate::watch`]), and acts through
//! `bench.update(cx, |bench, cx| bench.act(cx, |workbench| ...))`.

use std::collections::HashMap;

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::workspace::{DockPanel, LeftTab, SidePanel};
use catchlight_ui::gpui::{AnyView, App, AppContext as _, Entity, Window};

use crate::bench::Bench;
pub use crate::watch::Watch;

pub mod official;

/// Where a panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    Structure,
    Artwork,
    Properties,
    Model,
    Review,
    MeshInspector,
    RecordInspector,
    Params,
    Bindings,
    Controls,
    Expressions,
    Animations,
    Scene,
    RecordKeys,
    /// The bar over the viewport outside arrange mode.
    EditingBar,
    /// Mesh mode's tools over its canvas.
    MeshTools,
    /// The review room's read-only tree and properties, atop its left
    /// panel.
    Inspect,
    /// The review room's Pose instrument, in its left panel.
    Pose,
    /// The review room's clip list, in its left panel.
    Clips,
    /// The held clip's title, transport and timeline, in the rail under
    /// the viewport.
    Timeline,
    /// Every edit with its author and note: Inspect's History tab, and
    /// manual mode's left panel.
    History,
}

impl Slot {
    /// Whether the panel scrolls itself, drawing only what is in view, so
    /// its place gives it the visible height rather than a scrolling area.
    #[must_use]
    pub const fn scrolls_itself(self) -> bool {
        matches!(
            self,
            Self::Artwork | Self::Params | Self::Clips | Self::History
        )
    }

    #[must_use]
    pub const fn left(tab: LeftTab) -> Self {
        match tab {
            LeftTab::Structure => Self::Structure,
            LeftTab::Artwork => Self::Artwork,
            LeftTab::History => Self::History,
        }
    }

    #[must_use]
    pub const fn side(panel: SidePanel) -> Self {
        match panel {
            SidePanel::Properties => Self::Properties,
            SidePanel::Model => Self::Model,
            SidePanel::Review => Self::Review,
            SidePanel::MeshInspector => Self::MeshInspector,
            SidePanel::RecordInspector => Self::RecordInspector,
        }
    }

    /// `None` for a dock that shows a message in place of any panel.
    #[must_use]
    pub const fn dock(panel: DockPanel) -> Option<Self> {
        Some(match panel {
            DockPanel::Params => Self::Params,
            DockPanel::Bindings => Self::Bindings,
            DockPanel::Controls => Self::Controls,
            DockPanel::Expressions => Self::Expressions,
            DockPanel::Animations => Self::Animations,
            DockPanel::Scene => Self::Scene,
            DockPanel::RecordKeys => Self::RecordKeys,
            DockPanel::Pose => Self::Pose,
            DockPanel::Timeline => Self::Timeline,
            DockPanel::Held(_) => return None,
        })
    }
}

/// Declares the slots that have a real view, each in its own module.
macro_rules! hosted {
    ($($slot:ident => $module:ident),* $(,)?) => {
        $(mod $module;)*

        fn make(
            slot: Slot,
            session: SessionId,
            bench: &Entity<Bench>,
            window: &mut Window,
            cx: &mut App,
        ) -> AnyView {
            $(
                if slot == Slot::$slot {
                    let bench = bench.clone();
                    return cx
                        .new(|cx| $module::View::new(bench, session, window, cx))
                        .into();
                }
            )*
            unreachable!("every slot is hosted")
        }
    };
}

pub mod compose;

hosted! {
    Structure => structure,
    Artwork => artwork,
    Properties => properties,
    Params => params,
    Bindings => bindings,
    Controls => controls,
    Expressions => expressions,
    Animations => animations,
    Scene => scene,
    Model => model,
    Review => review,
    EditingBar => editing_bar,
    MeshTools => mesh_tools,
    MeshInspector => mesh_inspector,
    RecordInspector => record_inspector,
    RecordKeys => record_keys,
    Inspect => inspect,
    Pose => pose,
    Clips => clips,
    Timeline => timeline,
    History => history,
}

/// Every panel view made so far, by slot and tab.
pub struct Panels {
    views: HashMap<(Slot, SessionId), AnyView>,
    shown: crate::watch::Shown,
}

impl std::fmt::Debug for Panels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Panels")
            .field("views", &self.views.len())
            .finish()
    }
}

impl Panels {
    /// `shown` is the bench's [`Bench::shown`].
    pub fn new(shown: crate::watch::Shown) -> Self {
        Self {
            views: HashMap::new(),
            shown,
        }
    }

    /// Forgets which views show, before the window says again by asking
    /// for each through [`Panels::view`].
    pub fn begin(&mut self) {
        self.shown.forget();
    }

    /// The slot's view on the session's tab, made on first use, which
    /// shows until the next [`Panels::begin`].
    pub fn view(
        &mut self,
        slot: Slot,
        session: SessionId,
        bench: &Entity<Bench>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyView {
        let view = self
            .views
            .entry((slot, session))
            .or_insert_with(|| make(slot, session, bench, window, cx))
            .clone();
        self.shown.insert(view.entity_id());
        view
    }

    /// Lets go of the views of tabs that closed.
    pub fn retain(&mut self, open: impl Fn(SessionId) -> bool) {
        self.views.retain(|(_, session), _| open(*session));
    }
}
