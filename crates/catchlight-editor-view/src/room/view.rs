//! The view switch over the viewport. Live, the default, shows the model as
//! the agent edits it. Version holds one saved version still and read-only,
//! so edits landing never move what the person looks at. Compare shows two
//! sides, each a saved version or Live: side by side, as a wipe with a
//! divider, or as a flip between them, with the camera, the pose and a
//! clip's time linked across both.

use catchlight_editor_protocol::{EditHistoryEntry, VersionInfo};
use serde::{Deserialize, Serialize};

use super::{Facts, version_name};

/// What the viewport shows for a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    /// The live model, moving as the agent edits it.
    Live,
    /// A saved version, held still and read-only.
    Version,
    /// Two sides at once.
    Compare,
}

/// What one side of a compare shows: `"live"`, `{"version": 3}` or
/// `"drawing"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Live,
    Version(u64),
    /// The brief's drawing: a picture laid over the world where the rest
    /// check holds it, one drawing pixel to a world unit and centred on the
    /// origin. Nothing poses it or plays on it.
    Drawing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Which {
    A,
    B,
}

impl Which {
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    #[must_use]
    pub const fn letter(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }
}

/// How a compare lays its two sides out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareLayout {
    /// Two panes, A at the left.
    #[default]
    SideBySide,
    /// One pane, A left of a divider the person drags and B right of it.
    Wipe,
    /// One pane showing A or B, flipped by F or a button.
    Flip,
}

/// What a compare keeps the same on both sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    /// Panning and zooming either side moves both.
    Camera,
    /// The Pose instrument and the live inputs pose both.
    Pose,
    /// A clip played plays on both at the same time.
    Time,
}

pub const NO_VERSIONS: &str = "Save a version to hold it or compare it.";
pub const SAME_SIDES: &str = "Choose two different versions to compare.";
pub const NOT_FLIPPING: &str = "Flip shows one side at a time; choose the Flip layout first.";
pub const MANUAL_SHOWS_LIVE: &str = "Turn off Manual mode to compare versions.";

/// One of the switch's three buttons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ViewButton {
    pub mode: ViewMode,
    pub label: &'static str,
    pub title: &'static str,
    pub active: bool,
    pub enabled: bool,
}

/// Live, Version and Compare, above the viewport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ViewSwitch {
    pub buttons: [ViewButton; 3],
}

/// A side as the compare bar names it, with what it can show instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SideView {
    pub which: Which,
    pub side: Side,
    /// "v5", or "Live · v7 + 2 edits".
    pub label: String,
    pub title: String,
    /// A version still opening shows nothing yet.
    pub ready: bool,
    /// Live, then every version newest first; choosing the other side's
    /// swaps the two.
    pub choices: Vec<SideChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SideChoice {
    pub side: Side,
    pub label: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LayoutButton {
    pub layout: CompareLayout,
    pub label: &'static str,
    pub icon: &'static str,
    pub title: &'static str,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkToggle {
    pub link: Link,
    pub label: &'static str,
    pub title: &'static str,
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FlipButton {
    /// "Show B".
    pub label: String,
    pub title: &'static str,
    pub shows: Which,
}

/// What a pane says it shows, over its top corner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PaneText {
    pub which: Which,
    /// "A · v5", or "B · opening v7…".
    pub text: String,
    /// At the pane's right edge, as a wipe's B is.
    pub at_right: bool,
}

/// The line between the sides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DividerText {
    /// A wipe's moves; the gap between side-by-side panes does not.
    pub draggable: bool,
    pub title: &'static str,
}

/// A compare as the front end keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparing {
    pub a: Side,
    pub b: Side,
    /// Each side's version is open, A's then B's; Live always is.
    pub ready: [bool; 2],
    pub layout: CompareLayout,
    /// The side a flip shows.
    pub flip: Which,
    pub camera: bool,
    pub pose: bool,
    pub time: bool,
}

impl Comparing {
    /// `a` against `b`, laid out as `layout`, with everything linked.
    #[must_use]
    pub const fn new(a: Side, b: Side, layout: CompareLayout) -> Self {
        Self {
            a,
            b,
            ready: [
                matches!(a, Side::Live | Side::Drawing),
                matches!(b, Side::Live | Side::Drawing),
            ],
            layout,
            flip: Which::A,
            camera: true,
            pose: true,
            time: true,
        }
    }

