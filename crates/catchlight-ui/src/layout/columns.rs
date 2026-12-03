//! Children in as many equal columns as fit.

use gpui_kit::{
    AnyElement, App, ElementId, IntoElement, ParentElement, Pixels, RenderOnce, Styled as _,
    Window, canvas, div, px,
};

use crate::common::into_element;

into_element!(AutoColumns);

/// Children in as many equal columns as fit `min` wide with the gap
/// between, filling rows in order, as CSS `repeat(auto-fill, minmax(min,
/// 1fr))`. gpui's grid takes a column count only, so this learns its width
/// as it is drawn: its first frame has one column, and its view redraws
/// whenever a new width changes the count.
#[must_use]
pub struct AutoColumns {
    id: ElementId,
    min: Pixels,
    gap: Pixels,
    row_gap: Option<Pixels>,
    children: Vec<AnyElement>,
}

/// Auto-filled columns at least `min` wide, 8 px apart until
/// [`AutoColumns::gap`] says otherwise.
pub fn auto_columns(id: impl Into<ElementId>, min: Pixels) -> AutoColumns {
    AutoColumns {
        id: id.into(),
        min,
        gap: px(8.0),
        row_gap: None,
        children: Vec::new(),
    }
}

impl AutoColumns {
    /// The space between columns, and between rows until
    /// [`AutoColumns::row_gap`] says otherwise.
    pub const fn gap(mut self, gap: Pixels) -> Self {
        self.gap = gap;
        self
    }

    /// The space between rows.
    pub const fn row_gap(mut self, gap: Pixels) -> Self {
        self.row_gap = Some(gap);
        self
    }
}

impl std::fmt::Debug for AutoColumns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutoColumns")
            .field("id", &self.id)
            .field("min", &self.min)
            .field("gap", &self.gap)
            .field("row_gap", &self.row_gap)
            .field("children", &self.children.len())
            .finish()
    }
}

impl ParentElement for AutoColumns {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// How many columns at least `min` wide, `gap` apart, fit in `width`: one
/// at the least, and no more than gpui's grid takes.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the float is clamped to the range before the cast"
)]
pub fn fitting(width: Pixels, min: Pixels, gap: Pixels) -> u16 {
    let fit = ((width + gap) / (min.max(px(1.0)) + gap)).floor();
    fit.clamp(1.0, f32::from(u16::MAX)) as u16
}

impl RenderOnce for AutoColumns {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (min, gap) = (self.min, self.gap);
        let count = window.use_keyed_state(self.id, cx, |_, _| 1_u16);
        let columns = *count.read(cx);
        let probe = canvas(
            move |bounds, _, cx| {
                let fits = fitting(bounds.size.width, min, gap);
                if fits != columns {
                    // Notifying while drawing would be lost; the keyed
                    // state's notice redraws the view that holds it.
                    cx.defer(move |cx| {
                        count.update(cx, |count, cx| {
                            *count = fits;
                            cx.notify();
                        });
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .relative()
            .grid()
            .grid_cols(columns)
            .gap_x(gap)
            .gap_y(self.row_gap.unwrap_or(gap))
            .w_full()
            .child(probe)
            .children(self.children)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_many_columns_fit_as_css_auto_fill_makes() {
        let (min, gap) = (px(120.0), px(8.0));
        assert_eq!(fitting(px(0.0), min, gap), 1, "never fewer than one");
        assert_eq!(fitting(px(119.0), min, gap), 1);
        assert_eq!(fitting(px(247.0), min, gap), 1, "two need 248");
        assert_eq!(fitting(px(248.0), min, gap), 2);
        assert_eq!(fitting(px(1000.0), min, gap), 7);
    }
}
