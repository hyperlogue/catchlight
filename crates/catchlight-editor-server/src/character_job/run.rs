//! Running a job's units: the split's two paid requests, assembling the
//! layer set, then the pictures in parallel. Each reply is kept on disk as
//! the service sent it before anything is done with it; a reply that then
//! cannot be used stays kept, marked with why.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use catchlight_auto_rig::expressions::{decode, on_white, read_drawn, small_enough};
use catchlight_auto_rig::grid::{Rgb8, Rgba8};
use catchlight_auto_rig::image_edit::{ImageEditor, LayerSplitter, Reply, Unread};
use catchlight_auto_rig::{Export, split};
use catchlight_editor_protocol::{ErrorCode, ImageService};

use super::record::{Fingerprint, Layer, MadeFrom, Origin, Record, Response, Set, Track, Version};
use super::{CharacterJob, CharacterJobs, JobId, Unit, bad, now};
use crate::see_through::refused;
use crate::{EditorError, ImageModel};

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

impl ImageServices for ImageModel {
    fn splitter(&self) -> Result<Hired<dyn LayerSplitter + Send + Sync>, EditorError> {
        Ok(Hired {
            model: self.status_of(ImageService::Gemini)?.model,
            client: self.splitter(None).map_err(|e| refused(&e))?,
        })
    }

