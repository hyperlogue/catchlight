//! A character job's record as its model's files keep it, and what is
//! derived from it: each file's state, what is outdated, which units can
//! run.

use std::collections::{BTreeMap, BTreeSet};

use catchlight_auto_rig::Override;
use catchlight_auto_rig::image_edit::Reading;
use catchlight_editor_protocol::{ImageService, ReviewAuthor, RigOptions};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::{CLOSED_EYES, DRAWING, HEAD, LAYER_INFO, LAYERS, MOUTH_SHEET, Unit};

/// Raised whenever a record changes in a way an older editor would misread.
pub const FORMAT: u32 = 6;
/// The oldest format this editor still reads. Format 3 knows no layer
/// folders, which 4 adds as [`Set::stack`], and up to 5 a record may hold a
/// head graph, see [`drop_head_graph`].
pub const OLDEST: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub format: u32,
    /// Raised by every change, so a snapshot can tell it is stale.
    pub revision: u64,
    /// Milliseconds since the Unix epoch, as every time in a record.
    pub created: u64,
    pub changed: u64,
    /// The next id of a version, a layer set or a response.
    pub next: u32,
    pub drawing: Track,
    pub head: Track,
    pub mouth_sheet: Track,
    pub closed_eyes: Track,
    /// Every paid response, oldest first.
    pub responses: Vec<Response>,
    pub sets: Vec<Set>,
    pub current_set: Option<u32>,
    pub rig: RigSettings,
    /// What the model was last rigged from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rigged: Option<Rigging>,
    /// Prompts the person wrote in place of a unit's default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prompts: BTreeMap<Unit, String>,
    /// The service chosen to draw each picture, in place of the default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub services: BTreeMap<Unit, ImageService>,
    /// The units a run of the whole job asks for; every unit when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<BTreeSet<Unit>>,
    /// Who set each setting that is not the default, by its name as
    /// [`catchlight_editor_protocol::JobSettingBy`] gives it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set_by: BTreeMap<String, ReviewAuthor>,
}

/// A file's versions and which one is current.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Track {
    pub versions: Vec<Version>,
    pub current: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Version {
    pub id: u32,
    pub at: u64,
    /// The content file's hash.
    pub content: String,
    pub origin: Origin,
    /// A layer's box on the canvas as left, top, right, bottom, when it is
    /// not the one the set's info gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xyxy: Option<[i64; 4]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Given {
        file_name: String,
    },
    /// Made from these paid responses.
    Generated {
        responses: Vec<u32>,
    },
}

/// One paid request's reply, kept as the service sent it: its content
/// files are the reply's images.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub id: u32,
    pub at: u64,
    pub unit: Unit,
    pub service: ImageService,
    pub model: String,
    /// The Catchlight that sent the request.
    pub catchlight: String,
    pub from: MadeFrom,
    pub content: Vec<String>,
    pub reading: Reading,
    /// The reply's whole body, kept when no image could be taken from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Why the reply could not be used, once that was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unusable: Option<String>,
    /// The prompt the request was sent with, when it was not the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MadeFrom {
    /// The body request, from this drawing version.
    Drawing { drawing: u32 },
    /// The face request, framed on this body response.
    Body { drawing: u32, body: u32 },
    /// A picture, drawn from these layers.
    Layers(Fingerprint),
}

/// Which layers a picture was drawn from: a set and the version of each of
/// its files.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fingerprint {
    pub set: u32,
    pub info: u32,
    pub layers: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Set {
    pub id: u32,
    pub at: u64,
    pub origin: Origin,
    /// The drawing version the set was made from.
    pub drawing: Option<u32>,
    /// The drawing at the canvas's size, which the rig restores details
    /// from.
    pub picture: Option<String>,
    /// The canvas's height and width.
    pub frame: [usize; 2],
    pub info: Track,
    /// Back to front.
    pub layers: Vec<Layer>,
    /// What a layer folder holds besides its layers, when the set is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<StackFiles>,
}

/// A layer folder's `layers.json` and the files it names that are not a
/// layer's own picture, each by its content file's hash. The layers' names
/// are the set's layers', and their pictures the set's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackFiles {
    pub manifest: String,
    /// Drawn originals, mouth shapes and blinks, by their key in the
    /// manifest.
    pub files: BTreeMap<String, String>,
    /// The pictures the folder carries itself, which no unit draws.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub supplies: BTreeSet<Unit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layer {
    pub tag: String,
    pub track: Track,
    /// A part the split knows that came out empty.
    pub optional: bool,
}

