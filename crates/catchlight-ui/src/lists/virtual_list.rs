//! Lists and grids that draw only the rows in view.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::base::{Scrollbar, ScrollbarAxis};
use gpui_kit::{
    AnyElement, App, Bounds, Div, Edges, ElementId, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, RenderOnce, ScrollHandle,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Window, canvas, div, point, px,
};

use crate::common::into_element;
use crate::layout::fitting;

into_element!(VirtualList, VirtualGrid, VirtualSections);

/// Builds the item at an index.
type Build = Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

/// Where rows sit: equally tall `pitch` apart, or at the tops of rows of
/// their own heights, with one more top past the last row.
enum Rows {
    Even { pitch: Pixels, count: usize },
    Varied { tops: Vec<Pixels> },
}

impl Rows {
    /// `heights` in order, `gap` between each.
    fn varied(heights: impl Iterator<Item = Pixels>, gap: Pixels) -> Self {
        let mut tops = vec![px(0.0)];
        let mut at = px(0.0);
        for height in heights {
            at += height + gap;
            tops.push(at);
        }
        Self::Varied { tops }
    }

    const fn count(&self) -> usize {
        match self {
            Self::Even { count, .. } => *count,
            Self::Varied { tops } => tops.len() - 1,
        }
    }

    fn top(&self, row: usize) -> Pixels {
        match self {
            #[expect(clippy::cast_precision_loss, reason = "row counts stay far below 2^24")]
            Self::Even { pitch, .. } => *pitch * row as f32,
            Self::Varied { tops } => tops[row],
        }
    }

    /// The row at `y`, clamped to the rows there are; `count` must not be 0.
    fn at(&self, y: Pixels) -> usize {
        let last = self.count() - 1;
        match self {
            Self::Even { pitch, .. } => {
                let row = (y / (*pitch).max(px(1.0))).floor();
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "clamped to zero and below the row count first"
                )]
                let row = row.clamp(0.0, last as f32) as usize;
                row
            }
            Self::Varied { tops } => tops
                .partition_point(|top| *top <= y)
                .saturating_sub(1)
                .min(last),
        }
    }

    /// The height of everything, less the gap after the last row.
    fn total(&self, gap: Pixels) -> Pixels {
        (self.top(self.count()) - gap).max(px(0.0))
    }
}

/// Rows drawn beyond each edge of the view, so a short scroll shows rows
/// already laid out.
const OVERSCAN: usize = 3;
/// What a row is taken to measure before the first one is drawn.
const GUESS: Pixels = px(32.0);

/// The scroll position of a [`VirtualList`] or [`VirtualGrid`], kept by
/// its owner to bring an item into view. Clones share it.
#[derive(Clone, Default)]
pub struct VirtualScroll {
    handle: ScrollHandle,
    target: Rc<Cell<Option<usize>>>,
}

impl VirtualScroll {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Scrolls the least that shows item `index` whole, on the next draw.
    pub fn scroll_to_item(&self, index: usize) {
        self.target.set(Some(index));
    }
}

impl std::fmt::Debug for VirtualScroll {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VirtualScroll")
            .field("target", &self.target.get())
            .finish_non_exhaustive()
    }
}

/// What a list keeps between draws.
#[derive(Default)]
struct Kept {
    /// The scroll position, when the owner keeps none.
    scroll: VirtualScroll,
    /// The first row's height, when the owner gives none.
    measured: Option<Pixels>,
    /// The grid's width, which sets its columns.
    width: Option<Pixels>,
    /// One focus handle per row drawn, to tell the row holding the focus.
    rows: HashMap<usize, FocusHandle>,
}

/// The rows to draw: those in `view` of `height`, scrolled down by `top`,
/// with an overscan on each side.
fn visible(top: Pixels, view: Pixels, rows: &Rows) -> Range<usize> {
    let count = rows.count();
    if count == 0 {
        return 0..0;
    }
    let first = rows.at(top).saturating_sub(OVERSCAN);
    let last = (rows.at(top + view) + OVERSCAN).min(count - 1);
    first..last + 1
}

