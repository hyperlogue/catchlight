//! Running a job's units: the split's two paid requests, assembling the
//! layer set, then the pictures in parallel. Each response is kept on disk
//! before anything else is done with it.

use std::sync::atomic::{AtomicBool, Ordering};

use catchlight_auto_rig::expressions::{decode, on_white, small_enough};
use catchlight_auto_rig::grid::{Rgb8, Rgba8};
use catchlight_auto_rig::image_edit::{ImageEditor, LayerSplitter};
use catchlight_auto_rig::ops::{par, pil};
use catchlight_auto_rig::{Export, split};
use catchlight_editor_protocol::{ErrorCode, ImageService};

use super::record::{Fingerprint, Layer, MadeFrom, Origin, Record, Response, Set, Track, Version};
use super::{CharacterJobs, JobId, Unit, bad, now};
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

/// Why a unit failed: the editor's code, which tells a refused key, an
/// account out of credit and a busy service apart, and its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitFailure {
    pub code: ErrorCode,
    pub message: String,
}

impl From<&EditorError> for UnitFailure {
    fn from(error: &EditorError) -> Self {
        Self {
            code: error.code(),
            message: error.to_string(),
        }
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
    events: &'a (dyn Fn(UnitEvent) + Sync),
    cancel: &'a AtomicBool,
}

fn png_layers(layers: &[Rgba8]) -> Result<Vec<Vec<u8>>, EditorError> {
    par::map(layers, pil::encode_png)
        .into_iter()
        .map(|png| png.map_err(|e| refused(&e)))
        .collect()
}

impl Running<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Runs `unit`, telling when it starts and how it ends.
    fn unit<T>(
        &self,
        unit: Unit,
        work: impl FnOnce() -> Result<T, EditorError>,
    ) -> Result<T, UnitFailure> {
        (self.events)(UnitEvent::Started(unit));
        match work() {
            Ok(done) => {
                (self.events)(UnitEvent::Finished(unit));
                Ok(done)
            }
            Err(error) => {
                let failure = UnitFailure::from(&error);
                (self.events)(UnitEvent::Failed(unit, failure.clone()));
                Err(failure)
            }
        }
    }

    /// Keeps a paid response: its content, then the record naming it.
    fn keep(
        &self,
        unit: Unit,
        service: ImageService,
        model: String,
        from: MadeFrom,
        files: &[Vec<u8>],
        then: impl FnOnce(&mut Record, u32),
    ) -> Result<u32, EditorError> {
        let content = files
            .iter()
            .map(|bytes| self.jobs.put(self.id, bytes))
            .collect::<Result<Vec<_>, _>>()?;
        self.jobs.update(self.id, |record| {
            let id = record.take_id();
            record.responses.push(Response {
                id,
                at: now(),
                unit,
                service,
                model,
                from,
                content,
            });
            then(record, id);
            Ok(id)
        })
    }

    fn body(&self, drawing: &Rgb8, from: u32) -> Result<(u32, Vec<Rgba8>), EditorError> {
        let splitter = self.jobs.splitter(self.services)?;
        let layers = split::body(&*splitter.client, drawing).map_err(|e| refused(&e))?;
        let from = MadeFrom::Drawing { drawing: from };
        let pngs = png_layers(&layers)?;
        let id = self.keep(
            Unit::Body,
            ImageService::Gemini,
            splitter.model,
            from,
            &pngs,
            |_, _| {},
        )?;
        Ok((id, layers))
    }

    /// The layer set assembled from `body` and a face response framed on it,
    /// made current: from `kept`, a face response no set was assembled
    /// from, when it assembles, and else from a new face request.
    fn face(
        &self,
        drawing: &Rgb8,
        from: u32,
        body: (u32, &[Rgba8]),
        kept: Option<u32>,
    ) -> Result<(), EditorError> {
        if let Some(face_id) = kept {
            let assembled = self
                .jobs
                .response_layers(self.id, face_id)
                .and_then(|face| self.assemble(drawing, from, body, (face_id, &face)));
            match assembled {
                Ok(()) => return Ok(()),
                Err(error) => tracing::warn!(
                    job = %self.id,
                    "the kept face response did not assemble, so it is asked for again: {error}"
                ),
            }
        }
        let splitter = self.jobs.splitter(self.services)?;
        let face = split::face(&*splitter.client, drawing, body.1).map_err(|e| refused(&e))?;
        let pngs = png_layers(&face)?;
        let made = MadeFrom::Body {
            drawing: from,
            body: body.0,
        };
        let face_id = self.keep(
            Unit::Face,
            ImageService::Gemini,
            splitter.model,
            made,
            &pngs,
            |_, _| {},
        )?;
        self.assemble(drawing, from, body, (face_id, &face))
    }