/// What one rig was built from, and the model it made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rigging {
    pub at: u64,
    pub set: Fingerprint,
    pub settings: RigSettings,
    /// The current version of each plain file the rig read, by key.
    pub files: BTreeMap<String, u32>,
    /// The SHA-256 of the model's `.clm` bytes as the rig left it.
    pub model: String,
    /// The SHA-256 of each part's texture as the rig drew it, by node Id:
    /// a part whose texture differs was given one by hand.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub textures: BTreeMap<String, String>,
    /// The model as the rig made it, before anything was carried onto it:
    /// what a later rig holds the model against to tell what was set by
    /// hand since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<Made>,
}

/// A model kept as chunks among the versions', which it mostly shares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    pub sha256: String,
    /// `(sha256, length)` in order.
    pub chunks: Vec<(String, u32)>,
}

/// What the rig is built with, remembered from the last change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RigSettings {
    #[serde(deserialize_with = "kept_options")]
    pub options: RigOptions,
    /// Tuning values that replace the rig's own, by key.
    #[serde(deserialize_with = "kept_tuning")]
    pub tuning: Vec<(String, f64)>,
}

/// Earlier records also hold a switch for a step that is gone.
fn kept_options<'de, D: Deserializer<'de>>(d: D) -> Result<RigOptions, D::Error> {
    #[derive(Deserialize)]
    struct Kept {
        blush: bool,
        hair_shadow: bool,
        clothing_shadows: bool,
    }
    let kept = Kept::deserialize(d)?;
    Ok(RigOptions {
        blush: kept.blush,
        hair_shadow: kept.hair_shadow,
        clothing_shadows: kept.clothing_shadows,
    })
}

/// Earlier records also hold keys that are gone and values out of range now.
fn kept_tuning<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(String, f64)>, D::Error> {
    let mut tuning = Vec::<(String, f64)>::deserialize(d)?;
    tuning.retain(|(key, value)| Override::of(key, *value).is_ok());
    Ok(tuning)
}

/// Takes the picture of the head's poses, which the rig once read, out of an
/// earlier record, with all that was kept about it.
pub fn drop_head_graph(record: &mut Value) {
    const GONE: &str = "head_graph";
    for of in ["/prompts", "/services", "/rigged/files"] {
        if let Some(Value::Object(kept)) = record.pointer_mut(of) {
            kept.remove(GONE);
        }
    }
    if let Some(Value::Array(units)) = record.get_mut("units") {
        units.retain(|unit| unit != GONE);
    }
    if let Some(Value::Array(responses)) = record.get_mut("responses") {
        responses.retain(|response| response["unit"] != GONE);
    }
}

impl Default for RigSettings {
    fn default() -> Self {
        Self {
            options: RigOptions {
                blush: true,
                hair_shadow: true,
                clothing_shadows: true,
            },
            tuning: Vec::new(),
        }
    }
}

impl Track {
    pub fn version(&self, id: u32) -> Option<&Version> {
        self.versions.iter().find(|version| version.id == id)
    }

    pub fn current(&self) -> Option<&Version> {
        self.version(self.current?)
    }

    /// The version holding `content`, made current, or `version` added as
    /// the current one.
    pub fn add(&mut self, version: Version) -> u32 {
        let id = match self.versions.iter().find(|v| v.content == version.content) {
            Some(same) if same.xyxy == version.xyxy => same.id,
            _ => {
                let id = version.id;
                self.versions.push(version);
                id
            }
        };
        self.current = Some(id);
        id
    }

    /// A track of one version.
    #[cfg_attr(target_arch = "wasm32", expect(dead_code, reason = "runs are native"))]
    pub fn of(version: Version) -> Self {
        let mut track = Self::default();
        track.add(version);
        track
    }
}

impl Set {
    pub fn layer(&self, tag: &str) -> Option<&Layer> {
        self.layers.iter().find(|layer| layer.tag == tag)
    }

    pub fn track(&self, key: &str) -> Option<&Track> {
        if key == LAYER_INFO {
            return Some(&self.info);
        }
        Some(&self.layer(key.strip_prefix(LAYERS)?)?.track)
    }