/// The scroll offset, as gpui's negative y, that shows the row at `top`
/// of `height` whole while moving the least from `offset`.
fn reveal(offset: Pixels, view: Pixels, top: Pixels, height: Pixels) -> Pixels {
    let shown = -offset;
    if top < shown {
        -top
    } else if top + height > shown + view {
        -(top + height - view)
    } else {
        offset
    }
}

/// The parts the list and the grid share: the scrolled area, its rows
/// placed at their offsets, and the scrollbar.
struct Frame {
    id: ElementId,
    base: Div,
    row_height: Option<Pixels>,
    /// Each row's own height, which overrides `row_height`.
    heights: Option<Rc<dyn Fn(usize) -> Pixels>>,
    row_gap: Pixels,
    scroll: Option<VirtualScroll>,
}

impl Frame {
    fn new(id: ElementId) -> Self {
        Self {
            id,
            base: div(),
            row_height: None,
            heights: None,
            row_gap: px(0.0),
            scroll: None,
        }
    }

    /// Draws `rows` rows, each from `row`, with `columns` telling the frame
    /// how wide it is once known.
    fn render(
        self,
        rows: impl Fn(Option<Pixels>) -> usize,
        row: impl Fn(usize, Option<Pixels>, &mut Window, &mut App) -> AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let kept: Entity<Kept> =
            window.use_keyed_state(self.id.clone(), cx, |_, _| Kept::default());
        let (scroll, measured, width) = {
            let kept = kept.read(cx);
            (
                self.scroll.clone().unwrap_or_else(|| kept.scroll.clone()),
                kept.measured,
                kept.width,
            )
        };
        let count = rows(width);
        let (layout, height) = match &self.heights {
            Some(heights) => (
                Rows::varied((0..count).map(|i| heights(i)), self.row_gap),
                None,
            ),
            None => {
                let height = self.row_height.or(measured);
                let pitch = height.unwrap_or(GUESS) + self.row_gap;
                (Rows::Even { pitch, count }, height)
            }
        };
        let height_of = |row: usize| match &self.heights {
            Some(heights) => Some(heights(row)),
            None => height,
        };
        let bounds = scroll.handle.bounds();
        let view = if bounds.size.height > px(0.0) {
            bounds.size.height
        } else {
            // Not laid out yet: a window's worth, then the real view.
            window.viewport_size().height
        };
        let mut offset = scroll.handle.offset().y;
        let target = scroll
            .target
            .get()
            .filter(|_| count > 0)
            .map(|target| target.min(count - 1));
        if let Some((target, height)) = target.and_then(|t| Some((t, height_of(t)?)))
            && bounds.size.height > px(0.0)
        {
            scroll.target.set(None);
            offset = reveal(offset, view, layout.top(target), height);
            scroll
                .handle
                .set_offset(point(scroll.handle.offset().x, offset));
        } else if scroll.target.get().is_some() {
            window.refresh();
        }
        let mut drawn: Vec<usize> = visible(-offset, view, &layout).collect();
        // A row holding the focus stays drawn, out of view, so the field
        // in it keeps its focus and its draft.
        let held: Vec<usize> = kept
            .read(cx)
            .rows
            .iter()
            .filter(|(index, handle)| {
                **index < count && !drawn.contains(index) && handle.contains_focused(window, cx)
            })
            .map(|(index, _)| *index)
            .collect();
        drawn.extend(held);
        let handles: HashMap<usize, FocusHandle> = {
            let rows = &kept.read(cx).rows;
            drawn
                .iter()
                .map(|&index| {
                    let handle = rows
                        .get(&index)
                        .cloned()
                        .unwrap_or_else(|| cx.focus_handle());
                    (index, handle)
                })
                .collect()
        };
        // Written only when the rows drawn change: a write while drawing
        // builds again whatever read the kept state.
        let same = {
            let rows = &kept.read(cx).rows;
            rows.len() == handles.len() && handles.keys().all(|index| rows.contains_key(index))
        };
        if !same {
            kept.update(cx, |kept, _| kept.rows.clone_from(&handles));
        }

        let first = drawn.first().copied();
        let mut content = div().relative().w_full().h(layout.total(self.row_gap));
        for &index in &drawn {
            let top = layout.top(index);
            let mut placed = div()
                .id(("row", index))
                .absolute()
                .top(top)
                .left_0()
                .right_0()
                .track_focus(&handles[&index])
                // The row's handle only tells where the focus is: a press
                // on the row itself leaves the focus where it was.
                .child(
                    div()
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .child(row(index, width, window, cx)),
                );
            if let Some(height) = height_of(index) {
                placed = placed.h(height);
            }
            if self.row_height.is_none() && self.heights.is_none() && Some(index) == first {
                let kept = kept.clone();
                placed = placed.child(
                    canvas(
                        move |bounds: Bounds<Pixels>, _, cx| {
                            if measured != Some(bounds.size.height) && bounds.size.height > px(0.0)
                            {
                                cx.defer(move |cx| {
                                    kept.update(cx, |kept, cx| {
                                        kept.measured = Some(bounds.size.height);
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
                    .size_full(),
                );
            }
            content = content.child(placed);
        }
        let watched = kept.clone();
        let probe = canvas(
            move |bounds: Bounds<Pixels>, _, cx| {
                if width != Some(bounds.size.width) {
                    cx.defer(move |cx| {
                        watched.update(cx, |kept, cx| {
                            kept.width = Some(bounds.size.width);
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
        let scrollbar_id = ElementId::Name(format!("{} scrollbar", self.id).into());
        self.base
            .id(self.id)
            .relative()
            .min_h_0()
            .child(probe)
            .child(
                div()
                    .id("virtual")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll.handle)
                    .child(content),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::new(&scroll.handle)
                        .id(scrollbar_id)
                        .axis(ScrollbarAxis::Vertical)
                        .viewport_from_layout(),
                ),
            )
            .into_any_element()
    }
}

/// A list that draws only the rows in view and a few around them, for
/// content that grows with the model. Its rows are equally tall, the
/// height given or the first row's as drawn, unless each is given its own. It scrolls itself with the
/// theme's scrollbar; size it as any element, with a height to scroll in.
/// A row holding the focus stays drawn while scrolled out of view.
#[must_use]
pub struct VirtualList {
    frame: Frame,
    count: usize,
    build: Build,
}

impl VirtualList {
    /// `count` rows, row `i` built by `build(i)` when it is drawn.
    pub fn new(
        id: impl Into<ElementId>,
        count: usize,
        build: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            frame: Frame::new(id.into()),
            count,
            build: Box::new(build),
        }
    }

    /// Each row's height; without it the first row drawn sets it.
    pub const fn row_height(mut self, height: Pixels) -> Self {
        self.frame.row_height = Some(height);
        self
    }

    /// Each row's own height, for rows that differ, as headings among
    /// entries; it overrides [`VirtualList::row_height`].
    pub fn heights(mut self, heights: impl Fn(usize) -> Pixels + 'static) -> Self {
        self.frame.heights = Some(Rc::new(heights));
        self
    }

    /// Space between rows.
    pub const fn gap(mut self, gap: Pixels) -> Self {
        self.frame.row_gap = gap;
        self
    }

    /// The owner's scroll position, to bring a row into view.
    pub fn scroll(mut self, scroll: &VirtualScroll) -> Self {
        self.frame.scroll = Some(scroll.clone());
        self
    }
}

impl std::fmt::Debug for VirtualList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VirtualList")
            .field("id", &self.frame.id)
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

impl Styled for VirtualList {
    fn style(&mut self) -> &mut StyleRefinement {
        self.frame.base.style()
    }
}

impl RenderOnce for VirtualList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (count, build) = (self.count, self.build);
        self.frame.render(
            |_| count,
            |index, _, window, cx| build(index, window, cx),
            window,
            cx,
        )
    }
}

/// A grid of as many equal columns as fit, each at least a given width, as
/// [`auto_columns`](crate::auto_columns), that draws only the rows in view.
/// Its rows are equally tall: the height given, or the first row's as
/// drawn. It scrolls itself; size it with a height to scroll in. A row
/// holding the focus stays drawn while scrolled out of view.
#[must_use]
pub struct VirtualGrid {
    frame: Frame,
    count: usize,
    min: Pixels,
    gap: Pixels,
    build: Build,
}

impl VirtualGrid {
    /// `count` items in columns at least `min` wide, item `i` built by
    /// `build(i)` when its row is drawn.
    pub fn new(
        id: impl Into<ElementId>,
        count: usize,
        min: Pixels,
        build: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            frame: Frame::new(id.into()),
            count,
            min,
            gap: px(8.0),
            build: Box::new(build),
        }
    }

    /// Space between columns, and between rows unless
    /// [`VirtualGrid::row_gap`] says otherwise; 8 px until set.
    pub const fn gap(mut self, gap: Pixels) -> Self {
        self.gap = gap;
        self.frame.row_gap = gap;
        self
    }

    pub const fn row_gap(mut self, gap: Pixels) -> Self {
        self.frame.row_gap = gap;
        self
    }

    /// Each row's height; without it the first row drawn sets it.
    pub const fn row_height(mut self, height: Pixels) -> Self {
        self.frame.row_height = Some(height);
        self
    }

    /// The owner's scroll position, to bring an item into view.
    pub fn scroll(mut self, scroll: &VirtualScroll) -> Self {
        self.frame.scroll = Some(scroll.clone());
        self
    }
}

impl std::fmt::Debug for VirtualGrid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VirtualGrid")
            .field("id", &self.frame.id)
            .field("count", &self.count)
            .field("min", &self.min)
            .finish_non_exhaustive()
    }
}

impl Styled for VirtualGrid {
    fn style(&mut self) -> &mut StyleRefinement {
        self.frame.base.style()
    }
}

impl RenderOnce for VirtualGrid {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (count, min, gap, build) = (self.count, self.min, self.gap, self.build);
        let columns = move |width: Option<Pixels>| {
            width.map_or(1, |width| usize::from(fitting(width, min, gap)))
        };
        // The target is an item; the frame scrolls by rows.
        if let Some(scroll) = &self.frame.scroll
            && let Some(item) = scroll.target.get()
        {
            let width = window
                .use_keyed_state(self.frame.id.clone(), cx, |_, _| Kept::default())
                .read(cx)
                .width;
            scroll.target.set(Some(item / columns(width)));
        }
        self.frame.render(
            |width| count.div_ceil(columns(width)),
            |row, width, window, cx| {
                let columns = columns(width);
                let start = row * columns;
                div()
                    .flex()
                    .gap(gap)
                    .w_full()
                    .children((start..start + columns).map(|index| {
                        let cell = div().flex_1().min_w_0();
                        if index < count {
                            cell.child(build(index, window, cx))
                        } else {
                            // Keeps the last row's items as wide as the rest.
                            cell
                        }
                    }))
                    .into_any_element()
            },
            window,
            cx,
        )
    }
}

/// One part of a [`VirtualSections`]: items in as many equal columns as
/// fit, or one item across the whole width.
#[must_use]
pub struct GridSection {
    kind: SectionKind,
    gap: Pixels,
    row_gap: Option<Pixels>,
    padding: Edges<Pixels>,
}

enum SectionKind {
    Items {
        count: usize,
        height: Rc<dyn Fn(usize) -> Pixels>,
        build: Rc<BuildItem>,
    },
    Full {
        height: Rc<dyn Fn(Pixels) -> Pixels>,
        build: Rc<BuildOne>,
    },
}

/// Builds a section's item at an index.
type BuildItem = dyn Fn(usize, &mut Window, &mut App) -> AnyElement;
/// Builds a section's one full-width item.
type BuildOne = dyn Fn(&mut Window, &mut App) -> AnyElement;

impl std::fmt::Debug for GridSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match &self.kind {
            SectionKind::Items { count, .. } => format!("{count} items"),
            SectionKind::Full { .. } => "full width".to_owned(),
        };
        f.debug_struct("GridSection")
            .field("kind", &kind)
            .field("gap", &self.gap)
            .field("padding", &self.padding)
            .finish_non_exhaustive()
    }
}

impl GridSection {
    /// `count` items, item `i` of `height(i)` built by `build(i)` when its
    /// row is drawn; a row is as tall as its tallest item, items top-aligned.
    pub fn items(
        count: usize,
        height: impl Fn(usize) -> Pixels + 'static,
        build: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self::of(SectionKind::Items {
            count,
            height: Rc::new(height),
            build: Rc::new(build),
        })
    }

    /// One item across the width, as a heading, `height(width)` tall for
    /// the width inside the section's padding, so a wrapping hint can say
    /// how tall it is.
    pub fn full(
        height: impl Fn(Pixels) -> Pixels + 'static,
        build: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self::of(SectionKind::Full {
            height: Rc::new(height),
            build: Rc::new(build),
        })
    }

    fn of(kind: SectionKind) -> Self {
        Self {
            kind,
            gap: px(8.0),
            row_gap: None,
            padding: Edges::default(),
        }
    }

    /// Space between columns, and between rows unless
    /// [`GridSection::row_gap`] says otherwise; 8 px until set.
    pub const fn gap(mut self, gap: Pixels) -> Self {
        self.gap = gap;
        self
    }

    pub const fn row_gap(mut self, gap: Pixels) -> Self {
        self.row_gap = Some(gap);
        self
    }

    /// Space around the section, inside the grid's width.
    pub const fn padding(mut self, padding: Edges<Pixels>) -> Self {
        self.padding = padding;
        self
    }
}

/// A drawn row of a [`VirtualSections`]: a row of a section's items, or
/// its one full-width item.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Slot {
    section: usize,
    /// The section's first item in the row, and how many the row holds.
    first: usize,
    items: usize,
    columns: usize,
    /// The first item's index across all the sections.
    global: usize,
    /// Space above and below the row, and the tallest item's height.
    above: Pixels,
    below: Pixels,
    height: Pixels,
}

impl Slot {
    fn total(&self) -> Pixels {
        self.above + self.height + self.below
    }
}

/// The rows the sections make at `width`, none drawn before it is known.
fn slots(sections: &[GridSection], min: Pixels, width: Option<Pixels>) -> Vec<Slot> {
    let mut slots = Vec::new();
    let mut global = 0;
    for (section, part) in sections.iter().enumerate() {
        let pad = &part.padding;
        let inside = width.map(|width| (width - pad.left - pad.right).max(px(0.0)));
        match &part.kind {
            SectionKind::Items { count, height, .. } => {
                let count = *count;
                let columns = inside
                    .map_or(1, |inside| usize::from(fitting(inside, min, part.gap)))
                    .max(1);
                let rows = count.div_ceil(columns);
                for row in 0..rows {
                    let first = row * columns;
                    let items = columns.min(count - first);
                    let tallest = (first..first + items)
                        .map(|item| height(item))
                        .fold(px(0.0), Pixels::max);
                    slots.push(Slot {
                        section,
                        first,
                        items,
                        columns,
                        global: global + first,
                        above: if row == 0 {
                            pad.top
                        } else {
                            part.row_gap.unwrap_or(part.gap)
                        },
                        below: if row + 1 == rows { pad.bottom } else { px(0.0) },
                        height: tallest,
                    });
                }
                global += count;
            }
            SectionKind::Full { height, .. } => {
                slots.push(Slot {
                    section,
                    first: 0,
                    items: 1,
                    columns: 1,
                    global,
                    above: pad.top,
                    below: pad.bottom,
                    height: height(inside.unwrap_or(px(0.0))),
                });
                global += 1;
            }
        }
    }
    slots
}

/// The row holding item `item`, counted across the sections.
fn slot_of(slots: &[Slot], item: usize) -> Option<usize> {
    let at = slots.partition_point(|slot| slot.global <= item);
    (at > 0).then(|| at - 1)
}

/// A grid in sections, for content that grows with the model: each section
/// is items in as many equal columns as fit, each at least a given width,
/// or one item across the whole width, as a heading. The owner gives every
/// item's height, so rows of different heights can be placed without
/// drawing them; a row is as tall as its tallest item. It draws only the
/// rows in view and a few around them, scrolls itself with the theme's
/// scrollbar, and keeps a row holding the focus drawn while scrolled out of
/// view. Items are counted across the sections, a full-width item as one,
/// for [`VirtualScroll::scroll_to_item`]; each section's builders hear
/// their own index. Size it with a height to scroll in.
#[must_use]
pub struct VirtualSections {
    frame: Frame,
    min: Pixels,
    sections: Vec<GridSection>,
}

impl VirtualSections {
    /// Columns at least `min` wide in every section of items.
    pub fn new(id: impl Into<ElementId>, min: Pixels) -> Self {
        Self {
            frame: Frame::new(id.into()),
            min,
            sections: Vec::new(),
        }
    }

    pub fn section(mut self, section: GridSection) -> Self {
        self.sections.push(section);
        self
    }

    pub fn sections(mut self, sections: impl IntoIterator<Item = GridSection>) -> Self {
        self.sections.extend(sections);
        self
    }

    /// The owner's scroll position, to bring an item into view.
    pub fn scroll(mut self, scroll: &VirtualScroll) -> Self {
        self.frame.scroll = Some(scroll.clone());
        self
    }
}

impl std::fmt::Debug for VirtualSections {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VirtualSections")
            .field("id", &self.frame.id)
            .field("min", &self.min)
            .field("sections", &self.sections.len())
            .finish_non_exhaustive()
    }
}

impl Styled for VirtualSections {
    fn style(&mut self) -> &mut StyleRefinement {
        self.frame.base.style()
    }
}

impl RenderOnce for VirtualSections {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let width = window
            .use_keyed_state(self.frame.id.clone(), cx, |_, _| Kept::default())
            .read(cx)
            .width;
        let slots: Rc<[Slot]> = slots(&self.sections, self.min, width).into();
        // The target is an item; the frame scrolls by rows.
        if let Some(scroll) = &self.frame.scroll
            && let Some(item) = scroll.target.get()
        {
            scroll.target.set(slot_of(&slots, item));
        }
        let heights = slots.clone();
        self.frame.heights = Some(Rc::new(move |row| heights[row].total()));
        let sections: Rc<[GridSection]> = self.sections.into();
        let count = slots.len();
        self.frame.render(
            |_| count,
            |row, _, window, cx| {
                let slot = slots[row];
                let part = &sections[slot.section];
                let pad = &part.padding;
                let frame = div()
                    .w_full()
                    .pt(slot.above)
                    .pb(slot.below)
                    .pl(pad.left)
                    .pr(pad.right);
                match &part.kind {
                    SectionKind::Items { height, build, .. } => frame
                        .flex()
                        .items_start()
                        .gap(part.gap)
                        .children((0..slot.columns).map(|column| {
                            let cell = div().flex_1().min_w_0();
                            let item = slot.first + column;
                            if column < slot.items {
                                cell.h(height(item)).child(build(item, window, cx))
                            } else {
                                // Keeps a short row's items as wide as the rest.
                                cell
                            }
                        }))
                        .into_any_element(),
                    SectionKind::Full { build, .. } => frame
                        .child(div().h(slot.height).child(build(window, cx)))
                        .into_any_element(),
                }
            },
            window,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_the_rows_in_view_and_an_overscan_around_them() {
        // 20 px rows, a 100 px view scrolled down 200 px: rows 10 to 15
        // show, and three more on each side.
        let even = |count| Rows::Even {
            pitch: px(20.0),
            count,
        };
        assert_eq!(visible(px(200.0), px(100.0), &even(1000)), 7..19);
        assert_eq!(visible(px(0.0), px(100.0), &even(1000)), 0..9);
        assert_eq!(visible(px(0.0), px(100.0), &even(2)), 0..2);
        assert_eq!(visible(px(0.0), px(100.0), &even(0)), 0..0);
        assert_eq!(visible(px(99_999.0), px(100.0), &even(10)), 6..10);
    }

    #[test]
    fn reveals_an_item_by_the_least_scroll() {
        // A 100 px view of 20 px rows at the top.
        #[expect(clippy::cast_precision_loss, reason = "small test rows")]
        let at = |offset: f32, row: usize| {
            reveal(px(offset), px(100.0), px(20.0) * row as f32, px(20.0))
        };
        assert_eq!(at(0.0, 2), px(0.0), "already shown");
        assert_eq!(at(0.0, 10), px(-120.0), "below: to the bottom edge");
        assert_eq!(at(-300.0, 3), px(-60.0), "above: to the top edge");
    }

    #[test]
    fn places_rows_of_their_own_heights() {
        // A 30 px heading, then 50 px rows, 2 px apart.
        let rows = Rows::varied(
            (0..10).map(|i| if i == 0 { px(30.0) } else { px(50.0) }),
            px(2.0),
        );
        assert_eq!(rows.top(1), px(32.0));
        assert_eq!(rows.top(3), px(136.0));
        assert_eq!(rows.at(px(31.0)), 0, "the gap below a row is its own");
        assert_eq!(rows.at(px(32.0)), 1);
        assert_eq!(rows.at(px(9_999.0)), 9);
        assert_eq!(rows.total(px(2.0)), px(30.0 + 9.0 * 52.0));
        // A 100 px view at the top shows rows 0 to 2, and 3 more below.
        assert_eq!(visible(px(0.0), px(100.0), &rows), 0..6);
    }

    #[test]
    fn sections_lay_out_rows_as_tall_as_their_tallest_item() {
        // 250 px wide less 8 px padding a side: three 70 px columns with 8 px
        // gaps. Items: 5 of 30 px, item 4 of 46; a 21 px heading; 2 more.
        let pad = Edges {
            top: px(0.0),
            right: px(8.0),
            bottom: px(10.0),
            left: px(8.0),
        };
        let cards = |count| {
            GridSection::items(
                count,
                |i| if i == 4 { px(46.0) } else { px(30.0) },
                |_, _, _| div().into_any_element(),
            )
            .gap(px(8.0))
            .row_gap(px(1.0))
            .padding(pad)
        };
        let sections = [
            cards(5),
            GridSection::full(|_| px(21.0), |_, _| div().into_any_element()),
            cards(2),
        ];
        let rows = slots(&sections, px(70.0), Some(px(250.0)));
        let heights: Vec<f32> = rows.iter().map(|slot| f32::from(slot.total())).collect();
        // Rows of 3 and 2 items, the heading, then a row of 2.
        assert_eq!(heights, [30.0, 1.0 + 46.0 + 10.0, 21.0, 30.0 + 10.0]);
        assert_eq!(slot_of(&rows, 0), Some(0));
        assert_eq!(slot_of(&rows, 4), Some(1));
        assert_eq!(slot_of(&rows, 5), Some(2), "the heading counts as an item");
        assert_eq!(slot_of(&rows, 7), Some(3));
        // Nothing known of the width yet: one column.
        assert_eq!(slots(&sections, px(70.0), None).len(), 5 + 1 + 2);
    }
}