    /// Assembles the body and face responses into a layer set, kept and
    /// made current.
    fn assemble(
        &self,
        drawing: &Rgb8,
        from: u32,
        (body_id, body): (u32, &[Rgba8]),
        (face_id, face): (u32, &[Rgba8]),
    ) -> Result<(), EditorError> {
        let assembled =
            split::assemble(drawing, body, face, split::ENLARGE).map_err(|e| refused(&e))?;
        let Export::Optimized { info, images } = assembled.export else {
            return Err(bad("the split did not come back as layers"));
        };
        let frame = frame_of(&info)?;
        let info = self.jobs.put(self.id, &info)?;
        let picture = assembled
            .drawing
            .map(|png| self.jobs.put(self.id, &png))
            .transpose()?;
        let mut contents = Vec::new();
        for (tag, png) in images {
            contents.push((tag, self.jobs.put(self.id, &png)?));
        }
        let origin = Origin::Generated {
            responses: vec![body_id, face_id],
        };
        let at = now();
        self.jobs.update(self.id, |record| {
            let version = |record: &mut Record, content: String| {
                let mut track = Track::default();
                track.add(Version {
                    id: record.take_id(),
                    at,
                    content,
                    origin: origin.clone(),
                    xyxy: None,
                });
                track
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

    /// Draws `unit`'s picture from the current layers and keeps it as its
    /// file's current version.
    fn picture(
        &self,
        unit: Unit,
        service: ImageService,
        request: &catchlight_auto_rig::ArtRequest,
        from: &Fingerprint,
    ) -> Result<(), EditorError> {
        let editor = self.services.editor(service)?;
        let png = request.draw(&*editor.client).map_err(|e| refused(&e))?;
        let key = unit.picture_key().ok_or_else(|| bad("not a picture"))?;
        let from = MadeFrom::Layers(from.clone());
        self.keep(
            unit,
            service,
            editor.model,
            from,
            &[png],
            |record, response| {
                let id = record.take_id();
                let content = record.responses.last().map(|r| r.content[0].clone());
                if let (Some(track), Some(content)) = (record.track_mut(key), content) {
                    track.add(Version {
                        id,
                        at: now(),
                        content,
                        origin: Origin::Generated {
                            responses: vec![response],
                        },
                        xyxy: None,
                    });
                }
            },
        )?;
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
    /// The raw layers of the split response `response`.
    fn response_layers(&self, id: &JobId, response: u32) -> Result<Vec<Rgba8>, EditorError> {
        let record = self.read_record(id)?;
        let response = record
            .response(response)
            .ok_or_else(|| bad(format!("no response {response}")))?;
        response
            .content
            .iter()
            .map(|hash| {
                let png = self.content(id, hash)?;
                decode(&png, "split layer", small_enough, pil::decode_rgba).map_err(|e| refused(&e))
            })
            .collect()
    }

    fn splitter(
        &self,
        services: &dyn ImageServices,
    ) -> Result<Hired<dyn LayerSplitter + Send + Sync>, EditorError> {
        services.splitter()
    }

    /// Runs `asked` and the units they bring (see
    /// [`CharacterJob::closure`](super::CharacterJob::closure)): the body,
    /// then the face and its layer set, then the pictures in parallel, each
    /// with the service it is asked with; the split always asks Gemini.
    /// `events` hears each unit start and end; `cancel` stops the run
    /// before its next request. Refused before anything is paid for when a
    /// unit cannot run.
    pub fn run(
        &self,
        id: &JobId,
        asked: &[(Unit, ImageService)],
        services: &dyn ImageServices,
        events: &(dyn Fn(UnitEvent) + Sync),
        cancel: &AtomicBool,
    ) -> Result<RunOutcome, EditorError> {
        let job = self.open(id)?;
        let units: Vec<Unit> = asked.iter().map(|(unit, _)| *unit).collect();
        let units = job.closure(&units);
        for &unit in &units {
            job.record.availability(unit).map_err(bad)?;
        }
        let running = Running {
            jobs: self,
            id,
            services,
            events,
            cancel,
        };
        let mut ends: Vec<(Unit, UnitEnd)> = Vec::new();
        let stop_rest = |ends: &mut Vec<(Unit, UnitEnd)>, end: UnitEnd| {
            for &unit in &units {
                if ends.iter().all(|(u, _)| *u != unit) {
                    ends.push((unit, end.clone()));
                }
            }
        };
        let finish = |ends: Vec<(Unit, UnitEnd)>| {
            let mut units = ends;
            units.sort_by_key(|(unit, _)| *unit);
            Ok(RunOutcome { units })
        };

        if units.contains(&Unit::Face) {
            let record = &job.record;
            let from = record
                .drawing
                .current
                .ok_or_else(|| bad("There is no drawing to split yet."))?;
            let drawing = self.file_bytes(id, super::DRAWING, Some(from))?;
            let drawing =
                decode(&drawing, "drawing", small_enough, on_white).map_err(|e| refused(&e))?;
            let body = if units.contains(&Unit::Body) {
                if running.cancelled() {
                    stop_rest(&mut ends, UnitEnd::Stopped);
                    return finish(ends);
                }
                match running.unit(Unit::Body, || running.body(&drawing, from)) {
                    Ok(body) => {
                        ends.push((Unit::Body, UnitEnd::Done));
                        body
                    }
                    Err(failure) => {
                        ends.push((Unit::Body, UnitEnd::Failed(failure)));
                        stop_rest(&mut ends, UnitEnd::Skipped);
                        return finish(ends);
                    }
                }
            } else {
                let body = record
                    .usable_body()
                    .ok_or_else(|| bad("no body response"))?;
                (body.id, self.response_layers(id, body.id)?)
            };
            let kept = if units.contains(&Unit::Body) {
                None
            } else {
                record.face_to_assemble().map(|face| face.id)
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

        let pictures: Vec<(Unit, ImageService)> = units
            .iter()
            .filter(|unit| unit.picture().is_some())
            .map(|&unit| {
                let service = asked.iter().find(|(u, _)| *u == unit).map(|(_, s)| *s);
                (unit, service.unwrap_or_default())
            })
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
                            Some(Err(error)) => Err(bad(error.to_string())),
                            None => Err(bad("that picture cannot be drawn")),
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
