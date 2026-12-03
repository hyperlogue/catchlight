//! Controls that exist only while they show: tools on a hovered card or
//! row, built while the host is hovered or holds the focus.

use gpui_kit::{
    AnyElement, App, Entity, IntoElement, KeyContext, SharedString, StatefulInteractiveElement,
    Window,
};

/// The key context every host carries; its `reveal` entry names the host.
const HOST: &str = "CatchlightReveal";

/// What a [`Reveal`] keeps between draws.
#[derive(Default)]
struct Kept {
    hovered: bool,
}

/// Controls shown on a host while it is hovered, while the focus is inside
/// it, or while the owner says to show them, and not built at all
/// otherwise, so hidden tools cost nothing. Where the web hides tools with
/// `opacity: 0` until `:hover` or `:focus-within`, make one per host in
/// render with the host's id, mark the host with [`Reveal::host`] and build
/// the tools with [`Reveal::build`]. The host's hover listener is the
/// reveal's: give the host no `on_hover` of its own. Hovering redraws the
/// owner's view, once on entering and once on leaving.
#[must_use]
pub struct Reveal {
    kept: Entity<Kept>,
    name: SharedString,
    show: bool,
}

impl Reveal {
    /// The reveal of the host with `id`, which must be unique where it is
    /// made, as a card's index.
    pub fn new(id: impl Into<gpui_kit::ElementId>, window: &mut Window, cx: &mut App) -> Self {
        let kept = window.use_keyed_state(id, cx, |_, _| Kept::default());
        let name = kept.entity_id().to_string().into();
        Self {
            kept,
            name,
            show: false,
        }
    }

    /// Shows the tools whatever the pointer and the focus do, as on a
    /// selected card.
    pub const fn show(mut self, show: bool) -> Self {
        self.show = show;
        self
    }

    /// Marks `host`: hovering it, or the focus inside it, shows the tools.
    pub fn host<E: StatefulInteractiveElement>(&self, host: E) -> E {
        let mut context = KeyContext::default();
        context.add(HOST);
        context.set("reveal", self.name.clone());
        let kept = self.kept.clone();
        host.key_context(context).on_hover(move |hovered, _, cx| {
            kept.update(cx, |kept, cx| {
                if kept.hovered != *hovered {
                    kept.hovered = *hovered;
                    cx.notify();
                }
            });
        })
    }

    /// Whether the tools show: told to, hovered, or holding the focus, as
    /// the window was last drawn.
    #[must_use]
    pub fn is_shown(&self, window: &Window, cx: &App) -> bool {
        self.show || self.kept.read(cx).hovered || self.holds_focus(window, cx)
    }

    fn holds_focus(&self, window: &Window, cx: &App) -> bool {
        // gpui's context stack panics on a frame without the focused
        // element, as before the first frame is drawn.
        window
            .focused(cx)
            .is_some_and(|focused| focused.is_rendered(window))
            && window
                .context_stack()
                .iter()
                .any(|context| context.get("reveal") == Some(&self.name))
    }

    /// The tools, built by `build` only while they show.
    pub fn build<E: IntoElement>(
        &self,
        window: &mut Window,
        cx: &mut App,
        build: impl FnOnce(&mut Window, &mut App) -> E,
    ) -> Option<AnyElement> {
        self.is_shown(window, cx)
            .then(|| build(window, cx).into_any_element())
    }
}

impl std::fmt::Debug for Reveal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reveal")
            .field("name", &self.name)
            .field("show", &self.show)
            .finish_non_exhaustive()
    }
}
