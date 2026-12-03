//! Arranging controls: rows, columns, splits, tabs and scrolling.

use gpui_kit::{Div, Styled as _, div};

/// A flex row with its children centred across it.
#[must_use]
pub fn row() -> Div {
    div().flex().flex_row().items_center()
}

/// A flex column.
#[must_use]
pub fn column() -> Div {
    div().flex().flex_col()
}
