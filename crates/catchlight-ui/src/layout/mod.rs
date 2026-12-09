//! Arranging controls: rows, columns, splits, tabs and scrolling.

mod columns;
mod dock;
mod scroll;
mod segmented;
mod split;
mod steps;
mod tabs;

use gpui_kit::{Div, Styled as _, div};

pub use columns::fitting;
pub use columns::{AutoColumns, auto_columns};
pub use dock::Dock;
pub use scroll::{ScrollArea, ScrollAxis};
pub use segmented::{Segment, Segmented};
pub use split::{Edge, Split};
pub use steps::{Step, Steps};
pub use tabs::{DocumentTab, DocumentTabs, Tab, TabStrip};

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
