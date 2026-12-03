//! A virtualized tree whose rows the app lays out.

use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render,
    RenderOnce, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, UniformListScrollHandle, Window, div, px, uniform_list,
};

use crate::basics::{Icon, Reveal};
use crate::common::{ValueHandler, alpha, into_element};
use crate::theme::TOKENS;

into_element!(Tree);

/// The web's indent per level: a 9 px margin, the 1 px guide and 5 px of
/// padding.
const INDENT: f32 = 15.0;
/// Where a level's guide line sits from the level's left edge.
const GUIDE: f32 = 9.0;

/// Where a drop lands, from where the pointer is over the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropZone {
    /// The row's top quarter: before the row, as its sibling.
    Before,
    /// The middle half: inside the row, as its child.
    Into,
    /// The bottom quarter: after the row, as its sibling.
    After,
}

impl DropZone {
    /// The zone at `fraction` of the row's height from its top.
    #[must_use]
    pub fn at(fraction: f32) -> Self {
        if fraction < 0.25 {
            Self::Before
        } else if fraction > 0.75 {
            Self::After
        } else {
            Self::Into
        }
    }
}

/// What a [`Tree`] tells its owner. Its owner keeps the rows, which row is
/// selected and which are expanded, and changes them as it sees fit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeEvent {
    /// A click or an arrow key asked for `id` to be selected.
    Select(SharedString),
    /// The disclosure or an arrow key asked for `id` to open or close.
    Expand(SharedString, bool),
    /// A rename committed a new, non-empty, trimmed name.
    Rename(SharedString, SharedString),
    /// A rename of `id` ended without a new name: Escape, or Enter or the
    /// focus leaving with the name empty or unchanged.
    RenameCancelled(SharedString),
    /// `dragged` was dropped at `zone` of `target`, where the owner's
    /// `can_drop` allowed it.
    Drop {
        dragged: SharedString,
        target: SharedString,
        zone: DropZone,
    },
}

/// One visible row: an id the events name, a label and the depth below the
/// tree's top level.
#[must_use]
#[derive(Debug, Clone)]
pub struct TreeRow {
    id: SharedString,
    label: SharedString,
    depth: usize,
    /// `Some` for a row with children: whether they show.
    expanded: Option<bool>,
    muted: bool,
    fixed: bool,
}

impl TreeRow {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, depth: usize) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            depth,
            expanded: None,
            muted: false,
            fixed: false,
        }
    }

    /// A row with children, showing them if `expanded`.
    pub const fn branch(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    /// Dims the label, as the web's hidden nodes.
    pub const fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// A row that cannot be dragged or renamed, as the web's root.
    pub const fn fixed(mut self, fixed: bool) -> Self {
        self.fixed = fixed;
        self
    }
}

/// The rows below `index` in its subtree: those after it that are deeper.
fn subtree_end(depths: &[usize], index: usize) -> usize {
    depths[index + 1..]
        .iter()
        .position(|&depth| depth <= depths[index])
        .map_or(depths.len(), |offset| index + 1 + offset)
}

/// Whether `target` is `dragged` or inside it, where nothing can land.
#[must_use]
pub fn inside(depths: &[usize], dragged: usize, target: usize) -> bool {
    (dragged..subtree_end(depths, dragged)).contains(&target)
}

/// The name a rename ending with `draft` commits, trimmed, if `commit`
/// and it is neither empty nor still `from`.
fn renamed(commit: bool, draft: &str, from: &str) -> Option<String> {
    let name = draft.trim();
    (commit && !name.is_empty() && name != from).then(|| name.to_owned())
}

/// The row the up or down arrow selects from `from`, staying put at the
/// ends; the first or last row when none is selected.
#[must_use]
pub fn next_row(count: usize, from: Option<usize>, down: bool) -> Option<usize> {
    match (from, down) {
        _ if count == 0 => None,
        (None, true) => Some(0),
        (None, false) => Some(count - 1),
        (Some(at), true) => Some((at + 1).min(count - 1)),
        (Some(at), false) => Some(at.saturating_sub(1)),
    }
}

type Leading = Rc<dyn Fn(&SharedString, &mut Window, &mut App) -> AnyElement>;
/// Builds a row's trailing content, told whether the row is hovered or
/// holds the focus.
type Trailing = Rc<dyn Fn(&SharedString, bool, &mut Window, &mut App) -> AnyElement>;
type CanDrop = Rc<dyn Fn(&SharedString, &SharedString, DropZone, &App) -> bool>;