    pub fn track_mut(&mut self, key: &str) -> Option<&mut Track> {
        if key == LAYER_INFO {
            return Some(&mut self.info);
        }
        let tag = key.strip_prefix(LAYERS)?;
        let layer = self.layers.iter_mut().find(|layer| layer.tag == tag)?;
        Some(&mut layer.track)
    }

    /// Whether the set carries `unit`'s picture itself.
    pub fn supplies(&self, unit: Unit) -> bool {
        self.stack
            .as_ref()
            .is_some_and(|stack| stack.supplies.contains(&unit))
    }

    pub fn fingerprint(&self) -> Option<Fingerprint> {
        Some(Fingerprint {
            set: self.id,
            info: self.info.current?,
            layers: self
                .layers
                .iter()
                .filter_map(|layer| Some((layer.tag.clone(), layer.track.current?)))
                .collect(),
        })
    }
}

impl Response {
    pub const fn usable(&self) -> bool {
        self.unusable.is_none()
    }
}

impl Record {
    pub fn new(now: u64) -> Self {
        Self {
            format: FORMAT,
            revision: 0,
            created: now,
            changed: now,
            next: 1,
            drawing: Track::default(),
            head: Track::default(),
            mouth_sheet: Track::default(),
            closed_eyes: Track::default(),
            responses: Vec::new(),
            sets: Vec::new(),
            current_set: None,
            rig: RigSettings::default(),
            rigged: None,
            prompts: BTreeMap::new(),
            services: BTreeMap::new(),
            units: None,
            set_by: BTreeMap::new(),
        }
    }

    /// The hash of every content file the record names.
    pub fn contents(&self) -> Vec<&str> {
        let plain = [
            &self.drawing,
            &self.head,
            &self.mouth_sheet,
            &self.closed_eyes,
        ];
        let sets = self.sets.iter().flat_map(|set| {
            std::iter::once(&set.info).chain(set.layers.iter().map(|layer| &layer.track))
        });
        let versions = plain
            .into_iter()
            .chain(sets)
            .flat_map(|track| &track.versions)
            .map(|version| version.content.as_str());
        let pictures = self.sets.iter().filter_map(|set| set.picture.as_deref());
        let stacks = self.sets.iter().filter_map(|set| set.stack.as_ref());
        let stacks = stacks.flat_map(|stack| {
            std::iter::once(stack.manifest.as_str()).chain(stack.files.values().map(String::as_str))
        });
        let responses = self
            .responses
            .iter()
            .flat_map(|response| response.content.iter().map(String::as_str));
        versions
            .chain(pictures)
            .chain(stacks)
            .chain(responses)
            .collect()
    }

    /// The prompt `unit` is sent with: the person's, or the default.
    pub fn prompt(&self, unit: Unit) -> &str {
        self.prompts
            .get(&unit)
            .map_or_else(|| unit.default_prompt(), String::as_str)
    }

    pub const fn take_id(&mut self) -> u32 {
        let id = self.next;
        self.next += 1;
        id
    }

    /// The track of a plain file, or of a file in the current set.
    pub fn track(&self, key: &str) -> Option<&Track> {
        Some(match key {
            DRAWING => &self.drawing,
            HEAD => &self.head,
            MOUTH_SHEET => &self.mouth_sheet,
            CLOSED_EYES => &self.closed_eyes,
            _ => return self.current_set()?.track(key),
        })
    }

    pub fn track_mut(&mut self, key: &str) -> Option<&mut Track> {
        Some(match key {
            DRAWING => &mut self.drawing,
            HEAD => &mut self.head,
            MOUTH_SHEET => &mut self.mouth_sheet,
            CLOSED_EYES => &mut self.closed_eyes,
            _ => {
                let current = self.current_set?;
                let set = self.sets.iter_mut().find(|set| set.id == current)?;
                return set.track_mut(key);
            }
        })
    }

    pub fn set(&self, id: u32) -> Option<&Set> {
        self.sets.iter().find(|set| set.id == id)
    }

    pub fn current_set(&self) -> Option<&Set> {
        self.set(self.current_set?)
    }

    pub fn response(&self, id: u32) -> Option<&Response> {
        self.responses.iter().find(|response| response.id == id)
    }

    #[cfg_attr(target_arch = "wasm32", expect(dead_code, reason = "runs are native"))]
    pub fn response_mut(&mut self, id: u32) -> Option<&mut Response> {
        self.responses.iter_mut().find(|response| response.id == id)
    }