    #[must_use]
    pub const fn side(&self, which: Which) -> Side {
        match which {
            Which::A => self.a,
            Which::B => self.b,
        }
    }

    #[must_use]
    pub const fn linked(&self, link: Link) -> bool {
        match link {
            Link::Camera => self.camera,
            Link::Pose => self.pose,
            Link::Time => self.time,
        }
    }
}

/// Everything a compare names over the viewport, apart from where its
/// panes sit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompareBar {
    pub layout: CompareLayout,
    pub sides: [SideView; 2],
    pub layouts: [LayoutButton; 3],
    pub links: [LinkToggle; 3],
    /// A's then B's for two panes; the one a flip shows.
    pub labels: Vec<PaneText>,
    pub divider: Option<DividerText>,
    pub flip: Option<FlipButton>,
}

/// The switch, showing `mode`; Version and Compare wait for a version.
#[must_use]
pub fn switch(mode: ViewMode, versions: bool) -> ViewSwitch {
    let button = |button, label, title, enabled| ViewButton {
        mode: button,
        label,
        title,
        active: mode == button,
        enabled,
    };
    ViewSwitch {
        buttons: [
            button(
                ViewMode::Live,
                "Live",
                "The model as it is now, moving as your agent edits it",
                true,
            ),
            button(
                ViewMode::Version,
                "Version",
                if versions {
                    "Hold a saved version still, read-only, while edits land"
                } else {
                    NO_VERSIONS
                },
                versions,
            ),
            button(
                ViewMode::Compare,
                "Compare",
                if versions {
                    "Two versions, or one against Live, side by side, as a wipe or a flip"
                } else {
                    NO_VERSIONS
                },
                versions,
            ),
        ],
    }
}

/// Older first, Live last, so a compare reads from before to after; the
/// drawing is always B.
#[must_use]
pub const fn in_order(one: Side, other: Side) -> (Side, Side) {
    match (one, other) {
        (Side::Drawing, _) => (other, one),
        (_, Side::Drawing) => (one, other),
        (Side::Version(x), Side::Version(y)) if y < x => (other, one),
        (Side::Live, Side::Version(_)) => (other, one),
        _ => (one, other),
    }
}

/// The newest round against Live, or, when Live has no edits since it
/// (`unchanged`), the two newest rounds. `None` while the model has no
/// round.
#[must_use]
pub fn compare_default(facts: &Facts<'_>, unchanged: bool) -> Option<(Side, Side)> {
    let rounds = facts.rounds();
    let newest = rounds.last()?;
    match rounds.iter().rev().nth(1) {
        Some(previous) if unchanged => Some((
            Side::Version(previous.version),
            Side::Version(newest.version),
        )),
        _ => Some((Side::Version(newest.version), Side::Live)),
    }
}

/// Edits the live model has had since the model at revision `rev`, counted
/// along its history from `current`; `None` when the history does not lead
/// back to it, as for a version saved before the session opened.
#[must_use]
pub fn edits_since(entries: &[EditHistoryEntry], current: u64, rev: u64) -> Option<usize> {
    let mut at = Some(current);
    let mut count = 0;
    loop {
        let entry = at.and_then(|r| entries.iter().find(|e| e.revision == r))?;
        if entry.revisions.contains(&rev) {
            return Some(count);
        }
        count += 1;
        at = entry.parent;
    }
}

fn edits_text(count: usize) -> String {
    if count == 1 {
        "1 edit".to_owned()
    } else {
        format!("{count} edits")
    }
}

/// "v5", or for Live the newest version and the `edits` since it: "Live ·
/// v7 + 2 edits".
#[must_use]
pub fn side_label(versions: &[VersionInfo], side: Side, edits: Option<usize>) -> String {
    match side {
        Side::Version(version) => format!("v{version}"),
        Side::Drawing => "Drawing".to_owned(),
        Side::Live => {
            let Some(newest) = versions.last() else {
                return "Live".to_owned();
            };
            match edits {
                Some(0) => format!("Live · v{}", newest.version),
                Some(count) => format!("Live · v{} + {}", newest.version, edits_text(count)),
                None => "Live".to_owned(),
            }
        }
    }
}

