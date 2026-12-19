//! The view switch over the viewport. Live, the default, shows the model as
//! the agent edits it. Version holds one saved version still and read-only,
//! so edits landing never move what the person looks at. Compare shows two
//! sides, each a saved version or Live: side by side, as a wipe with a
//! divider, or as a flip between them, with the camera, the pose and a
//! clip's time linked across both.

use std::cell::RefCell;

use catchlight_editor_protocol::{
    Camera, Command, ErrorCode, Reply, ResponseBody, SessionId, VersionInfo,
};
use catchlight_player::LiveInputValues;

use crate::jobs::JobId;
use crate::panels::versions::Viewing;
use crate::replica::Replica;
use crate::scene::{Pane, Panes, PixelRect, TimeLink};
use crate::workbench::{Refusal, Workbench};

/// What the viewport shows for a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewMode {
    /// The live model, moving as the agent edits it.
    Live,
    /// A saved version, held still and read-only.
    Version,
    /// Two sides at once.
    Compare,
}

/// What one side of a compare shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Live,
    Version(u64),
    /// The brief's drawing ([`super::drawing`]).
    Drawing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

/// Logical pixels between side-by-side panes.
pub const GAP: f32 = 2.0;
/// How near the wipe's divider, in logical pixels, a press takes it.
pub const DIVIDER_REACH: f32 = 8.0;

/// One side of a compare as the workbench holds it.
#[derive(Debug)]
pub(crate) struct CompareSide {
    pub side: Side,
    /// A version's read-only session, once open; Live needs none.
    pub opened: Option<Viewing>,
}

impl CompareSide {
    const fn new(side: Side) -> Self {
        Self { side, opened: None }
    }

    const fn ready(&self) -> bool {
        matches!(self.side, Side::Live | Side::Drawing) || self.opened.is_some()
    }
}

/// What a press over a compare holds until its release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pressed {
    Side(Which),
    Divider,
}

#[derive(Debug)]
pub(crate) struct Comparing {
    pub a: CompareSide,
    pub b: CompareSide,
    pub layout: CompareLayout,
    /// The wipe's divider, as a share of the viewport's width from its
    /// left.
    pub wipe: f32,
    /// The side a flip shows.
    pub flip: Which,
    pub camera: bool,
    pub pose: bool,
    pub time: bool,
    /// The side the panels show: the last pressed, or the one a flip
    /// shows.
    pub focus: Which,
    pub pressed: Option<Pressed>,
    pub link: TimeLink,
    /// The camera on show when the compare began, for sides opening later;
    /// `None` when it was fitted, so they fit their pane too.
    pub start_camera: Option<Camera>,
}

impl Comparing {
    pub(crate) const fn side(&self, which: Which) -> &CompareSide {
        match which {
            Which::A => &self.a,
            Which::B => &self.b,
        }
    }

    pub(crate) const fn side_mut(&mut self, which: Which) -> &mut CompareSide {
        match which {
            Which::A => &mut self.a,
            Which::B => &mut self.b,
        }
    }

    const fn linked(&self, link: Link) -> bool {
        match link {
            Link::Camera => self.camera,
            Link::Pose => self.pose,
            Link::Time => self.time,
        }
    }
}

/// The view switch's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    pub(crate) compare: Option<Comparing>,
    pub(crate) drawing: super::drawing::State,
    /// The history is read once per live revision and version.
    edits: RefCell<Option<EditsSince>>,
}

/// Edits since a version, counted at a live revision.
#[derive(Debug, Clone, Copy)]
struct EditsSince {
    rev: u64,
    version: u64,
    edits: Option<usize>,
}

/// The window's viewport as the app last placed it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placed {
    /// Physical pixels.
    pub size: [u32; 2],
    /// Physical pixels per logical pixel.
    pub scale: f32,
}

/// One of the switch's three buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewButton {
    pub mode: ViewMode,
    pub label: &'static str,
    pub title: &'static str,
    pub active: bool,
    pub enabled: bool,
}

/// Live, Version and Compare, above the viewport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewSwitch {
    pub buttons: [ViewButton; 3],
}

/// A side as the compare bar names it, with what it can show instead.
#[derive(Debug, Clone, PartialEq, Eq)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideChoice {
    pub side: Side,
    pub label: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutButton {
    pub layout: CompareLayout,
    pub label: &'static str,
    pub icon: &'static str,
    pub title: &'static str,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkToggle {
    pub link: Link,
    pub label: &'static str,
    pub title: &'static str,
    pub on: bool,
}

/// What a pane says it shows, over its top corner.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneLabel {
    pub which: Which,
    /// "A · v5", or "B · Live · v7 + 2 edits".
    pub text: String,
    /// The pane's edges, in logical pixels from the viewport's left.
    pub left: f32,
    pub right: f32,
    /// At the pane's right edge, as a wipe's B is.
    pub at_right: bool,
}

