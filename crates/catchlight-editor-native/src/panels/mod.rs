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
//! cx: &mut Context<Self>) -> Self` and implements `Render`. It reads the
//! workbench through `bench.read(cx).workbench()`, observes `bench` to
//! redraw when the workbench changes, and acts through
//! `bench.update(cx, |bench, cx| bench.act(cx, |workbench| ...))`. A slot
//! not in the list shows a placeholder.

use std::collections::HashMap;

use catchlight_editor_protocol::SessionId;
use catchlight_editor_workbench::workspace::{DockPanel, LeftTab, SidePanel};
use catchlight_ui::gpui::{
    AnyView, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Window, px,
};
use catchlight_ui::{Label, column};

use crate::bench::Bench;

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
    RecordKeys,
    /// The bar over the viewport outside arrange mode.
    EditingBar,
    /// Mesh mode's tools over its canvas.
    MeshTools,
}

impl Slot {
    /// What a placeholder calls it.
    const fn name(self) -> &'static str {
        match self {
            Self::Structure => "Structure",
            Self::Artwork => "Artwork",
            Self::Properties => "Properties",
            Self::Model => "Model",
            Self::Review => "Review",
            Self::MeshInspector => "Mesh inspector",
            Self::RecordInspector => "Recording inspector",
            Self::Params => "Params",
            Self::Bindings => "Bindings",
            Self::Controls => "Controls",
            Self::Expressions => "Expressions",
            Self::Animations => "Animations",
            Self::RecordKeys => "Keypoints",
            Self::EditingBar => "Editing bar",
            Self::MeshTools => "Mesh tools",
        }
    }

    #[must_use]
    pub const fn left(tab: LeftTab) -> Self {
        match tab {
            LeftTab::Structure => Self::Structure,
            LeftTab::Artwork => Self::Artwork,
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
            DockPanel::RecordKeys => Self::RecordKeys,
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
            let _ = (session, bench, window);
            cx.new(|_| Placeholder { slot }).into()
        }
    };
}

mod compose;

hosted! {
    Structure => structure,
    Artwork => artwork,
    Properties => properties,
    Params => params,
    Bindings => bindings,
    Controls => controls,
    Expressions => expressions,
    Animations => animations,
    Model => model,
    Review => review,
    EditingBar => editing_bar,
    MeshTools => mesh_tools,
    MeshInspector => mesh_inspector,
    RecordInspector => record_inspector,
    RecordKeys => record_keys,
}

/// Every panel view made so far, by slot and tab.
#[derive(Default)]
pub struct Panels {
    views: HashMap<(Slot, SessionId), AnyView>,
}

impl std::fmt::Debug for Panels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Panels")
            .field("views", &self.views.len())
            .finish()
    }
}

impl Panels {
    /// The slot's view on the session's tab, made on first use.
    pub fn view(
        &mut self,
        slot: Slot,
        session: SessionId,
        bench: &Entity<Bench>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyView {
        self.views
            .entry((slot, session))
            .or_insert_with(|| make(slot, session, bench, window, cx))
            .clone()
    }

    /// Lets go of the views of tabs that closed.
    pub fn retain(&mut self, open: impl Fn(SessionId) -> bool) {
        self.views.retain(|(_, session), _| open(*session));
    }
}

/// What a slot shows until its real view is written.
struct Placeholder {
    slot: Slot,
}

impl Render for Placeholder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        column()
            .p(px(14.0))
            .gap(px(6.0))
            .child(Label::heading(self.slot.name()))
            .child(Label::hint("This panel is not built yet."))
    }
}
