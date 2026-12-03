//! A command palette: a search over the app's commands in a dialog.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    AnyElement, App, DismissEvent, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use super::dialog::Modal;
use crate::basics::Keycap;
use crate::basics::{Icon, Label};
use crate::common::{DISABLED_OPACITY, ValueHandler, into_element};
use crate::inputs::{SearchField, TextFieldState};
use crate::lists::{EmptyState, VirtualList, VirtualScroll};
use crate::theme::TOKENS;

into_element!(CommandPalette);

/// One command a [`CommandPalette`] lists.
#[must_use]
#[derive(Debug, Clone)]
pub struct PaletteCommand {
    id: SharedString,
    name: SharedString,
    detail: Option<SharedString>,
    icon: Option<Icon>,
    shortcut: Option<SharedString>,
    group: Option<SharedString>,
    disabled: bool,
}

impl PaletteCommand {
    /// `id` is what the palette's choose handler hears.
    pub fn new(id: impl Into<SharedString>, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            detail: None,
            icon: None,
            shortcut: None,
            group: None,
            disabled: false,
        }
    }

    /// A second line under the name, as "Tool" or a node's kind.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The shortcut hint, as text the app formats, as "⌘ S" or "V".
    pub fn shortcut(mut self, shortcut: impl Into<SharedString>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// The heading it is listed under. A heading shows where a command's
    /// group differs from the one before it, so the app lists each group's
    /// commands together.
    pub fn group(mut self, group: impl Into<SharedString>) -> Self {
        self.group = Some(group.into());
        self
    }

    /// Shown dimmed, passed over by the arrows and not chosen.
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// The web's command palette: a dialog holding a search field and the
/// commands under it, each with an icon, a name, a detail and a shortcut
/// hint. The app does the matching: the palette tells it each change of
/// the query and lists the commands it is given. Up and down move the
/// highlight past disabled commands, Enter or a click chooses one, and
/// Escape, a click outside or the close button asks the app to close it.
/// Choosing does not close it; the app closes it by no longer rendering it.
/// Render it while it is open: the query starts empty each time it opens.
#[must_use]
pub struct CommandPalette {
    id: ElementId,
    title: SharedString,
    placeholder: SharedString,
    commands: Vec<PaletteCommand>,
    empty: (SharedString, Option<SharedString>),
    on_query: Option<ValueHandler<SharedString>>,
    on_choose: Option<ValueHandler<SharedString>>,
    on_close: Option<ValueHandler<DismissEvent>>,
}

impl CommandPalette {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            title: "Command palette".into(),
            placeholder: "Search commands…".into(),
            commands: Vec::new(),
            empty: ("No matches".into(), None),
            on_query: None,
            on_choose: None,
            on_close: None,
        }
    }

    /// The dialog's title, "Command palette" until set.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = title.into();
        self
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn command(mut self, command: PaletteCommand) -> Self {
        self.commands.push(command);
        self
    }

    pub fn commands(mut self, commands: impl IntoIterator<Item = PaletteCommand>) -> Self {
        self.commands.extend(commands);
        self
    }

    /// What shows when no command is listed: "No matches" until set, and
    /// a line of guidance under it.
    pub fn empty(
        mut self,
        title: impl Into<SharedString>,
        body: Option<impl Into<SharedString>>,
    ) -> Self {
        self.empty = (title.into(), body.map(Into::into));
        self
    }

    /// Hears the query after each edit.
    pub fn on_query(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_query = Some(Rc::new(handler));
        self
    }

    /// Hears the id of the command chosen.
    pub fn on_choose(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_choose = Some(Rc::new(handler));
        self
    }

    pub fn on_close(
        mut self,
        handler: impl Fn(&DismissEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }
}

impl std::fmt::Debug for CommandPalette {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandPalette")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("commands", &self.commands)
            .finish_non_exhaustive()
    }
}

/// What a palette keeps while it is open.
struct Open {
    query: TextFieldState,
    /// The highlighted command's id, which survives the list changing.
    highlighted: Option<SharedString>,
    scroll: VirtualScroll,
}

/// The results' greatest height, past which they scroll.
const RESULTS_HEIGHT: Pixels = px(350.0);

/// A line of the results: a group's heading, or command `n`.
#[derive(Clone, Copy)]
enum Entry {
    Heading(usize),
    Command(usize),
}

impl Entry {
    /// Fixed, so the list can place lines it has not drawn: the web's 48 px
    /// least, which a detail line makes 54.
    const fn height(self, commands: &[PaletteCommand]) -> Pixels {
        match self {
            Self::Heading(0) => px(20.0),
            Self::Heading(_) => px(30.0),
            Self::Command(n) if commands[n].detail.is_some() => px(54.0),
            Self::Command(_) => px(48.0),
        }
    }
}

