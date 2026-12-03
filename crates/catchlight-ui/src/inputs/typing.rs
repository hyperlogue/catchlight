//! Whether the person is typing into one of the library's text controls.

use gpui_kit::{App, KeyContext, Window};

/// The key context every text-entry control carries around its input, so
/// the focus path says when one has the focus.
pub const TEXT_ENTRY: &str = "CatchlightTextEntry";

/// Whether the focused element is one of the library's text-entry
/// controls: a text, search or number field, a text area, or a control
/// that embeds one while it is being edited, as a tree row being renamed.
/// An app checks it before treating plain keys as shortcuts. It reads the
/// window as last drawn, which is what the keys are dispatched against, so
/// it is false until the focused element has been drawn once.
#[must_use]
pub fn is_typing(window: &Window, cx: &App) -> bool {
    // gpui's context stack panics on a frame without the focused element,
    // as before the first frame is drawn.
    window
        .focused(cx)
        .is_some_and(|focused| focused.is_rendered(window))
        && typing_in(&window.context_stack())
}

/// The key context a dialog or popover carries, so a field inside one
/// lets Escape through to close it.
pub const OVERLAY: &str = "CatchlightOverlay";

/// Whether the focus is inside a dialog or popover, as a key handler sees
/// it.
pub fn in_overlay(window: &Window) -> bool {
    window
        .context_stack()
        .iter()
        .any(|context| context.contains(OVERLAY))
}

fn typing_in(stack: &[KeyContext]) -> bool {
    stack.iter().any(|context| context.contains(TEXT_ENTRY))
}

#[cfg(test)]
mod tests {
    use gpui_kit::KeyContext;

    use super::{TEXT_ENTRY, typing_in};

    #[test]
    fn typing_needs_a_text_entry_on_the_focus_path() {
        let parse = |source: &str| KeyContext::parse(source).unwrap_or_default();
        assert!(!typing_in(&[]));
        assert!(!typing_in(&[parse("Gallery"), parse("Tree")]));
        assert!(typing_in(&[
            parse("Gallery"),
            parse(TEXT_ENTRY),
            parse("Input")
        ]));
    }
}