/// What a [`Tree`] keeps between renders: its scroll position, focus, the
/// rename in progress and the drop the pointer is over. Clones share it.
#[derive(Clone)]
pub struct TreeState(Entity<Inner>);

struct Inner {
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    renaming: Option<Rename>,
    over: Option<(usize, DropZone)>,
    /// Set by the element each render, so the latest closure answers.
    on_event: Option<ValueHandler<TreeEvent>>,
}

struct Rename {
    id: SharedString,
    from: SharedString,
    input: Entity<InputState>,
    _events: Subscription,
}

impl Inner {
    fn emit(&self, event: &TreeEvent, window: &mut Window, cx: &mut App) {
        if let Some(handler) = self.on_event.clone() {
            handler(event, window, cx);
        }
    }

    fn rename_heard(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::PressEnter { .. } => {
                self.finish_rename(true, window, cx);
                window.focus(&self.focus, cx);
            }
            InputEvent::Blur => self.finish_rename(true, window, cx),
            _ => {}
        }
    }

    fn finish_rename(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = self.renaming.take() else {
            return;
        };
        cx.notify();
        let draft = rename.input.read(cx).value();
        let event = match renamed(commit, &draft, &rename.from) {
            Some(name) => TreeEvent::Rename(rename.id, name.into()),
            None => TreeEvent::RenameCancelled(rename.id),
        };
        self.emit(&event, window, cx);
    }
}

impl TreeState {
    pub fn new(cx: &mut App) -> Self {
        Self(cx.new(|cx| Inner {
            focus: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            renaming: None,
            over: None,
            on_event: None,
        }))
    }

    /// Scrolls so the row at `index` shows.
    pub fn scroll_to(&self, index: usize, cx: &App) {
        self.0
            .read(cx)
            .scroll
            .scroll_to_item(index, ScrollStrategy::Nearest);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = self.0.read(cx).focus.clone();
        window.focus(&focus, cx);
    }

    /// Opens a rename of the row `id`, which shows `name` to start from.
    pub fn rename(
        &self,
        id: impl Into<SharedString>,
        name: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (id, name) = (id.into(), name.into());
        self.0.update(cx, |inner, cx| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(name.clone()));
            let events =
                cx.subscribe_in(&input, window, |inner: &mut Inner, _, event, window, cx| {
                    inner.rename_heard(event, window, cx);
                });
            input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
            inner.renaming = Some(Rename {
                id,
                from: name,
                input,
                _events: events,
            });
            cx.notify();
        });
    }

    fn cancel_rename(&self, window: &mut Window, cx: &mut App) {
        self.0.update(cx, |inner, cx| {
            inner.finish_rename(false, window, cx);
            window.focus(&inner.focus, cx);
        });
    }

    fn hover_drop(&self, over: Option<(usize, DropZone)>, cx: &mut App) {
        self.0.update(cx, |inner, cx| {
            if inner.over != over {
                inner.over = over;
                cx.notify();
            }
        });
    }
}

impl std::fmt::Debug for TreeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("TreeState")
            .field(&self.0.entity_id())
            .finish()
    }
}

/// What a row's drag carries: the tree and the row it left.
struct Dragged {
    tree: gpui_kit::EntityId,
    row: usize,
    label: SharedString,
}

/// The label that follows the pointer during a drag.
struct Ghost(SharedString);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = &TOKENS;
        div()
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface)
            .text_size(px(12.5))
            .text_color(t.text)
            .child(self.0.clone())
    }
}

/// A tree of rows the app lays out, as the web's node tree: it passes the
/// visible rows in order with their depth, and hears [`TreeEvent`]s. Only
/// the rows in view are built. A row selects on click and renames on a
/// double-click or F2, where Enter or a blur commits and Escape cancels.
/// Up and down move the selection; left and right close and open it. A
/// drag drops before, into or after another row, by its top quarter, its
/// middle or its bottom quarter, wherever `can_drop` allows.
#[must_use]
pub struct Tree {
    id: ElementId,
    state: TreeState,
    rows: Vec<TreeRow>,
    selected: Option<SharedString>,
    leading: Option<Leading>,
    trailing: Option<Trailing>,
    /// Whether the trailing content is told the row's hover and focus.
    trailing_on_hover: bool,
    can_drop: Option<CanDrop>,
    on_event: Option<ValueHandler<TreeEvent>>,
}