/// The line between the sides.
#[derive(Debug, Clone, PartialEq)]
pub struct Divider {
    /// Logical pixels from the viewport's left to its middle.
    pub x: f32,
    /// A wipe's moves; the gap between side-by-side panes does not.
    pub draggable: bool,
    pub title: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlipButton {
    /// "Show B".
    pub label: String,
    pub title: &'static str,
    pub shows: Which,
}

/// Everything a compare draws over the viewport.
#[derive(Debug, Clone, PartialEq)]
pub struct CompareView {
    pub layout: CompareLayout,
    pub sides: [SideView; 2],
    pub layouts: [LayoutButton; 3],
    pub links: [LinkToggle; 3],
    pub labels: Vec<PaneLabel>,
    pub divider: Option<Divider>,
    pub flip: Option<FlipButton>,
}

/// Where A and B sit in a viewport of `size` physical pixels: each side's
/// frame and the part of the viewport it draws on.
fn lay_out(
    layout: CompareLayout,
    [width, height]: [u32; 2],
    scale: f32,
    wipe: f32,
    flip: Which,
) -> [(PixelRect, PixelRect); 2] {
    let full = PixelRect::new(0, 0, width, height);
    match layout {
        CompareLayout::SideBySide => {
            let gap = ((GAP * scale).round() as u32).max(1).min(width);
            let half = (width - gap) / 2;
            let a = PixelRect::new(0, 0, half, height);
            let b = PixelRect::new(width - half, 0, half, height);
            [(a, a), (b, b)]
        }
        CompareLayout::Wipe => {
            let x = divider_x(width, wipe);
            [
                (full, PixelRect::new(0, 0, x, height)),
                (full, PixelRect::new(x, 0, width - x, height)),
            ]
        }
        CompareLayout::Flip => {
            let hidden = PixelRect::new(0, 0, 0, 0);
            let shows = |which| if flip == which { full } else { hidden };
            [(full, shows(Which::A)), (full, shows(Which::B))]
        }
    }
}

fn divider_x(width: u32, wipe: f32) -> u32 {
    ((width as f32 * wipe.clamp(0.0, 1.0)).round() as u32).min(width)
}

/// Older first, Live last, so a compare reads from before to after; the
/// drawing is always B.
const fn in_order(one: Side, other: Side) -> (Side, Side) {
    match (one, other) {
        (Side::Drawing, _) => (other, one),
        (_, Side::Drawing) => (one, other),
        (Side::Version(x), Side::Version(y)) if y < x => (other, one),
        (Side::Live, Side::Version(_)) => (other, one),
        _ => (one, other),
    }
}

fn edits_text(count: usize) -> String {
    if count == 1 {
        "1 edit".to_owned()
    } else {
        format!("{count} edits")
    }
}

impl Replica {
    /// The read-only replicas shown for this tab instead of it or beside
    /// it: the held version and a compare's version sides.
    pub(crate) fn version_replicas_mut(&mut self) -> impl Iterator<Item = &mut Self> {
        let held = self
            .panels
            .versions
            .viewing
            .as_mut()
            .map(|viewing| &mut *viewing.replica);
        let sides = self
            .panels
            .view
            .compare
            .as_mut()
            .into_iter()
            .flat_map(|c| [c.a.opened.as_mut(), c.b.opened.as_mut()])
            .flatten()
            .map(|viewing| &mut *viewing.replica);
        let drawing = self.panels.view.drawing.replica.as_deref_mut();
        held.into_iter().chain(sides).chain(drawing)
    }

    /// The camera is the one the last fit chose.
    pub(crate) fn camera_fitted(&self) -> bool {
        self.tools
            .fitting
            .fitted()
            .is_some_and(|fitted| crate::camera::same(fitted, self.camera()))
    }

    /// The live inputs and every posed param, to pose another side alike.
    fn pose_now(&self) -> (LiveInputValues, Vec<(catchlight_core::ParamId, f32)>) {
        let scene = self.scene().lock();
        let view = scene.view();
        let params = view
            .params()
            .into_iter()
            .filter_map(|p| Some((p.id.clone(), view.param_value(&p.id)?)))
            .collect();
        (view.inputs(), params)
    }

    /// Takes another side's pose: its inputs replace these, and its params
    /// pose the ones this model has.
    fn take_pose(
        &mut self,
        (inputs, params): &(LiveInputValues, Vec<(catchlight_core::ParamId, f32)>),
    ) {
        let held = self.inputs();
        for name in held
            .controls
            .keys()
            .filter(|n| !inputs.controls.contains_key(*n))
        {
            self.set_control(name, None);
        }
        for name in held
            .expressions
            .keys()
            .filter(|n| !inputs.expressions.contains_key(*n))
        {
            self.set_expression_weight(name, None);
        }
        for name in held
            .visemes
            .keys()
            .filter(|n| !inputs.visemes.contains_key(*n))
        {
            self.set_viseme_weight(name, None);
        }
        for (name, value) in &inputs.controls {
            self.set_control(name, Some(*value));
        }
        for (name, value) in &inputs.expressions {
            self.set_expression_weight(name, Some(*value));
        }
        for (name, value) in &inputs.visemes {
            self.set_viseme_weight(name, Some(*value));
        }
        for (param, value) in params {
            self.set_param(param, *value);
        }
    }
}

impl Workbench {
    fn view_state(&self, session: SessionId) -> Option<&State> {
        Some(&self.replica(session)?.panels.view)
    }

    pub(crate) fn comparing_state(&self, session: SessionId) -> Option<&Comparing> {
        self.view_state(session)?.compare.as_ref()
    }

