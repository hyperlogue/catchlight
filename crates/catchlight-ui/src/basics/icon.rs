//! The web editor's stroke icons, drawn from the SVG files in `icons/`.

use gpui_kit::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce,
    Rgba, SharedString, StatefulInteractiveElement as _, Styled as _, Svg, Window, div, px, svg,
};

use crate::common::into_element;
use crate::overlays::tooltip;
use crate::theme::TOKENS;

/// One of the web editor's stroke icons, its `IconName`. As an element it
/// is 18 px in the text colour; [`Icon::sized`] picks another size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    Select,
    Hand,
    Plus,
    Close,
    Search,
    Chevron,
    Down,
    Group,
    Part,
    Mesh,
    Composite,
    Response,
    Eye,
    Hidden,
    Undo,
    Redo,
    Save,
    Upload,
    Download,
    Fit,
    Minus,
    More,
    Check,
    Warning,
    Trash,
    Duplicate,
    Settings,
    Play,
    Pause,
    Reset,
    Link,
    Key,
    Code,
    Help,
    Grid,
    Panel,
    Arrow,
    Pen,
    Comment,
    Send,
    Spark,
    History,
    Control,
    Face,
    Film,
    Stop,
    /// Manual mode: a hand moving a mesh point.
    Manual,
}

into_element!(Icon);
into_element!(TippedIcon);

impl Icon {
    /// Every icon, in the web's order.
    pub const ALL: [Self; 47] = [
        Self::Select,
        Self::Hand,
        Self::Plus,
        Self::Close,
        Self::Search,
        Self::Chevron,
        Self::Down,
        Self::Group,
        Self::Part,
        Self::Mesh,
        Self::Composite,
        Self::Response,
        Self::Eye,
        Self::Hidden,
        Self::Undo,
        Self::Redo,
        Self::Save,
        Self::Upload,
        Self::Download,
        Self::Fit,
        Self::Minus,
        Self::More,
        Self::Check,
        Self::Warning,
        Self::Trash,
        Self::Duplicate,
        Self::Settings,
        Self::Play,
        Self::Pause,
        Self::Reset,
        Self::Link,
        Self::Key,
        Self::Code,
        Self::Help,
        Self::Grid,
        Self::Panel,
        Self::Arrow,
        Self::Pen,
        Self::Comment,
        Self::Send,
        Self::Spark,
        Self::History,
        Self::Control,
        Self::Face,
        Self::Film,
        Self::Stop,
        Self::Manual,
    ];

    /// The icon at `size` in the text colour, which `text_color` changes.
    #[must_use]
    pub fn sized(self, size: Pixels) -> Svg {
        svg()
            .data(self.svg())
            .size(size)
            .flex_none()
            .text_color(TOKENS.text)
    }