#[must_use]
pub fn side_title(facts: &Facts<'_>, side: Side) -> String {
    match side {
        Side::Live => "The model as it is now, as your agent edits it".to_owned(),
        Side::Drawing => "The brief’s drawing, as the character should look at rest".to_owned(),
        Side::Version(version) => facts
            .version(version)
            .map_or_else(|| format!("v{version}"), version_name),
    }
}

/// Live, then every round newest first, then the drawing when the
/// character job has one, `selected` marked.
#[must_use]
pub fn side_choices(
    facts: &Facts<'_>,
    selected: Option<Side>,
    edits: Option<usize>,
    drawing: bool,
) -> Vec<SideChoice> {
    std::iter::once(Side::Live)
        .chain(
            facts
                .rounds()
                .into_iter()
                .rev()
                .map(|v| Side::Version(v.version)),
        )
        .chain(drawing.then_some(Side::Drawing))
        .map(|side| SideChoice {
            side,
            label: side_label(facts.versions, side, edits),
            selected: Some(side) == selected,
        })
        .collect()
}

/// The compare bar for `compare`, Live counted `edits` since the newest
/// version, the drawing offered when the character job has one.
#[must_use]
pub fn compare_bar(
    facts: &Facts<'_>,
    compare: &Comparing,
    edits: Option<usize>,
    drawing: bool,
) -> CompareBar {
    let side_view = |which: Which| {
        let side = compare.side(which);
        SideView {
            which,
            side,
            label: side_label(facts.versions, side, edits),
            title: side_title(facts, side),
            ready: compare.ready[match which {
                Which::A => 0,
                Which::B => 1,
            }],
            choices: side_choices(facts, Some(side), edits, drawing),
        }
    };
    let sides = [side_view(Which::A), side_view(Which::B)];
    let text = |which: Which, at_right: bool| {
        let side = &sides[match which {
            Which::A => 0,
            Which::B => 1,
        }];
        PaneText {
            which,
            text: if side.ready {
                format!("{} · {}", which.letter(), side.label)
            } else {
                format!("{} · opening {}…", which.letter(), side.label)
            },
            at_right,
        }
    };
    let labels = match compare.layout {
        CompareLayout::SideBySide => vec![text(Which::A, false), text(Which::B, false)],
        CompareLayout::Wipe => vec![text(Which::A, false), text(Which::B, true)],
        CompareLayout::Flip => vec![text(compare.flip, false)],
    };
    let divider = match compare.layout {
        CompareLayout::SideBySide => Some(DividerText {
            draggable: false,
            title: "A at the left, B at the right",
        }),
        CompareLayout::Wipe => Some(DividerText {
            draggable: true,
            title: "Drag to wipe between A and B",
        }),
        CompareLayout::Flip => None,
    };
    let layout_button = |layout, label, icon, title| LayoutButton {
        layout,
        label,
        icon,
        title,
        active: compare.layout == layout,
    };
    let link = |link, label, title| LinkToggle {
        link,
        label,
        title,
        on: compare.linked(link),
    };
    CompareBar {
        layout: compare.layout,
        layouts: [
            layout_button(
                CompareLayout::SideBySide,
                "Side by side",
                "panel",
                "A and B in two panes",
            ),
            layout_button(
                CompareLayout::Wipe,
                "Wipe",
                "composite",
                "One pane with a divider to drag between A and B",
            ),
            layout_button(
                CompareLayout::Flip,
                "Flip",
                "history",
                "One pane showing A or B; F flips",
            ),
        ],
        links: [
            link(Link::Camera, "Camera", "Pan and zoom move both sides"),
            link(
                Link::Pose,
                "Pose",
                "The Pose instrument and live inputs pose both sides",
            ),
            link(
                Link::Time,
                "Time",
                "A clip plays on both sides at the same time",
            ),
        ],
        flip: (compare.layout == CompareLayout::Flip).then(|| FlipButton {
            label: format!("Show {}", compare.flip.other().letter()),
            title: "Flip between A and B (F)",
            shows: compare.flip,
        }),
        sides,
        labels,
        divider,
    }
}
