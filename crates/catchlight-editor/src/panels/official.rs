//! What the views of the Controls, Expressions, Animations, Model and
//! Review panels, the character jobs panel and the versions list share: element
//! ids from text, the workbench's empty states, an extension's warnings and
//! the mark on a warned card or row, and the unreadable-extension notice.

use catchlight_editor_workbench::panels::official::{EmptyState, ExtensionWarnings, Unread};
use catchlight_ui::gpui::{Div, ElementId, ParentElement as _, SharedString, Styled as _, div, px};
use catchlight_ui::{Icon, Label, TOKENS, TippedIcon, WarningBox, WarningList, column};

use crate::controls::icon;

/// An element id from text.
pub fn id(text: impl Into<String>) -> ElementId {
    ElementId::Name(SharedString::from(text.into()))
}

/// A warning icon on a card or row whose tooltip is the messages.
pub fn warning_mark(key: impl Into<String>, warnings: &[String]) -> Option<TippedIcon> {
    (!warnings.is_empty()).then(|| {
        Icon::Warning
            .with_tooltip(id(key), warnings.join("\n"))
            .size(px(13.0))
            .color(TOKENS.warn)
    })
}

/// The folded list of an extension's warnings atop its panel, under `key`;
/// it shows nothing without warnings.
pub fn extension_warnings(key: &str, warnings: &ExtensionWarnings) -> Div {
    div().px(px(10.0)).child(
        WarningList::new(
            id(format!("{key}-warnings")),
            warnings.summary.clone(),
            warnings.messages.clone(),
        )
        .default_open(warnings.open),
    )
}

/// The panel's empty state, its icon named by the workbench.
pub fn empty_state(empty: &EmptyState) -> catchlight_ui::EmptyState {
    catchlight_ui::EmptyState::new(icon(empty.icon).unwrap_or(Icon::Warning), empty.title)
        .body(empty.text)
}

/// Why this build shows an extension's data as kept: the warning, then the
/// reader's reason.
pub fn unread(unread: &Unread) -> Div {
    column()
        .gap(px(6.0))
        .px(px(10.0))
        .pt(px(4.0))
        .child(WarningBox::new(unread.text.clone()))
        .child(Label::hint(unread.why.clone()))
}