    /// The icon at `size` with its shapes filled as well as stroked in the
    /// text colour, as the web's `fill: currentColor` on an authored key's
    /// diamond. Open strokes, as a check mark's, fill along their chord.
    #[must_use]
    pub fn filled(self, size: Pixels) -> Svg {
        // The icons stroke `currentColor` and turn fill off on the root;
        // gpui paints an SVG's coverage in the text colour, so any fill
        // colour on the root fills every shape.
        let source =
            String::from_utf8_lossy(self.svg()).replacen(r#"fill="none""#, r##"fill="#000""##, 1);
        svg()
            .data(source.as_bytes())
            .size(size)
            .flex_none()
            .text_color(TOKENS.text)
    }

    /// The icon alone, not a button, showing `text` on hover, as a warning
    /// mark on a row. It is 14 px in the secondary text colour until
    /// [`TippedIcon::size`] and [`TippedIcon::color`] change them.
    pub fn with_tooltip(
        self,
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
    ) -> TippedIcon {
        TippedIcon {
            icon: self,
            id: id.into(),
            text: text.into(),
            size: px(14.0),
            color: TOKENS.text_secondary,
        }
    }

    /// Its name in the web editor.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Select => "select",
            Self::Hand => "hand",
            Self::Plus => "plus",
            Self::Close => "close",
            Self::Search => "search",
            Self::Chevron => "chevron",
            Self::Down => "down",
            Self::Group => "group",
            Self::Part => "part",
            Self::Mesh => "mesh",
            Self::Composite => "composite",
            Self::Response => "response",
            Self::Eye => "eye",
            Self::Hidden => "hidden",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::Save => "save",
            Self::Upload => "upload",
            Self::Download => "download",
            Self::Fit => "fit",
            Self::Minus => "minus",
            Self::More => "more",
            Self::Check => "check",
            Self::Warning => "warning",
            Self::Trash => "trash",
            Self::Duplicate => "duplicate",
            Self::Settings => "settings",
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Reset => "reset",
            Self::Link => "link",
            Self::Key => "key",
            Self::Code => "code",
            Self::Help => "help",
            Self::Grid => "grid",
            Self::Panel => "panel",
            Self::Arrow => "arrow",
            Self::Pen => "pen",
            Self::Comment => "comment",
            Self::Send => "send",
            Self::Spark => "spark",
            Self::History => "history",
            Self::Control => "control",
            Self::Face => "face",
            Self::Film => "film",
            Self::Stop => "stop",
            Self::Manual => "manual",
        }
    }

    const fn svg(self) -> &'static [u8] {
        match self {
            Self::Select => include_bytes!("../../icons/select.svg"),
            Self::Hand => include_bytes!("../../icons/hand.svg"),
            Self::Plus => include_bytes!("../../icons/plus.svg"),
            Self::Close => include_bytes!("../../icons/close.svg"),
            Self::Search => include_bytes!("../../icons/search.svg"),
            Self::Chevron => include_bytes!("../../icons/chevron.svg"),
            Self::Down => include_bytes!("../../icons/down.svg"),
            Self::Group => include_bytes!("../../icons/group.svg"),
            Self::Part => include_bytes!("../../icons/part.svg"),
            Self::Mesh => include_bytes!("../../icons/mesh.svg"),
            Self::Composite => include_bytes!("../../icons/composite.svg"),
            Self::Response => include_bytes!("../../icons/response.svg"),
            Self::Eye => include_bytes!("../../icons/eye.svg"),
            Self::Hidden => include_bytes!("../../icons/hidden.svg"),
            Self::Undo => include_bytes!("../../icons/undo.svg"),
            Self::Redo => include_bytes!("../../icons/redo.svg"),
            Self::Save => include_bytes!("../../icons/save.svg"),
            Self::Upload => include_bytes!("../../icons/upload.svg"),
            Self::Download => include_bytes!("../../icons/download.svg"),
            Self::Fit => include_bytes!("../../icons/fit.svg"),
            Self::Minus => include_bytes!("../../icons/minus.svg"),
            Self::More => include_bytes!("../../icons/more.svg"),
            Self::Check => include_bytes!("../../icons/check.svg"),
            Self::Warning => include_bytes!("../../icons/warning.svg"),
            Self::Trash => include_bytes!("../../icons/trash.svg"),
            Self::Duplicate => include_bytes!("../../icons/duplicate.svg"),
            Self::Settings => include_bytes!("../../icons/settings.svg"),
            Self::Play => include_bytes!("../../icons/play.svg"),
            Self::Pause => include_bytes!("../../icons/pause.svg"),
            Self::Reset => include_bytes!("../../icons/reset.svg"),
            Self::Link => include_bytes!("../../icons/link.svg"),
            Self::Key => include_bytes!("../../icons/key.svg"),
            Self::Code => include_bytes!("../../icons/code.svg"),
            Self::Help => include_bytes!("../../icons/help.svg"),
            Self::Grid => include_bytes!("../../icons/grid.svg"),
            Self::Panel => include_bytes!("../../icons/panel.svg"),
            Self::Arrow => include_bytes!("../../icons/arrow.svg"),
            Self::Pen => include_bytes!("../../icons/pen.svg"),
            Self::Comment => include_bytes!("../../icons/comment.svg"),
            Self::Send => include_bytes!("../../icons/send.svg"),
            Self::Spark => include_bytes!("../../icons/spark.svg"),
            Self::History => include_bytes!("../../icons/history.svg"),
            Self::Control => include_bytes!("../../icons/control.svg"),
            Self::Face => include_bytes!("../../icons/face.svg"),
            Self::Film => include_bytes!("../../icons/film.svg"),
            Self::Stop => include_bytes!("../../icons/stop.svg"),
            Self::Manual => include_bytes!("../../icons/manual.svg"),
        }
    }
}

/// An icon that shows a tooltip, from [`Icon::with_tooltip`].
#[must_use]
#[derive(Debug)]
pub struct TippedIcon {
    icon: Icon,
    id: ElementId,
    text: SharedString,
    size: Pixels,
    color: Rgba,
}

impl TippedIcon {
    pub const fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub const fn color(mut self, color: Rgba) -> Self {
        self.color = color;
        self
    }
}

impl RenderOnce for TippedIcon {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .tooltip(tooltip(self.text))
            .child(self.icon.sized(self.size).text_color(self.color))
    }
}

impl RenderOnce for Icon {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.sized(px(18.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_turns_fill_off_on_its_root() {
        for icon in Icon::ALL {
            let svg = String::from_utf8_lossy(icon.svg()).into_owned();
            let root = svg
                .split_once("<svg")
                .map(|(_, rest)| rest.split_once('>').unwrap_or_default().0);
            assert!(
                root.is_some_and(|root| root.contains(r#"fill="none""#)),
                "{} cannot be filled",
                icon.name()
            );
        }
    }

    #[test]
    fn every_web_icon_has_a_native_copy() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/editor-web/src/lib/controls.tsx"
        );
        let web = std::fs::read_to_string(path).unwrap_or_default();
        let start = web.find("const paths = {").unwrap_or(0);
        let end = web[start..]
            .find("} as const;")
            .map_or(0, |end| start + end);
        let block = &web[start..end];
        let mut names = Vec::new();
        let mut lines = block.lines().skip(1).peekable();
        while let Some(line) = lines.next() {
            let Some((name, rest)) = line.trim().split_once(':') else {
                continue;
            };
            let rest = if rest.trim().is_empty() {
                lines.next().unwrap_or_default().to_owned()
            } else {
                rest.to_owned()
            };
            let d = rest.trim().trim_end_matches(',').trim_matches('"');
            names.push((name.to_owned(), d.to_owned()));
        }
        assert_eq!(names.len(), Icon::ALL.len(), "the web's icon count");
        for (icon, (name, d)) in Icon::ALL.iter().zip(&names) {
            assert_eq!(icon.name(), name);
            let native = String::from_utf8_lossy(icon.svg()).into_owned();
            assert!(
                native.contains(&format!("d=\"{d}\"")),
                "{name}'s path differs"
            );
        }
    }
}