    pub(crate) fn comparing_mut(&mut self, session: SessionId) -> Option<&mut Comparing> {
        self.replica_mut(session)?.panels.view.compare.as_mut()
    }

    /// What the viewport shows for the tab.
    #[must_use]
    pub fn view_mode(&self, session: SessionId) -> Option<ViewMode> {
        let replica = self.replica(session)?;
        Some(if replica.panels.view.compare.is_some() {
            ViewMode::Compare
        } else if replica.panels.versions.viewing.is_some() {
            ViewMode::Version
        } else {
            ViewMode::Live
        })
    }

    /// The sides of the tab's compare, A first.
    #[must_use]
    pub fn comparing(&self, session: SessionId) -> Option<(Side, Side)> {
        let compare = self.comparing_state(session)?;
        Some((compare.a.side, compare.b.side))
    }

    /// The replica showing one side of the tab's compare; `None` while its
    /// version is opening.
    #[must_use]
    pub fn side_replica(&self, session: SessionId, which: Which) -> Option<&Replica> {
        let live = self.replica(session)?;
        let side = live.panels.view.compare.as_ref()?.side(which);
        match side.side {
            Side::Live => Some(live),
            Side::Version(_) => side.opened.as_ref().map(Viewing::replica),
            Side::Drawing => live.panels.view.drawing.replica.as_deref(),
        }
    }

    pub(crate) fn side_replica_mut(
        &mut self,
        session: SessionId,
        which: Which,
    ) -> Option<&mut Replica> {
        let live = self.replica_mut(session)?;
        match live.panels.view.compare.as_ref()?.side(which).side {
            Side::Live => return Some(live),
            Side::Drawing => return live.panels.view.drawing.replica.as_deref_mut(),
            Side::Version(_) => {}
        }
        live.panels
            .view
            .compare
            .as_mut()?
            .side_mut(which)
            .opened
            .as_mut()
            .map(|viewing| &mut *viewing.replica)
    }

    /// Live, Version and Compare, for the review room; `None` in manual
    /// mode, which edits the live model, and for a tab that keeps no
    /// versions.
    #[must_use]
    pub fn view_switch(&self, session: SessionId) -> Option<ViewSwitch> {
        if self.room.manual || self.replica(session)?.read_only() {
            return None;
        }
        let mode = self.view_mode(session)?;
        let versions = !self.versions_of(session).versions.is_empty();
        let button = |button, label, title, enabled| ViewButton {
            mode: button,
            label,
            title,
            active: mode == button,
            enabled,
        };
        Some(ViewSwitch {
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
        })
    }