impl Tree {
    pub fn new(id: impl Into<ElementId>, state: &TreeState) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            rows: Vec::new(),
            selected: None,
            leading: None,
            trailing: None,
            trailing_on_hover: false,
            can_drop: None,
            on_event: None,
        }
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = TreeRow>) -> Self {
        self.rows.extend(rows);
        self
    }

    pub fn selected(mut self, id: Option<impl Into<SharedString>>) -> Self {
        self.selected = id.map(Into::into);
        self
    }

    /// What shows before a row's label, as the web's kind icon.
    pub fn leading(
        mut self,
        content: impl Fn(&SharedString, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.leading = Some(Rc::new(content));
        self
    }

    /// What shows after a row's label.
    pub fn trailing(
        mut self,
        content: impl Fn(&SharedString, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.trailing = Some(Rc::new(move |id, _, window, cx| content(id, window, cx)));
        self.trailing_on_hover = false;
        self
    }

    /// What shows after a row's label, told whether the row is hovered or
    /// is the selected row of a focused tree, as the web's visibility
    /// toggle, which shows only then. Build tools only when told, keeping
    /// their room, so the rows out of reach cost nothing.
    pub fn trailing_on_hover(
        mut self,
        content: impl Fn(&SharedString, bool, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.trailing = Some(Rc::new(content));
        self.trailing_on_hover = true;
        self
    }

    /// Which drops to allow: the dragged row, the row under the pointer
    /// and the zone, with the app to read its own state from. A row never
    /// lands in itself or below itself, and without this nothing drops.
    pub fn can_drop(
        mut self,
        allowed: impl Fn(&SharedString, &SharedString, DropZone, &App) -> bool + 'static,
    ) -> Self {
        self.can_drop = Some(Rc::new(allowed));
        self
    }

    pub fn on_event(
        mut self,
        handler: impl Fn(&TreeEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_event = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for Tree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tree")
            .field("id", &self.id)
            .field("rows", &self.rows)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

/// What every row of one render shares.
struct Shared {
    tree: gpui_kit::EntityId,
    state: TreeState,
    rows: Vec<TreeRow>,
    depths: Vec<usize>,
    selected: Option<usize>,
    over: Option<(usize, DropZone)>,
    renaming: Option<(SharedString, Entity<InputState>)>,
    leading: Option<Leading>,
    trailing: Option<Trailing>,
    /// Whether the trailing content is told the row's hover and focus.
    trailing_on_hover: bool,
    can_drop: Option<CanDrop>,
    focus: FocusHandle,
}

impl Shared {
    fn emit(&self, event: &TreeEvent, window: &mut Window, cx: &mut App) {
        let inner = self.state.0.read(cx);
        if let Some(handler) = inner.on_event.clone() {
            handler(event, window, cx);
        }
    }

    /// The drop at `position` over row `target`, if allowed.
    fn drop_at(
        &self,
        dragged: usize,
        target: usize,
        fraction: f32,
        cx: &App,
    ) -> Option<(usize, DropZone)> {
        let zone = DropZone::at(fraction);
        if inside(&self.depths, dragged, target) {
            return None;
        }
        let allowed = self.can_drop.as_ref()?;
        allowed(&self.rows[dragged].id, &self.rows[target].id, zone, cx).then_some((target, zone))
    }
}

fn row(shared: &Rc<Shared>, index: usize, window: &mut Window, cx: &mut App) -> AnyElement {
    let t = &TOKENS;
    let entry = &shared.rows[index];
    let selected = shared.selected == Some(index);
    let indent = px(INDENT * entry.depth as f32);
    let mut row = div()
        .id(index)
        .relative()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(5.0))
        .h(t.row_height)
        .pl(px(2.0))
        .pr(px(4.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(alpha(t.accent, 0.0));
    row = if selected {
        row.bg(t.accent_soft)
    } else {
        row.hover(|style| style.bg(TOKENS.row_hover))
    };
    // The web colours one side of the row's border; gpui colours all four,
    // so a line stands in for a side.
    let line = || {
        div()
            .absolute()
            .left_0()
            .right_0()
            .h(px(1.0))
            .bg(TOKENS.accent)
    };
    row = match shared.over {
        Some((over, zone)) if over == index => match zone {
            DropZone::Into => row.border_color(t.accent),
            DropZone::Before => row.child(line().top(px(-1.0))),
            DropZone::After => row.child(line().bottom(px(-1.0))),
        },
        _ => row,
    };
    let toggle = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(12.0))
        .h(px(20.0));
    row = row.child(match entry.expanded {
        Some(expanded) => {
            let (shared, id) = (shared.clone(), entry.id.clone());
            toggle
                .id("toggle")
                .text_color(t.text_dim)
                .child(
                    if expanded { Icon::Down } else { Icon::Chevron }
                        .sized(px(12.0))
                        .text_color(t.text_dim),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    shared.emit(&TreeEvent::Expand(id.clone(), !expanded), window, cx);
                })
                .into_any_element()
        }
        None => toggle.into_any_element(),
    });
    if let Some(leading) = &shared.leading {
        row = row.child(
            div()
                .flex()
                .flex_none()
                .text_color(t.text_dim)
                .child(leading(&entry.id, window, cx)),
        );
    }
    let renaming = shared
        .renaming
        .as_ref()
        .filter(|(id, _)| *id == entry.id)
        .map(|(_, input)| input.clone());
    if let Some(input) = renaming {
        let state = shared.state.clone();
        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(22.0))
                .rounded(px(4.0))
                .bg(t.well)
                .border_1()
                .border_color(t.accent)
                .key_context(crate::inputs::TEXT_ENTRY)
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        state.cancel_rename(window, cx);
                    }
                })
                .child(
                    Input::new(&input)
                        .appearance(false)
                        .small()
                        .h_full()
                        .px(px(5.0))
                        .text_size(px(12.5)),
                ),
        );
    } else {
        let mut label = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .text_size(px(12.5))
            .text_color(t.text_secondary)
            .child(entry.label.clone());
        if selected {
            label = label
                .text_color(t.selection_text)
                .font_weight(FontWeight(550.0));
        }
        if entry.muted {
            label = label.opacity(0.4);
        }
        row = row.child(label);
    }
    if let Some(trailing) = &shared.trailing {
        let shown = if shared.trailing_on_hover {
            let reveal = Reveal::new(
                ElementId::Name(format!("trailing {}", entry.id).into()),
                window,
                cx,
            );
            row = reveal.host(row);
            reveal.is_shown(window, cx) || (selected && shared.focus.contains_focused(window, cx))
        } else {
            true
        };
        row = row.child(
            div()
                .flex()
                .flex_none()
                .child(trailing(&entry.id, shown, window, cx)),
        );
    }

    let clicked = shared.clone();
    row = row.on_click(move |event, window, cx| {
        window.focus(&clicked.focus, cx);
        let entry = &clicked.rows[index];
        if event.click_count() == 2 && !entry.fixed {
            clicked
                .state
                .rename(entry.id.clone(), entry.label.clone(), window, cx);
        } else if clicked.selected != Some(index) {
            clicked.emit(&TreeEvent::Select(entry.id.clone()), window, cx);
        }
    });
    if !entry.fixed {
        let tree = shared.tree;
        let label = entry.label.clone();
        row = row.on_drag(
            Dragged {
                tree,
                row: index,
                label,
            },
            |dragged, _, _, cx| cx.new(|_| Ghost(dragged.label.clone())),
        );
    }
    let (moved, dropped) = (shared.clone(), shared.clone());
    let row = row
        .on_drag_move::<Dragged>(move |event, _, cx| {
            let position = event.event.position;
            let bounds = event.bounds;
            if !bounds.contains(&position) {
                return;
            }
            let dragged = event.drag(cx);
            if dragged.tree != moved.tree {
                return;
            }
            let fraction = (position.y - bounds.top()) / bounds.size.height;
            let over = moved.drop_at(dragged.row, index, fraction, cx);
            moved.state.hover_drop(over, cx);
        })
        .on_drop::<Dragged>(move |dragged, window, cx| {
            let over = dropped.state.0.read(cx).over;
            dropped.state.hover_drop(None, cx);
            if dragged.tree != dropped.tree {
                return;
            }
            if let Some((target, zone)) = over.filter(|(target, _)| *target == index) {
                let event = TreeEvent::Drop {
                    dragged: dropped.rows[dragged.row].id.clone(),
                    target: dropped.rows[target].id.clone(),
                    zone,
                };
                dropped.emit(&event, window, cx);
            }
        });
    // The row sits at its depth, as the web's nested lists, with the guides
    // of the levels above it continuous across rows.
    let mut line = div().relative().flex().w_full().pl(indent).child(row);
    for level in 0..entry.depth {
        line = line.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(INDENT * level as f32 + GUIDE))
                .w(px(1.0))
                .bg(t.border),
        );
    }
    line.into_any_element()
}