/// The results' lines: each group's heading before its first command.
fn entries(commands: &[PaletteCommand]) -> Vec<Entry> {
    let mut entries = Vec::with_capacity(commands.len());
    for index in 0..commands.len() {
        if starts_group(commands, index) {
            entries.push(Entry::Heading(index));
        }
        entries.push(Entry::Command(index));
    }
    entries
}

/// Where up or down from `at` lands among the commands that can be
/// chosen, staying put at either end.
pub fn next_command(enabled: &[bool], at: Option<usize>, down: bool) -> Option<usize> {
    let open = |index: &usize| enabled.get(*index).copied().unwrap_or(false);
    let found = match (at, down) {
        (None, _) => (0..enabled.len()).find(open),
        (Some(at), true) => (at + 1..enabled.len()).find(open),
        (Some(at), false) => (0..at).rev().find(open),
    };
    found.or(at)
}

/// The keys the palette's search field leaves to it.
#[derive(Clone, Copy)]
enum Key {
    Up,
    Down,
    Choose,
    Close,
}

impl RenderOnce for CommandPalette {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &TOKENS;
        let key = ElementId::NamedChild(Arc::new(self.id.clone()), "palette".into());
        let placeholder = self.placeholder.clone();
        let state: Entity<Open> = window.use_keyed_state(key, cx, move |window, cx| Open {
            query: TextFieldState::new(placeholder, window, cx),
            highlighted: None,
            scroll: VirtualScroll::new(),
        });
        let (query, highlighted, scroll) = {
            let open = state.read(cx);
            (
                open.query.clone(),
                open.highlighted.clone(),
                open.scroll.clone(),
            )
        };
        let commands = Rc::new(self.commands);
        let enabled: Rc<[bool]> = commands.iter().map(|c| !c.disabled).collect();
        let at = highlighted
            .as_ref()
            .and_then(|id| commands.iter().position(|c| &c.id == id && !c.disabled))
            .or_else(|| next_command(&enabled, None, true));

        let choose = self.on_choose.clone();
        let close = self
            .on_close
            .clone()
            .unwrap_or_else(|| Rc::new(|_, _, _| {}));
        let keyed = {
            let (state, commands, scroll) = (state.clone(), commands.clone(), scroll.clone());
            let close = close.clone();
            move |key: Key, window: &mut Window, cx: &mut App| match key {
                Key::Up | Key::Down => {
                    let next = next_command(&enabled, at, matches!(key, Key::Down));
                    if let Some(next) = next {
                        state.update(cx, |open, cx| {
                            open.highlighted = Some(commands[next].id.clone());
                            cx.notify();
                        });
                        scroll.scroll_to_item(row_index(&commands, next));
                        window.refresh();
                    }
                }
                Key::Choose => {
                    if let (Some(at), Some(choose)) = (at, &choose) {
                        choose(&commands[at].id, window, cx);
                    }
                }
                Key::Close => close(&DismissEvent, window, cx),
            }
        };
        let on_query = self.on_query.clone();
        let reset = state.clone();
        let search = div()
            .mb(px(12.0))
            .capture_key_down(move |event: &KeyDownEvent, window, cx| {
                let key = match event.keystroke.key.as_str() {
                    "up" => Key::Up,
                    "down" => Key::Down,
                    "enter" => Key::Choose,
                    // Before the search field would clear itself.
                    "escape" => Key::Close,
                    _ => return,
                };
                keyed(key, window, cx);
                cx.stop_propagation();
            })
            .child(
                SearchField::new("palette-search", &query, "commands").on_change(
                    move |text, window, cx| {
                        reset.update(cx, |open, _| open.highlighted = None);
                        if let Some(handler) = &on_query {
                            handler(text, window, cx);
                        }
                    },
                ),
            );