    /// Shows the tab as `mode` says. Version holds the version a compare
    /// shows, else the newest; Compare compares the held version with
    /// Live, else [`Self::compare_default`].
    pub fn set_view_mode(&mut self, session: SessionId, mode: ViewMode) -> Result<(), Refusal> {
        // Live can still be showing while a version opens. Choosing it cancels that hold.
        if mode != ViewMode::Live && self.view_mode(session) == Some(mode) {
            return Ok(());
        }
        match mode {
            ViewMode::Live => self.back_to_current(session),
            ViewMode::Version => {
                let from_compare = self.comparing(session).and_then(|(a, b)| match (a, b) {
                    (Side::Version(v), _) | (_, Side::Version(v)) => Some(v),
                    _ => None,
                });
                let version = from_compare
                    .or_else(|| self.newest_version(session))
                    .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, NO_VERSIONS))?;
                self.hold(session, version).map(drop)
            }
            ViewMode::Compare => {
                let held = self.viewing(session).map(|v| v.version.version);
                let (a, b) = match held {
                    Some(version) => (Side::Version(version), Side::Live),
                    None => self
                        .compare_default(session)
                        .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, NO_VERSIONS))?,
                };
                self.compare(session, a, b, CompareLayout::default())
            }
        }
    }

    /// Holds the view on `version`, still and read-only; the job opening
    /// it, unless a compare already showed it.
    pub fn hold(&mut self, session: SessionId, version: u64) -> Result<Option<JobId>, Refusal> {
        self.open_version(session, version)
    }

    /// The previous round's version against Live, or, when Live has no
    /// edits since the newest version, the two newest versions. `None`
    /// while the model has no version.
    #[must_use]
    pub fn compare_default(&self, session: SessionId) -> Option<(Side, Side)> {
        let rounds = self.round_versions(session);
        let newest = rounds.last()?;
        let unchanged = self.edits_since(session, newest) == Some(0);
        match rounds.iter().rev().nth(1) {
            Some(previous) if unchanged => Some((
                Side::Version(previous.version),
                Side::Version(newest.version),
            )),
            _ => Some((Side::Version(newest.version), Side::Live)),
        }
    }

    fn known_side(&self, session: SessionId, side: Side) -> Result<(), Refusal> {
        if let Side::Version(version) = side
            && !self
                .versions_of(session)
                .versions
                .iter()
                .any(|v| v.version == version)
        {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                format!("Version {version} is not among this model's versions."),
            ));
        }
        Ok(())
    }

    /// Compares `a` with `b`, each a saved version or Live, laid out as
    /// `layout`, with the camera, the pose and clip time linked. A version
    /// already open for the view is kept; the others open on jobs.
    pub fn compare(
        &mut self,
        session: SessionId,
        a: Side,
        b: Side,
        layout: CompareLayout,
    ) -> Result<(), Refusal> {
        if a == b {
            return Err(Refusal::new(ErrorCode::BadRequest, SAME_SIDES));
        }
        if self.room.manual {
            return Err(Refusal::new(ErrorCode::BadRequest, MANUAL_SHOWS_LIVE));
        }
        self.known_side(session, a)?;
        self.known_side(session, b)?;
        if a == Side::Drawing || b == Side::Drawing {
            self.ensure_drawing(session)?;
        }
        let shown = self
            .shown(session)
            .ok_or_else(|| crate::panels::official::no_session(session))?;
        let start_camera = (!shown.camera_fitted()).then(|| shown.camera());
        let was = self.view_mode(session);
        let held = self
            .viewing(session)
            .map(|v| Side::Version(v.version.version));

        let replica = self
            .replica_mut(session)
            .ok_or_else(|| crate::panels::official::no_session(session))?;
        let mut spare: Vec<Viewing> = Vec::new();
        spare.extend(replica.panels.versions.viewing.take());
        let previous = replica.panels.view.compare.take();
        let mut link = TimeLink::default();
        let mut links = (true, true, true);
        if let Some(previous) = previous {
            link = previous.link;
            links = (previous.camera, previous.pose, previous.time);
            spare.extend(previous.a.opened);
            spare.extend(previous.b.opened);
        }
        let mut take = |side: Side| {
            let Side::Version(version) = side else {
                return None;
            };
            let at = spare.iter().position(|v| v.version.version == version)?;
            Some(spare.swap_remove(at))
        };
        let (a_open, b_open) = (take(a), take(b));
        let focus = if (was == Some(ViewMode::Live) && b == Side::Live) || held == Some(b) {
            Which::B
        } else {
            Which::A
        };
        replica.panels.versions.pending_hold = None;
        replica.panels.view.compare = Some(Comparing {
            a: CompareSide {
                side: a,
                opened: a_open,
            },
            b: CompareSide {
                side: b,
                opened: b_open,
            },
            layout,
            wipe: 0.5,
            flip: focus,
            camera: links.0,
            pose: links.1,
            time: links.2,
            focus,
            pressed: None,
            link,
            start_camera,
        });
        replica.changed();
        for viewing in spare {
            self.close_viewer(viewing.session);
        }
        for which in [Which::A, Which::B] {
            self.open_side(session, which)?;
        }
        self.lay_out_view(session);
        Ok(())
    }

    /// Opens the side's version on a job, unless it is Live or open.
    fn open_side(&mut self, session: SessionId, which: Which) -> Result<(), Refusal> {
        let Some(compare) = self.comparing_state(session) else {
            return Ok(());
        };
        let side = compare.side(which);
        if let (Side::Version(version), None) = (side.side, &side.opened) {
            self.open_version_job(session, version)?;
        }
        Ok(())
    }

    /// A side's version opened: it takes the compare's camera and pose.
    pub(crate) fn side_opened(&mut self, session: SessionId, which: Which, viewing: Viewing) {
        let Some(compare) = self.comparing_mut(session) else {
            self.close_viewer(viewing.session);
            return;
        };
        compare.side_mut(which).opened = Some(viewing);
        self.lay_out_view(session);
        let Some(compare) = self.comparing_state(session) else {
            return;
        };
        let (pose, other) = (compare.pose, which.other());
        if pose && compare.side(other).ready() {
            self.link_pose(session, other);
        }
    }

    /// Ends the tab's compare, closing its versions but `keep`, which is
    /// handed back still open.
    pub(crate) fn end_compare(&mut self, session: SessionId, keep: Option<u64>) -> Option<Viewing> {
        let compare = self.replica_mut(session)?.panels.view.compare.take()?;
        let mut kept = None;
        for viewing in [compare.a.opened, compare.b.opened].into_iter().flatten() {
            if kept.is_none() && Some(viewing.version.version) == keep {
                kept = Some(viewing);
            } else {
                self.close_viewer(viewing.session);
            }
        }
        if let Some(replica) = self.replica(session) {
            replica.changed();
        }
        kept
    }

    /// Shows `side` on `which`. The other side's choice swaps the two.
    pub fn set_compare_side(
        &mut self,
        session: SessionId,
        which: Which,
        side: Side,
    ) -> Result<(), Refusal> {
        self.known_side(session, side)?;
        if side == Side::Drawing {
            self.ensure_drawing(session)?;
        }
        let compare = self
            .comparing_mut(session)
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "nothing is being compared"))?;
        if compare.side(which).side == side {
            return Ok(());
        }
        if compare.side(which.other()).side == side {
            std::mem::swap(&mut compare.a, &mut compare.b);
            compare.flip = compare.flip.other();
            compare.focus = compare.focus.other();
            self.lay_out_view(session);
            self.changes.bump();
            return Ok(());
        }
        let was = std::mem::replace(compare.side_mut(which), CompareSide::new(side));
        if let Some(viewing) = was.opened {
            self.close_viewer(viewing.session);
        }
        self.open_side(session, which)?;
        self.lay_out_view(session);
        self.changes.bump();
        if self
            .comparing_state(session)
            .is_some_and(|c| c.pose && c.side(which).ready())
        {
            self.link_pose(session, which.other());
        }
        Ok(())
    }

    pub fn set_compare_layout(
        &mut self,
        session: SessionId,
        layout: CompareLayout,
    ) -> Result<(), Refusal> {
        let compare = self
            .comparing_mut(session)
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "nothing is being compared"))?;
        if compare.layout == layout {
            return Ok(());
        }
        compare.layout = layout;
        if layout == CompareLayout::Flip {
            compare.flip = compare.focus;
        }
        self.lay_out_view(session);
        self.changes.bump();
        Ok(())
    }

    /// Shows the other side of a flip.
    pub fn flip(&mut self, session: SessionId) -> Result<Which, Refusal> {
        let compare = self
            .comparing_mut(session)
            .filter(|c| c.layout == CompareLayout::Flip)
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, NOT_FLIPPING))?;
        compare.flip = compare.flip.other();
        compare.focus = compare.flip;
        let shows = compare.flip;
        self.lay_out_view(session);
        self.changes.bump();
        Ok(shows)
    }

    /// Moves the wipe's divider to `share` of the viewport's width.
    pub fn set_wipe(&mut self, session: SessionId, share: f32) -> Result<(), Refusal> {
        let compare = self
            .comparing_mut(session)
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "nothing is being compared"))?;
        let share = if share.is_finite() {
            share.clamp(0.0, 1.0)
        } else {
            0.5
        };
        if compare.wipe != share {
            compare.wipe = share;
            self.changes.bump();
        }
        Ok(())
    }

    /// Links or unlinks the camera, the pose or clip time. Linking again
    /// gives the other side what the side the panels show has.
    pub fn set_link(&mut self, session: SessionId, link: Link, on: bool) -> Result<(), Refusal> {
        let compare = self
            .comparing_mut(session)
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "nothing is being compared"))?;
        if compare.linked(link) == on {
            return Ok(());
        }
        match link {
            Link::Camera => compare.camera = on,
            Link::Pose => compare.pose = on,
            Link::Time => compare.time = on,
        }
        let focus = compare.focus;
        if on {
            match link {
                Link::Camera => self.link_camera(session, focus),
                Link::Pose => self.link_pose(session, focus),
                Link::Time => {}
            }
        }
        self.changes.bump();
        Ok(())
    }

    /// From the rounds strip: `dragged` dropped on `onto`, compared older
    /// first.
    pub fn compare_from_strip(
        &mut self,
        session: SessionId,
        dragged: Side,
        onto: Side,
    ) -> Result<(), Refusal> {
        let (a, b) = in_order(dragged, onto);
        let layout = self
            .comparing_state(session)
            .map_or_else(CompareLayout::default, |c| c.layout);
        self.compare(session, a, b, layout)
    }

    /// What the held version's "Compare with…" offers: Live and every
    /// other version, newest first.
    #[must_use]
    pub fn compare_choices(&self, session: SessionId) -> Vec<SideChoice> {
        let held = self
            .viewing(session)
            .map(|v| Side::Version(v.version.version));
        self.side_choices(session, None)
            .into_iter()
            .filter(|choice| Some(choice.side) != held)
            .collect()
    }

    /// Compares the held version with `other`, older first.
    pub fn compare_with(&mut self, session: SessionId, other: Side) -> Result<(), Refusal> {
        let held = self
            .viewing(session)
            .map(|v| Side::Version(v.version.version))
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "no version is held"))?;
        self.compare_from_strip(session, held, other)
    }

    fn side_choices(&self, session: SessionId, selected: Option<Side>) -> Vec<SideChoice> {
        let rounds = self.round_versions(session);
        let drawing = self.has_drawing(session).then_some(Side::Drawing);
        std::iter::once(Side::Live)
            .chain(rounds.iter().rev().map(|v| Side::Version(v.version)))
            .chain(drawing)
            .map(|side| SideChoice {
                side,
                label: self.side_label(session, side),
                selected: Some(side) == selected,
            })
            .collect()
    }

    /// "v5", or for Live the newest version and the edits since it:
    /// "Live · v7 + 2 edits".
    #[must_use]
    pub fn side_label(&self, session: SessionId, side: Side) -> String {
        match side {
            Side::Version(version) => format!("v{version}"),
            Side::Drawing => "Drawing".to_owned(),
            Side::Live => {
                let list = self.versions_of(session);
                let Some(newest) = list.versions.last() else {
                    return "Live".to_owned();
                };
                match self.edits_since(session, newest) {
                    Some(0) => format!("Live · v{}", newest.version),
                    Some(count) => format!("Live · v{} + {}", newest.version, edits_text(count)),
                    None => "Live".to_owned(),
                }
            }
        }
    }

    fn side_title(&self, session: SessionId, side: Side) -> String {
        match side {
            Side::Live => "The model as it is now, as your agent edits it".to_owned(),
            Side::Drawing => "The brief’s drawing, as the character should look at rest".to_owned(),
            Side::Version(version) => self
                .versions_of(session)
                .versions
                .iter()
                .find(|v| v.version == version)
                .map_or_else(
                    || format!("v{version}"),
                    crate::panels::versions::version_name,
                ),
        }
    }

    /// Edits the live model has had since `version`, counted along its
    /// history; `None` when the history does not lead back to it, as for
    /// a version saved before the session opened.
    fn edits_since(&self, session: SessionId, version: &VersionInfo) -> Option<usize> {
        let state = self.view_state(session)?;
        let rev = self.replica(session)?.rev();
        if let Some(held) = *state.edits.borrow()
            && (held.rev, held.version) == (rev, version.version)
        {
            return held.edits;
        }
        let reply = self.host().handle(crate::host::by_person(
            0,
            Command::EditHistoryGet {
                session,
                if_rev: None,
            },
        ));
        let edits = match reply {
            Reply::Ok {
                body:
                    ResponseBody::EditHistory {
                        current, entries, ..
                    },
                ..
            } => {
                let mut at = Some(current);
                let mut count = 0;
                loop {
                    let Some(entry) = at.and_then(|r| entries.iter().find(|e| e.revision == r))
                    else {
                        break None;
                    };
                    if entry.revisions.contains(&version.rev) {
                        break Some(count);
                    }
                    count += 1;
                    at = entry.parent;
                }
            }
            _ => None,
        };
        *state.edits.borrow_mut() = Some(EditsSince {
            rev,
            version: version.version,
            edits,
        });
        edits
    }

    /// The compare bar, the pane labels, the divider and the flip button.
    #[must_use]
    pub fn compare_view(&self, session: SessionId) -> Option<CompareView> {
        let compare = self.comparing_state(session)?;
        let (width, scale) = self.placed_logical(session);
        let side_view = |which: Which| {
            let side = compare.side(which);
            SideView {
                which,
                side: side.side,
                label: self.side_label(session, side.side),
                title: self.side_title(session, side.side),
                ready: side.ready(),
                choices: self.side_choices(session, Some(side.side)),
            }
        };
        let sides = [side_view(Which::A), side_view(Which::B)];
        let text = |which: Which| {
            let side = &sides[match which {
                Which::A => 0,
                Which::B => 1,
            }];
            if side.ready {
                format!("{} · {}", which.letter(), side.label)
            } else {
                format!("{} · opening {}…", which.letter(), side.label)
            }
        };
        let rects = self
            .placed_size(session)
            .map(|size| lay_out(compare.layout, size, scale, compare.wipe, compare.flip));
        let edges = |which: Which| {
            let Some(rects) = rects else {
                return (0.0, width);
            };
            let (frame, _) = rects[match which {
                Which::A => 0,
                Which::B => 1,
            }];
            (
                frame.x as f32 / scale,
                (frame.x + frame.width) as f32 / scale,
            )
        };
        let label = |which: Which, at_right: bool| {
            let (left, right) = edges(which);
            PaneLabel {
                which,
                text: text(which),
                left,
                right,
                at_right,
            }
        };
        let labels = match compare.layout {
            CompareLayout::SideBySide => vec![label(Which::A, false), label(Which::B, false)],
            CompareLayout::Wipe => vec![label(Which::A, false), label(Which::B, true)],
            CompareLayout::Flip => vec![label(compare.flip, false)],
        };
        let divider = match compare.layout {
            CompareLayout::SideBySide => Some(Divider {
                x: width / 2.0,
                draggable: false,
                title: "A at the left, B at the right",
            }),
            CompareLayout::Wipe => Some(Divider {
                x: width * compare.wipe,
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
        Some(CompareView {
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
        })
    }

    /// Where the app placed the viewport, in logical width and scale; the
    /// live scene's own size before it says.
    fn placed_logical(&self, session: SessionId) -> (f32, f32) {
        match self.room.placed {
            Some(placed) => (placed.size[0] as f32 / placed.scale, placed.scale),
            None => {
                let scene = self
                    .replica(session)
                    .map(|r| r.scene().lock().logical_size());
                (scene.map_or(0.0, |size| size.x), 1.0)
            }
        }
    }

    fn placed_size(&self, session: SessionId) -> Option<[u32; 2]> {
        match self.room.placed {
            Some(placed) => Some(placed.size),
            None => {
                let size = self.replica(session)?.scene().lock().viewport();
                (size != [0, 0]).then_some(size)
            }
        }
    }

    /// The app placed the viewport: `size` physical pixels at `scale`. The
    /// active tab's sides are told their part of it; telling it again
    /// changes nothing, so the app may call this whenever the workbench
    /// changes.
    pub fn place_viewport(&mut self, size: [u32; 2], scale: f32) {
        let placed = Some(Placed { size, scale });
        if self.room.placed != placed {
            self.room.placed = placed;
            // The panes and the compare chrome follow the new size.
            self.changes.bump();
        }
        if let Some(session) = self.active() {
            self.lay_out_view(session);
        }
    }

    /// Tells each side shown its frame's size, then gives the sides one
    /// camera while it is linked. Changes only what differs.
    pub(crate) fn lay_out_view(&mut self, session: SessionId) {
        let Some(placed) = self.room.placed else {
            return;
        };
        let size = |replica: &Replica, frame: [u32; 2]| {
            let scene = replica.scene().lock();
            scene.viewport() == frame && scene.scale_factor() == placed.scale
        };
        let Some(compare) = self.comparing_state(session) else {
            if let Some(replica) = self.shown_mut(session)
                && !size(replica, placed.size)
            {
                replica.set_scale_factor(placed.scale);
                replica.set_viewport(placed.size);
            }
            return;
        };
        let rects = lay_out(
            compare.layout,
            placed.size,
            placed.scale,
            compare.wipe,
            compare.flip,
        );
        let start = compare.start_camera;
        for (which, (frame, _)) in [Which::A, Which::B].into_iter().zip(rects) {
            let Some(replica) = self.side_replica_mut(session, which) else {
                continue;
            };
            if size(replica, [frame.width, frame.height]) {
                continue;
            }
            let fresh = !replica.tools.fitting.auto_done();
            replica.set_scale_factor(placed.scale);
            replica.set_viewport([frame.width, frame.height]);
            if fresh && let Some(camera) = start {
                replica.put_camera(camera);
            }
        }
        let leader = if self.side_replica(session, Which::A).is_some() {
            Which::A
        } else {
            Which::B
        };
        self.link_camera(session, leader);
    }

    /// Looks through `camera` on the view shown: in a compare, on both
    /// sides while the camera is linked, and on sides still opening.
    pub(crate) fn put_view_camera(&mut self, session: SessionId, camera: Camera) {
        let Some(compare) = self.comparing_mut(session) else {
            if let Some(shown) = self.shown_mut(session) {
                shown.set_camera(camera);
            }
            return;
        };
        compare.start_camera = Some(camera);
        let sides = if compare.camera {
            vec![Which::A, Which::B]
        } else {
            vec![compare.focus]
        };
        for which in sides {
            if let Some(side) = self.side_replica_mut(session, which) {
                side.set_camera(camera);
            }
        }
    }

    /// The other side takes `from`'s camera while the camera is linked.
    pub(crate) fn link_camera(&mut self, session: SessionId, from: Which) {
        if !self.comparing_state(session).is_some_and(|c| c.camera) {
            return;
        }
        let Some(camera) = self.side_replica(session, from).map(Replica::camera) else {
            return;
        };
        if let Some(other) = self.side_replica_mut(session, from.other())
            && !crate::camera::same(other.camera(), camera)
        {
            other.put_camera(camera);
        }
    }

    /// The other side takes `from`'s pose while the pose is linked.
    fn link_pose(&mut self, session: SessionId, from: Which) {
        let drawn = |c: &Comparing| {
            [from, from.other()]
                .iter()
                .any(|&w| c.side(w).side == Side::Drawing)
        };
        if !self
            .comparing_state(session)
            .is_some_and(|c| c.pose && !drawn(c))
        {
            return;
        }
        let Some(pose) = self.side_replica(session, from).map(Replica::pose_now) else {
            return;
        };
        if let Some(other) = self.side_replica_mut(session, from.other()) {
            other.take_pose(&pose);
        }
    }

    /// The sides a change of `link` reaches: both while linked, else the
    /// one the panels show; never the drawing, which only the camera
    /// moves. `None` outside a compare.
    fn linked_sides(&self, session: SessionId, link: Link) -> Option<Vec<Which>> {
        let compare = self.comparing_state(session)?;
        let sides = if compare.linked(link) {
            vec![Which::A, Which::B]
        } else {
            vec![compare.focus]
        };
        Some(
            sides
                .into_iter()
                .filter(|&which| link == Link::Camera || compare.side(which).side != Side::Drawing)
                .collect(),
        )
    }

    /// Poses every side the pose reaches: the shown model, or both sides
    /// of a compare while the pose is linked.
    pub(crate) fn each_posed(&mut self, session: SessionId, mut change: impl FnMut(&mut Replica)) {
        match self.linked_sides(session, Link::Pose) {
            Some(sides) => {
                for which in sides {
                    if let Some(replica) = self.side_replica_mut(session, which) {
                        change(replica);
                    }
                }
            }
            None => {
                if let Some(replica) = self.shown_mut(session) {
                    change(replica);
                }
            }
        }
    }

    /// The time hook: changes every side the viewport shows in one step,
    /// between the same two frames. Outside a compare that is the live or
    /// held model; in one, both sides while clip time is linked. The clip
    /// timeline starts, pauses and seeks through this, so a compare plays
    /// the same moment on both versions.
    pub fn in_step(
        &mut self,
        session: SessionId,
        mut change: impl FnMut(&mut Replica),
    ) -> Result<(), Refusal> {
        let Some(sides) = self.linked_sides(session, Link::Time) else {
            let replica = self
                .shown_mut(session)
                .ok_or_else(|| crate::panels::official::no_session(session))?;
            change(replica);
            return Ok(());
        };
        let link = self
            .comparing_state(session)
            .map_or_else(TimeLink::default, |compare| compare.link.clone());
        let _step = link.hold();
        for which in sides {
            if let Some(replica) = self.side_replica_mut(session, which) {
                change(replica);
            }
        }
        Ok(())
    }

    /// Resets the pose of every side the pose reaches.
    pub fn reset_shown_pose(&mut self, session: SessionId) {
        self.each_posed(session, Replica::reset_pose);
    }

    /// What the viewport draws for the active tab: the model on show, or
    /// a compare's sides once open.
    #[must_use]
    pub fn viewport_panes(&self) -> Panes {
        let Some(session) = self.active() else {
            return Panes::default();
        };
        let size = self.placed_size(session).unwrap_or([0, 0]);
        let full = PixelRect::new(0, 0, size[0], size[1]);
        let Some(compare) = self.comparing_state(session) else {
            return Panes {
                panes: self
                    .shown(session)
                    .map(|replica| Pane {
                        scene: replica.scene().clone(),
                        frame: full,
                        shows: full,
                    })
                    .into_iter()
                    .collect(),
                link: None,
            };
        };
        let scale = self.room.placed.map_or(1.0, |placed| placed.scale);
        let rects = lay_out(compare.layout, size, scale, compare.wipe, compare.flip);
        let panes = [Which::A, Which::B]
            .into_iter()
            .zip(rects)
            .filter_map(|(which, (frame, shows))| {
                Some(Pane {
                    scene: self.side_replica(session, which)?.scene().clone(),
                    frame,
                    shows,
                })
            })
            .collect();
        Panes {
            panes,
            link: Some(compare.link.clone()),
        }
    }

    /// Which side a viewport position falls on, and the position in that
    /// side's frame.
    pub(crate) fn side_at(
        &self,
        session: SessionId,
        position: catchlight_core::Vec2,
    ) -> Option<(Which, catchlight_core::Vec2)> {
        let compare = self.comparing_state(session)?;
        let (width, scale) = self.placed_logical(session);
        Some(match compare.layout {
            CompareLayout::Flip => (compare.flip, position),
            CompareLayout::Wipe => {
                let which = if position.x < width * compare.wipe {
                    Which::A
                } else {
                    Which::B
                };
                (which, position)
            }
            CompareLayout::SideBySide => {
                let size = self.placed_size(session).unwrap_or([0, 0]);
                let [_, (b, _)] = lay_out(compare.layout, size, scale, compare.wipe, compare.flip);
                let b_left = b.x as f32 / scale;
                if position.x * 2.0 < width {
                    (Which::A, position)
                } else {
                    (
                        Which::B,
                        catchlight_core::Vec2::new(position.x - b_left, position.y),
                    )
                }
            }
        })
    }

    /// The viewport position of a position in `which`'s frame.
    pub(crate) fn side_offset(&self, session: SessionId, which: Which) -> f32 {
        let Some(compare) = self.comparing_state(session) else {
            return 0.0;
        };
        if compare.layout != CompareLayout::SideBySide || which == Which::A {
            return 0.0;
        }
        let (_, scale) = self.placed_logical(session);
        let size = self.placed_size(session).unwrap_or([0, 0]);
        let [_, (b, _)] = lay_out(compare.layout, size, scale, compare.wipe, compare.flip);
        b.x as f32 / scale
    }

    /// Whether a viewport position is on a wipe's divider.
    pub(crate) fn on_divider(&self, session: SessionId, x: f32) -> bool {
        let Some(compare) = self.comparing_state(session) else {
            return false;
        };
        let (width, _) = self.placed_logical(session);
        compare.layout == CompareLayout::Wipe && (x - width * compare.wipe).abs() <= DIVIDER_REACH
    }

    /// The wipe's divider follows the pointer.
    pub(crate) fn drag_divider(&mut self, session: SessionId, x: f32) {
        let (width, _) = self.placed_logical(session);
        if width > 0.0 {
            self.set_wipe(session, x / width).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_by_side_splits_the_width_round_a_gap() {
        let [(a, a_shows), (b, b_shows)] =
            lay_out(CompareLayout::SideBySide, [1001, 600], 2.0, 0.5, Which::A);
        assert_eq!((a, b), (a_shows, b_shows));
        assert_eq!(a, PixelRect::new(0, 0, 498, 600));
        assert_eq!(b, PixelRect::new(503, 0, 498, 600));
    }

    #[test]
    fn a_wipe_shows_each_side_on_its_side_of_the_divider() {
        let [(a, a_shows), (b, b_shows)] =
            lay_out(CompareLayout::Wipe, [800, 600], 1.0, 0.25, Which::A);
        assert_eq!(a, PixelRect::new(0, 0, 800, 600));
        assert_eq!(b, a);
        assert_eq!(a_shows, PixelRect::new(0, 0, 200, 600));
        assert_eq!(b_shows, PixelRect::new(200, 0, 600, 600));
    }

    #[test]
    fn a_flip_draws_one_side_and_keeps_the_other_moving() {
        let [(_, a_shows), (b, b_shows)] =
            lay_out(CompareLayout::Flip, [800, 600], 1.0, 0.5, Which::B);
        assert!(a_shows.is_empty());
        assert_eq!(b_shows, b);
    }

    #[test]
    fn strip_compares_read_from_older_to_newer() {
        assert_eq!(
            in_order(Side::Version(5), Side::Version(2)),
            (Side::Version(2), Side::Version(5))
        );
        assert_eq!(
            in_order(Side::Live, Side::Version(2)),
            (Side::Version(2), Side::Live)
        );
        assert_eq!(
            in_order(Side::Version(2), Side::Live),
            (Side::Version(2), Side::Live)
        );
    }
}