    /// The latest usable body response for the current drawing, which a
    /// face request may be framed on.
    pub fn usable_body(&self) -> Option<&Response> {
        let drawing = self.drawing.current?;
        self.responses
            .iter()
            .rev()
            .find(|r| r.unit == Unit::Body && r.usable() && r.from == MadeFrom::Drawing { drawing })
    }

    /// The latest usable face response framed on the usable body, when no
    /// layer set was assembled from it: assembling it costs nothing.
    pub fn face_to_assemble(&self) -> Option<&Response> {
        let body = self.usable_body()?;
        let face = self.responses.iter().rev().find(|r| {
            r.unit == Unit::Face
                && r.usable()
                && matches!(r.from, MadeFrom::Body { body: b, .. } if b == body.id)
        })?;
        let assembled = self.sets.iter().any(|set| {
            matches!(&set.origin, Origin::Generated { responses } if responses.contains(&face.id))
        });
        (!assembled).then_some(face)
    }

    /// Made from a drawing version that is no longer current.
    pub fn set_outdated(&self, set: &Set) -> bool {
        set.drawing
            .is_some_and(|drawing| self.drawing.current != Some(drawing))
    }

    /// Drawn from layers that are no longer the current ones, or from a
    /// set made from a drawing that is no longer current.
    pub fn picture_outdated(&self, version: &Version) -> bool {
        let Origin::Generated { responses } = &version.origin else {
            return false;
        };
        let current = self.current_set().and_then(Set::fingerprint);
        responses.iter().any(|&id| match self.response(id) {
            Some(Response {
                from: MadeFrom::Layers(from),
                ..
            }) => {
                current.as_ref() != Some(from)
                    || self.set(from.set).is_some_and(|set| self.set_outdated(set))
            }
            _ => false,
        })
    }

    /// The current version of each plain file but the drawing, which the
    /// rig reads.
    pub fn rig_files(&self) -> BTreeMap<String, u32> {
        [
            (HEAD, &self.head),
            (MOUTH_SHEET, &self.mouth_sheet),
            (CLOSED_EYES, &self.closed_eyes),
        ]
        .into_iter()
        .filter_map(|(key, track)| Some((key.to_owned(), track.current?)))
        .collect()
    }

    /// The model was rigged from what is no longer current: other layers,
    /// layers of an older drawing, other pictures or other settings.
    pub fn model_outdated(&self) -> bool {
        let Some(rigged) = &self.rigged else {
            return false;
        };
        let set = self.current_set();
        rigged.settings != self.rig
            || set.and_then(Set::fingerprint).as_ref() != Some(&rigged.set)
            || set.is_some_and(|set| self.set_outdated(set))
            || self.rig_files() != rigged.files
            || [MOUTH_SHEET, CLOSED_EYES].into_iter().any(|key| {
                self.track(key)
                    .and_then(Track::current)
                    .is_some_and(|version| self.picture_outdated(version))
            })
    }

    /// Whether `unit` can run now, with the units it brings into a run;
    /// why not when it cannot.
    pub fn availability(&self, unit: Unit) -> Result<(), String> {
        match unit {
            Unit::Body if self.drawing.current.is_none() => {
                Err("There is no drawing to split yet.".to_owned())
            }
            Unit::Body => Ok(()),
            Unit::Face if self.usable_body().is_some() => Ok(()),
            Unit::Face => self.availability(Unit::Body),
            Unit::MouthSheet if self.current_set().is_some_and(|set| set.supplies(unit)) => {
                Err("The layers carry their own mouth shapes.".to_owned())
            }
            Unit::ClosedEyes if self.current_set().is_some_and(|set| set.supplies(unit)) => {
                Err("The layers carry their own closed eyes.".to_owned())
            }
            _ if self.current_set.is_some() => Ok(()),
            _ => self.availability(Unit::Face),
        }
    }

    /// `units` with every unit they bring into a run, in run order.
    pub fn closure(&self, units: &[Unit]) -> Vec<Unit> {
        let has = |unit| units.contains(&unit);
        let pictures = units.iter().any(|unit| unit.picture().is_some());
        let face = has(Unit::Face) || has(Unit::Body) || (pictures && self.current_set.is_none());
        let body = has(Unit::Body) || (face && self.usable_body().is_none());
        Unit::ALL
            .into_iter()
            .filter(|&unit| match unit {
                Unit::Body => body,
                Unit::Face => face,
                unit => has(unit),
            })
            .collect()
    }
}