impl RenderOnce for Tree {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tree = self.state.0.entity_id();
        let (focus, scroll, over, renaming) = self.state.0.update(cx, |inner, _| {
            inner.on_event = self.on_event;
            (
                inner.focus.clone(),
                inner.scroll.clone(),
                inner.over,
                inner
                    .renaming
                    .as_ref()
                    .map(|rename| (rename.id.clone(), rename.input.clone())),
            )
        });
        let selected = self
            .selected
            .as_ref()
            .and_then(|id| self.rows.iter().position(|row| row.id == *id));
        let count = self.rows.len();
        let shared = Rc::new(Shared {
            tree,
            state: self.state.clone(),
            depths: self.rows.iter().map(|row| row.depth).collect(),
            rows: self.rows,
            selected,
            over,
            renaming,
            leading: self.leading,
            trailing: self.trailing,
            trailing_on_hover: self.trailing_on_hover,
            can_drop: self.can_drop,
            focus: focus.clone(),
        });
        let listed = shared.clone();
        let list = uniform_list("rows", count, move |range, window, cx| {
            range.map(|index| row(&listed, index, window, cx)).collect()
        })
        .track_scroll(&scroll)
        .size_full()
        .px(px(6.0));
        let (keyed, left) = (shared.clone(), shared);
        div()
            .id(self.id)
            .relative()
            .size_full()
            .min_h_0()
            .track_focus(&focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let shared = &keyed;
                if shared.renaming.is_some() {
                    return;
                }
                let key = event.keystroke.key.as_str();
                match key {
                    "up" | "down" => {
                        if let Some(next) =
                            next_row(shared.rows.len(), shared.selected, key == "down")
                        {
                            shared.state.scroll_to(next, cx);
                            if shared.selected != Some(next) {
                                let id = shared.rows[next].id.clone();
                                shared.emit(&TreeEvent::Select(id), window, cx);
                            }
                        }
                    }
                    "left" | "right" => {
                        let open = key == "right";
                        let Some(row) = shared.selected.map(|at| &shared.rows[at]) else {
                            return;
                        };
                        if row.expanded == Some(!open) {
                            shared.emit(&TreeEvent::Expand(row.id.clone(), open), window, cx);
                        }
                    }
                    "f2" => {
                        let Some(row) = shared.selected.map(|at| &shared.rows[at]) else {
                            return;
                        };
                        if !row.fixed {
                            shared
                                .state
                                .rename(row.id.clone(), row.label.clone(), window, cx);
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            })
            .on_drag_move::<Dragged>(move |event, _, cx| {
                if !event.bounds.contains(&event.event.position) {
                    left.state.hover_drop(None, cx);
                }
            })
            .child(list)
            .vertical_scrollbar(&scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::{DropZone, inside, next_row, renamed};

    #[test]
    fn a_rename_commits_only_a_new_non_empty_name() {
        assert_eq!(
            renamed(true, " Arm L ", "Left arm"),
            Some("Arm L".to_owned())
        );
        assert_eq!(renamed(true, "Left arm ", "Left arm"), None);
        assert_eq!(renamed(true, "   ", "Left arm"), None);
        assert_eq!(renamed(false, "Arm L", "Left arm"), None);
    }

    #[test]
    fn quarters_go_beside_and_the_middle_goes_in() {
        assert_eq!(DropZone::at(0.1), DropZone::Before);
        assert_eq!(DropZone::at(0.25), DropZone::Into);
        assert_eq!(DropZone::at(0.5), DropZone::Into);
        assert_eq!(DropZone::at(0.75), DropZone::Into);
        assert_eq!(DropZone::at(0.9), DropZone::After);
    }

    #[test]
    fn a_row_never_lands_in_its_own_subtree() {
        // root, a, a/b, a/b/c, d
        let depths = [0, 1, 2, 3, 1];
        assert!(inside(&depths, 1, 1));
        assert!(inside(&depths, 1, 3));
        assert!(!inside(&depths, 1, 4));
        assert!(!inside(&depths, 2, 1));
        assert!(inside(&depths, 0, 4));
        assert!(!inside(&depths, 4, 0));
    }

    #[test]
    fn arrows_move_one_row_and_stop_at_the_ends() {
        assert_eq!(next_row(3, None, true), Some(0));
        assert_eq!(next_row(3, None, false), Some(2));
        assert_eq!(next_row(3, Some(1), true), Some(2));
        assert_eq!(next_row(3, Some(2), true), Some(2));
        assert_eq!(next_row(3, Some(0), false), Some(0));
        assert_eq!(next_row(0, None, true), None);
    }
}
