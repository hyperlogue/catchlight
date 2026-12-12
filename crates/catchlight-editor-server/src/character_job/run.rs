//! What a run of a job's units is: its plan, the paid image models it
//! asks, and how each unit ends.

use catchlight_auto_rig::image_edit::{ImageEditor, LayerSplitter, Reply, Unread};
use catchlight_editor_protocol::{ErrorCode, ImageService, SessionId};

use super::{CharacterJob, CharacterJobs, Unit, bad, content};
use crate::EditorError;

/// A paid image model, and the name of the model it asks, which each
/// response records.
#[derive(Debug)]
pub struct Hired<T: ?Sized> {
    pub model: String,
    pub client: Box<T>,
}

/// The paid image models a run asks. [`ImageModel`] asks the services with
/// the person's keys; tests stand in for it, and nothing else should.
pub trait ImageServices: Send + Sync + std::fmt::Debug {
    /// Gemini's model that splits a drawing into layers.
    fn splitter(&self) -> Result<Hired<dyn LayerSplitter + Send + Sync>, EditorError>;

    /// `service`'s model that draws a picture.
    fn editor(
        &self,
        service: ImageService,
    ) -> Result<Hired<dyn ImageEditor + Send + Sync>, EditorError>;
}

#[cfg(not(target_arch = "wasm32"))]
impl ImageServices for crate::ImageModel {
    fn splitter(&self) -> Result<Hired<dyn LayerSplitter + Send + Sync>, EditorError> {
        Ok(Hired {
            model: self.status_of(ImageService::Gemini)?.model,
            client: self
                .splitter(None)
                .map_err(|e| crate::see_through::refused(&e))?,
        })
    }

    fn editor(
        &self,
        service: ImageService,
    ) -> Result<Hired<dyn ImageEditor + Send + Sync>, EditorError> {
        Ok(Hired {
            model: self.status_of(service)?.model,
            client: self
                .editor(service, None)
                .map_err(|e| crate::see_through::refused(&e))?,
        })
    }
}

/// What a planned unit costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cost {
    /// One paid request.
    Paid,
    /// Assembling a face reply already paid for.
    Free,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlannedUnit {
    pub unit: Unit,
    pub cost: Cost,
    /// The service asked; the split always asks Gemini.
    pub service: ImageService,
}

/// Exactly what a run does, in run order, as a job at one revision plans
/// it. A run refuses a plan its job no longer gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPlan {
    /// The job's revision the plan was made at.
    pub revision: u64,
    pub units: Vec<PlannedUnit>,
}

impl RunPlan {
    /// The paid requests the run makes.
    #[must_use]
    pub fn paid(&self) -> usize {
        self.units.iter().filter(|u| u.cost == Cost::Paid).count()
    }
}

impl CharacterJob {
    /// The run of `asked` and the units it brings, each picture with the
    /// service it is asked with; why not when a unit cannot run.
    pub fn plan(&self, asked: &[(Unit, ImageService)]) -> Result<RunPlan, String> {
        let record = &self.record;
        let wanted: Vec<Unit> = asked.iter().map(|(unit, _)| *unit).collect();
        let units = record.closure(&wanted);
        let mut planned = Vec::with_capacity(units.len());
        for &unit in &units {
            record.availability(unit)?;
            let free = unit == Unit::Face
                && !units.contains(&Unit::Body)
                && record.face_to_assemble().is_some();
            let service = match unit.picture() {
                None => ImageService::Gemini,
                Some(_) => asked
                    .iter()
                    .find(|(u, _)| *u == unit)
                    .map_or_else(ImageService::default, |(_, service)| *service),
            };
            planned.push(PlannedUnit {
                unit,
                cost: if free { Cost::Free } else { Cost::Paid },
                service,
            });
        }
        Ok(RunPlan {
            revision: record.revision,
            units: planned,
        })
    }
}

/// Why a unit failed: the editor's code, which tells a refused key, an
/// account out of credit and a busy service apart, and its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitFailure {
    pub code: ErrorCode,
    pub message: String,
    /// The paid reply that is kept but could not be used.
    pub kept: Option<u32>,
}

impl From<&EditorError> for UnitFailure {
    fn from(error: &EditorError) -> Self {
        Self {
            code: error.code(),
            message: error.to_string(),
            kept: None,
        }
    }
}

impl From<EditorError> for UnitFailure {
    fn from(error: EditorError) -> Self {
        Self::from(&error)
    }
}

/// What a run tells as it goes, from the thread doing the unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitEvent {
    Started(Unit),
    /// Its response is kept, and so is whatever was made from it.
    Finished(Unit),
    Failed(Unit, UnitFailure),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitEnd {
    Done,
    Failed(UnitFailure),
    /// Cancelled before it started.
    Stopped,
    /// Not started, because a unit it needed failed.
    Skipped,
}

/// How each unit of a run ended, in run order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    pub units: Vec<(Unit, UnitEnd)>,
}

impl RunOutcome {
    #[must_use]
    pub fn end(&self, unit: Unit) -> Option<&UnitEnd> {
        self.units
            .iter()
            .find(|(u, _)| *u == unit)
            .map(|(_, end)| end)
    }
}

impl CharacterJobs<'_> {
    /// The kept reply `response`, as the service sent it: its images can
    /// be saved or looked at even when it could not be used.
    pub fn reply(&self, session: SessionId, response: u32) -> Result<Reply, EditorError> {
        let held = self.held(session)?;
        let response = held
            .job
            .record
            .response(response)
            .ok_or_else(|| bad(format!("no reply {response}")))?;
        let images = response
            .content
            .iter()
            .map(|hash| content(&held.files, hash))
            .collect::<Result<_, _>>()?;
        let unread = match &response.body {
            Some(body) => Some(Unread {
                body: content(&held.files, body)?,
                why: response
                    .unusable
                    .clone()
                    .unwrap_or_else(|| "no image could be taken from the reply".to_owned()),
            }),
            None => None,
        };
        Ok(Reply {
            images,
            reading: response.reading,
            unread,
        })
    }
}