    fn editor(
        &self,
        service: ImageService,
    ) -> Result<Hired<dyn ImageEditor + Send + Sync>, EditorError> {
        Ok(Hired {
            model: self.status_of(service)?.model,
            client: self.editor(service, None).map_err(|e| refused(&e))?,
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

struct Running<'a> {
    jobs: &'a CharacterJobs,
    id: &'a JobId,
    services: &'a dyn ImageServices,
    /// The job's own prompts as the run started.
    prompts: &'a BTreeMap<Unit, String>,
    events: &'a (dyn Fn(UnitEvent) + Sync),
    cancel: &'a AtomicBool,
}

type Step<T> = Result<T, UnitFailure>;

impl Running<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn prompt(&self, unit: Unit) -> &str {
        self.prompts
            .get(&unit)
            .map_or_else(|| unit.default_prompt(), String::as_str)
    }

    /// Runs `unit`, telling when it starts and how it ends.
    fn unit<T>(&self, unit: Unit, work: impl FnOnce() -> Step<T>) -> Step<T> {
        (self.events)(UnitEvent::Started(unit));
        let done = work();
        match &done {
            Ok(_) => (self.events)(UnitEvent::Finished(unit)),
            Err(failure) => (self.events)(UnitEvent::Failed(unit, failure.clone())),
        }
        done
    }

    /// Keeps a paid reply as it came: its images, then the record naming
    /// them.
    fn keep(
        &self,
        unit: Unit,
        service: ImageService,
        model: String,
        from: MadeFrom,
        reply: &Reply,
    ) -> Result<u32, EditorError> {
        self.jobs.update(self.id, |record| {
            let content = reply
                .images
                .iter()
                .map(|bytes| self.jobs.put(self.id, bytes))
                .collect::<Result<Vec<_>, _>>()?;
            let body = reply
                .unread
                .as_ref()
                .map(|unread| self.jobs.put(self.id, &unread.body))
                .transpose()?;
            let id = record.take_id();
            record.responses.push(Response {
                id,
                at: now(),
                unit,
                service,
                model,
                from,
                content,
                reading: reply.reading,
                body,
                unusable: None,
                prompt: self.prompts.get(&unit).cloned(),
            });
            Ok(id)
        })
    }

    /// Marks the kept reply `response` unusable for `why`, and says so.
    fn unusable(&self, response: u32, why: &dyn std::fmt::Display) -> UnitFailure {
        let reason = why.to_string();
        let marked = self.jobs.update(self.id, |record| {
            if let Some(kept) = record.response_mut(response) {
                kept.unusable = Some(reason.clone());
            }
            Ok(())
        });
        if let Err(error) = marked {
            tracing::warn!(job = %self.id, "could not mark reply {response} unusable: {error}");
        }
        UnitFailure {
            code: ErrorCode::BadRequest,
            message: format!("The reply is kept, but it could not be used: {reason}"),
            kept: Some(response),
        }
    }

    /// A paid body request, kept, then read.
    fn body(&self, drawing: &Rgb8, from: u32) -> Step<(u32, Vec<Rgba8>)> {
        let splitter = self.services.splitter()?;
        let reply = split::ask_body(&*splitter.client, drawing, self.prompt(Unit::Body))
            .map_err(|e| refused(&e))?;
        let made = MadeFrom::Drawing { drawing: from };
        let id = self.keep(
            Unit::Body,
            ImageService::Gemini,
            splitter.model,
            made,
            &reply,
        )?;
        match split::read_body(&reply) {
            Ok(layers) => Ok((id, layers)),
            Err(error) => Err(self.unusable(id, &error)),
        }
    }

    /// The kept reply `response`, read by `read`; marked unusable when it
    /// cannot be.
    fn kept<T>(
        &self,
        response: u32,
        read: impl FnOnce(&Reply) -> catchlight_auto_rig::Result<T>,
    ) -> Step<T> {
        let reply = self.jobs.reply(self.id, response)?;
        read(&reply).map_err(|error| self.unusable(response, &error))
    }

    /// The layer set made from `body` and a face reply framed on it: the
    /// kept `face` for free, else a new paid face request.
    fn face(
        &self,
        drawing: &Rgb8,
        from: u32,
        body: (u32, &[Rgba8]),
        face: Option<u32>,
    ) -> Step<()> {
        let (face_id, layers) = match face {
            Some(face_id) => (face_id, self.kept(face_id, split::read_face)?),
            None => {
                let splitter = self.services.splitter()?;
                let prompt = self.prompt(Unit::Face);
                let reply = split::ask_face(&*splitter.client, drawing, body.1, prompt)
                    .map_err(|e| refused(&e))?;
                let made = MadeFrom::Body {
                    drawing: from,
                    body: body.0,
                };
                let face_id = self.keep(
                    Unit::Face,
                    ImageService::Gemini,
                    splitter.model,
                    made,
                    &reply,
                )?;
                match split::read_face(&reply) {
                    Ok(layers) => (face_id, layers),
                    Err(error) => return Err(self.unusable(face_id, &error)),
                }
            }
        };
        let assembled = split::assemble(drawing, body.1, &layers, split::ENLARGE);
        let assembled = assembled.map_err(|error| self.unusable(face_id, &error))?;
        Ok(self.assemble(assembled, from, body.0, face_id)?)
    }

    /// Keeps an assembled split as a layer set, made current.
    fn assemble(
        &self,
        assembled: catchlight_auto_rig::SeeThrough,
        from: u32,
        body_id: u32,
        face_id: u32,
    ) -> Result<(), EditorError> {
        let Export::Optimized { info, images } = assembled.export else {
            return Err(bad("the split did not come back as layers"));
        };
        let frame = frame_of(&info)?;
        let origin = Origin::Generated {
            responses: vec![body_id, face_id],
        };
        let at = now();
        self.jobs.update(self.id, |record| {
            let info = self.jobs.put(self.id, &info)?;
            let picture = assembled
                .drawing
                .as_deref()
                .map(|png| self.jobs.put(self.id, png))
                .transpose()?;
            let mut contents = Vec::new();
            for (tag, png) in &images {
                contents.push((tag.clone(), self.jobs.put(self.id, png)?));
            }
            let version = |record: &mut Record, content: String| {
                Track::of(Version {
                    id: record.take_id(),
                    at,
                    content,
                    origin: origin.clone(),
                    xyxy: None,
                })
            };
            let info = version(record, info);
            let mut layers = Vec::new();
            for (tag, _) in split::parts() {
                let content = contents.iter().position(|(t, _)| *t == tag);
                let track = match content {
                    Some(at) => version(record, contents.remove(at).1),
                    None => Track::default(),
                };
                let optional = track.current.is_none();
                layers.push(Layer {
                    tag,
                    track,
                    optional,
                });
            }
            let set = record.take_id();
            record.sets.push(Set {
                id: set,
                at,
                origin,
                drawing: Some(from),
                picture,
                frame,
                info,
                layers,
            });
            record.current_set = Some(set);
            Ok(())
        })
    }

    /// Draws `unit`'s picture from the current layers, keeps the reply, and
    /// the picture read from it as its file's current version.
    fn picture(
        &self,
        unit: Unit,
        service: ImageService,
        request: &catchlight_auto_rig::ArtRequest,
        from: &Fingerprint,
    ) -> Step<()> {
        let key = unit.picture_key().ok_or_else(|| bad("not a picture"))?;
        let editor = self.services.editor(service)?;
        let reply = request
            .ask_with(&*editor.client, self.prompt(unit))
            .map_err(|e| refused(&e))?;
        let made = MadeFrom::Layers(from.clone());
        let response = self.keep(unit, service, editor.model, made, &reply)?;
        let png = read_drawn(&reply).map_err(|error| self.unusable(response, &error))?;
        self.jobs.update(self.id, |record| {
            let content = self.jobs.put(self.id, &png)?;
            let id = record.take_id();
            let track = record.track_mut(key).ok_or_else(|| bad("no such file"))?;
            track.add(Version {
                id,
                at: now(),
                content,
                origin: Origin::Generated {
                    responses: vec![response],
                },
                xyxy: None,
            });
            Ok(())
        })?;
        Ok(())
    }
}

/// The canvas's height and width in a split's info.
fn frame_of(info: &[u8]) -> Result<[usize; 2], EditorError> {
    let info: serde_json::Value = serde_json::from_slice(info).map_err(|e| bad(e.to_string()))?;
    let side = |at: usize| {
        info["frame_size"][at]
            .as_u64()
            .and_then(|side| usize::try_from(side).ok())
    };
    match (side(0), side(1)) {
        (Some(h), Some(w)) => Ok([h, w]),
        _ => Err(bad("the split's info has no canvas")),
    }
}

impl CharacterJobs {
    /// The kept reply `response`, as the service sent it: its images can
    /// be saved or looked at even when it could not be used.
    pub fn reply(&self, id: &JobId, response: u32) -> Result<Reply, EditorError> {
        let record = self.read_record(id)?;
        let response = record
            .response(response)
            .ok_or_else(|| bad(format!("no reply {response}")))?;
        let images = response
            .content
            .iter()
            .map(|hash| self.content(id, hash))
            .collect::<Result<_, _>>()?;
        let unread = match &response.body {
            Some(body) => Some(Unread {
                body: self.content(id, body)?,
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

    /// Runs `plan`, as [`CharacterJob::plan`] made it: the body, then the
    /// face and its layer set, then the pictures in parallel. `events`
    /// hears each unit start and end; `cancel` stops the run before its next
    /// request. Refused with [`EditorError::JobChanged`], before anything is
    /// paid for, when the job now plans the run differently.
    pub fn run(
        &self,
        id: &JobId,
        plan: &RunPlan,
        services: &dyn ImageServices,
        events: &(dyn Fn(UnitEvent) + Sync),
        cancel: &AtomicBool,
    ) -> Result<RunOutcome, EditorError> {
        let job = self.open(id)?;
        let asked: Vec<(Unit, ImageService)> =
            plan.units.iter().map(|p| (p.unit, p.service)).collect();
        let fresh = job.plan(&asked).map_err(bad)?;
        if fresh.units != plan.units {
            return Err(EditorError::JobChanged(format!(
                "at revision {} it plans {} paid requests where {} were shown",
                fresh.revision,
                fresh.paid(),
                plan.paid()
            )));
        }
        let has = |unit| plan.units.iter().any(|p| p.unit == unit);
        let running = Running {
            jobs: self,
            id,
            services,
            prompts: &job.record.prompts,
            events,
            cancel,
        };
        let mut ends: Vec<(Unit, UnitEnd)> = Vec::new();
        let stop_rest = |ends: &mut Vec<(Unit, UnitEnd)>, end: UnitEnd| {
            for planned in &plan.units {
                if ends.iter().all(|(u, _)| *u != planned.unit) {
                    ends.push((planned.unit, end.clone()));
                }
            }
        };
        let finish = |ends: Vec<(Unit, UnitEnd)>| {
            let mut units = ends;
            units.sort_by_key(|(unit, _)| *unit);
            Ok(RunOutcome { units })
        };

        if has(Unit::Face) {
            let record = &job.record;
            let from = record
                .drawing
                .current
                .ok_or_else(|| bad("There is no drawing to split yet."))?;
            let drawing = self.file_bytes(id, super::DRAWING, Some(from))?;
            let drawing =
                decode(&drawing, "drawing", small_enough, on_white).map_err(|e| refused(&e))?;
            if running.cancelled() {
                stop_rest(&mut ends, UnitEnd::Stopped);
                return finish(ends);
            }
            let body = if has(Unit::Body) {
                running.unit(Unit::Body, || running.body(&drawing, from))
            } else {
                let body = record.usable_body().ok_or_else(|| bad("no body reply"))?.id;
                running
                    .kept(body, split::read_body)
                    .map(|layers| (body, layers))
            };
            let body = match body {
                Ok(body) => {
                    if has(Unit::Body) {
                        ends.push((Unit::Body, UnitEnd::Done));
                    }
                    body
                }
                Err(failure) => {
                    let unit = if has(Unit::Body) {
                        Unit::Body
                    } else {
                        events(UnitEvent::Failed(Unit::Face, failure.clone()));
                        Unit::Face
                    };
                    ends.push((unit, UnitEnd::Failed(failure)));
                    stop_rest(&mut ends, UnitEnd::Skipped);
                    return finish(ends);
                }
            };
            let free = plan
                .units
                .iter()
                .any(|p| p.unit == Unit::Face && p.cost == Cost::Free);
            let kept = if free {
                record.face_to_assemble().map(|face| face.id)
            } else {
                None
            };
            if running.cancelled() {
                stop_rest(&mut ends, UnitEnd::Stopped);
                return finish(ends);
            }
            let face = running.unit(Unit::Face, || {
                running.face(&drawing, from, (body.0, &body.1), kept)
            });
            match face {
                Ok(()) => ends.push((Unit::Face, UnitEnd::Done)),
                Err(failure) => {
                    ends.push((Unit::Face, UnitEnd::Failed(failure)));
                    stop_rest(&mut ends, UnitEnd::Skipped);
                    return finish(ends);
                }
            }
        }

        let pictures: Vec<(Unit, ImageService)> = plan
            .units
            .iter()
            .filter(|p| p.unit.picture().is_some())
            .map(|p| (p.unit, p.service))
            .collect();
        if pictures.is_empty() {
            return finish(ends);
        }
        if running.cancelled() {
            stop_rest(&mut ends, UnitEnd::Stopped);
            return finish(ends);
        }
        let job = self.open(id)?;
        let prepared = job
            .record
            .current_set()
            .and_then(Set::fingerprint)
            .ok_or_else(|| bad("there are no layers to draw from"))
            .and_then(|from| {
                let source = self.source(id, &job.record)?;
                Ok((from, crate::see_through::art_requests_of(&source)?))
            });
        let (from, requests) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                for (unit, _) in &pictures {
                    let failure = UnitFailure::from(&error);
                    events(UnitEvent::Failed(*unit, failure.clone()));
                    ends.push((*unit, UnitEnd::Failed(failure)));
                }
                return finish(ends);
            }
        };
        let drawn: Vec<(Unit, UnitEnd)> = std::thread::scope(|scope| {
            let handles: Vec<_> = pictures
                .iter()
                .map(|&(unit, service)| {
                    let request = requests
                        .iter()
                        .find(|(kind, _)| unit.picture() == Some(*kind))
                        .map(|(_, request)| request);
                    let (running, from) = (&running, &from);
                    let handle = scope.spawn(move || {
                        running.unit(unit, || match request {
                            Some(Ok(request)) => running.picture(unit, service, request, from),
                            Some(Err(error)) => Err(bad(error.to_string()).into()),
                            None => Err(bad("that picture cannot be drawn").into()),
                        })
                    });
                    (unit, handle)
                })
                .collect();
            handles
                .into_iter()
                .map(|(unit, handle)| {
                    let end = match handle.join() {
                        Ok(Ok(())) => UnitEnd::Done,
                        Ok(Err(failure)) => UnitEnd::Failed(failure),
                        Err(panic) => std::panic::resume_unwind(panic),
                    };
                    (unit, end)
                })
                .collect()
        });
        ends.extend(drawn);
        finish(ends)
    }
}