        // Every node is a command, so the results draw only the lines in
        // view.
        let lines: Rc<[Entry]> = entries(&commands).into();
        let list = if lines.is_empty() {
            let (title, body) = self.empty.clone();
            let empty = EmptyState::new(Icon::Search, title);
            match body {
                Some(body) => empty.body(body).into_any_element(),
                None => empty.into_any_element(),
            }
        } else {
            let total: Pixels = lines.iter().map(|line| line.height(&commands)).sum();
            let (sized, drawn) = (commands.clone(), commands);
            let heights = lines.clone();
            let on_choose = self.on_choose.clone();
            VirtualList::new(
                "palette-results",
                lines.len(),
                move |line, _, _| match lines[line] {
                    Entry::Heading(index) => div()
                        .size_full()
                        .flex()
                        .items_end()
                        .px(px(10.0))
                        .pb(px(4.0))
                        .child(Label::heading(
                            drawn[index].group.clone().unwrap_or_default(),
                        ))
                        .into_any_element(),
                    Entry::Command(index) => {
                        row(&drawn[index], at == Some(index), &state, on_choose.as_ref())
                    }
                },
            )
            .heights(move |line| heights[line].height(&sized))
            .scroll(&scroll)
            .h(total.min(RESULTS_HEIGHT))
            .into_any_element()
        };
        let hint = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .mt(px(8.0))
            .pt(px(12.0))
            .border_t_1()
            .border_color(t.border)
            .text_size(t.font_size_small)
            .text_color(t.text_dim)
            .child(Keycap::new("↑"))
            .child(Keycap::new("↓"))
            .child("navigate")
            .child(Keycap::new("↵"))
            .child("choose")
            .child(Keycap::new("esc"))
            .child("close");
        Modal::new(self.id, self.title)
            .initial_focus(&query.focus_handle(cx))
            .on_close(move |event, window, cx| close(event, window, cx))
            .child(search)
            .child(list)
            .child(hint)
    }
}

/// Whether command `index` is listed under a heading of its own: it has a
/// group, and the command before it has another or none.
fn starts_group(commands: &[PaletteCommand], index: usize) -> bool {
    commands[index].group.is_some()
        && (index == 0 || commands[index - 1].group != commands[index].group)
}

/// The child index of command `index` in the list, past group headings.
fn row_index(commands: &[PaletteCommand], index: usize) -> usize {
    index + (0..=index).filter(|&at| starts_group(commands, at)).count()
}

/// A command's line in the list.
fn row(
    command: &PaletteCommand,
    active: bool,
    state: &Entity<Open>,
    choose: Option<&ValueHandler<SharedString>>,
) -> AnyElement {
    let t = &TOKENS;
    let mut text = div().flex_1().min_w_0().child(
        div()
            .text_size(t.font_size)
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.text)
            .text_ellipsis()
            .child(command.name.clone()),
    );
    if let Some(detail) = &command.detail {
        text = text.child(
            div()
                .mt(px(2.0))
                .text_size(t.font_size_small)
                .text_color(t.text_dim)
                .text_ellipsis()
                .child(detail.clone()),
        );
    }
    let mut row = div()
        .id(ElementId::Name(format!("command-{}", command.id).into()))
        .flex()
        .items_center()
        .gap(px(12.0))
        .size_full()
        .py(px(8.0))
        .px(px(10.0))
        .rounded(t.radius);
    if let Some(icon) = command.icon {
        let color = if active { t.accent } else { t.text_dim };
        row = row.child(icon.sized(px(18.0)).text_color(color));
    }
    row = row.child(text);
    if let Some(shortcut) = &command.shortcut {
        row = row.child(Keycap::new(shortcut.clone()));
    }
    if command.disabled {
        return row.opacity(DISABLED_OPACITY).into_any_element();
    }
    if active {
        row = row.bg(t.accent_soft);
    }
    let (hovered, id) = (state.clone(), command.id.clone());
    let chosen = command.id.clone();
    let choose = choose.cloned();
    row.cursor_pointer()
        .on_hover(move |hovering, _, cx| {
            if *hovering {
                let id = id.clone();
                hovered.update(cx, |open, cx| {
                    if open.highlighted.as_ref() != Some(&id) {
                        open.highlighted = Some(id);
                        cx.notify();
                    }
                });
            }
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            if let Some(choose) = &choose {
                choose(&chosen, window, cx);
            }
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_pass_over_disabled_commands() {
        let enabled = [false, true, false, true];
        assert_eq!(next_command(&enabled, None, true), Some(1));
        assert_eq!(next_command(&enabled, Some(1), true), Some(3));
        assert_eq!(next_command(&enabled, Some(3), true), Some(3));
        assert_eq!(next_command(&enabled, Some(3), false), Some(1));
        assert_eq!(next_command(&enabled, Some(1), false), Some(1));
        assert_eq!(next_command(&[], None, true), None);
    }

    #[test]
    fn headings_come_before_their_group_in_the_list() {
        let commands = [
            PaletteCommand::new("a", "A").group("Tools"),
            PaletteCommand::new("b", "B").group("Tools"),
            PaletteCommand::new("c", "C").group("Nodes"),
            PaletteCommand::new("d", "D"),
        ];
        assert_eq!(row_index(&commands, 0), 1);
        assert_eq!(row_index(&commands, 1), 2);
        assert_eq!(row_index(&commands, 2), 4);
        assert_eq!(row_index(&commands, 3), 5);
    }
}
