//! Rigging See-through layers, and drawing their expression art.

use crate::split::{Export, SeeThrough};
use catchlight_auto_rig::expressions::{decode, on_white, small_enough};
use catchlight_auto_rig::face_landmarks::FaceLandmarker;
use catchlight_auto_rig::{
    ArtRequest, Character, Drawing, ExpressionArt, ExpressionPictures, HeadFit, Options, Override,
    RigError, ServiceFailure,
};
use catchlight_editor_protocol::*;
use catchlight_project::ProjectModel;

use crate::lifecycle::{check_source_attachments, required_attachment};
use crate::{Attachments, EditorError};

pub fn refused(error: &RigError) -> EditorError {
    match error {
        RigError::Service { failure, said } if *failure != ServiceFailure::Other => {
            EditorError::ImageService {
                failure: *failure,
                said: said.clone(),
            }
        }
        error => EditorError::BadRequest(error.to_string()),
    }
}

fn layers(attachments: &mut Attachments) -> Result<SeeThrough, EditorError> {
    let export = match attachments.take("info") {
        Some(info) => Export::Optimized {
            info,
            images: attachments.take_family("texture").into_iter().collect(),
        },
        None => Export::Psd(required_attachment(attachments, "psd")?),
    };
    Ok(SeeThrough {
        export,
        drawing: attachments.take("drawing"),
        head: attachments.take("head"),
    })
}

/// Fits the head to `graph`, fetching the landmarker only for a graph that
/// decodes.
fn fit_head(
    character: &mut Character,
    graph: &[u8],
    landmarker: impl FnOnce() -> Result<FaceLandmarker, RigError>,
) -> Result<HeadFit, RigError> {
    decode(graph, "head graph", small_enough, on_white)?;
    character.fit_head(graph, &landmarker()?)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn user_face_landmarker() -> Result<FaceLandmarker, RigError> {
    crate::face_landmarker(|source| {
        tracing::info!(source, "fetching the face landmark network, 39 MB, once");
    })
}

#[cfg(target_arch = "wasm32")]
pub fn user_face_landmarker() -> Result<FaceLandmarker, RigError> {
    Err(RigError::Expression(
        "a head graph is only read by an editor on a computer".to_owned(),
    ))
}

/// The rigged model, and why a head graph given with the layers went
/// unused: it never fails the rig.
pub fn rig_see_through(
    options: Option<RigOptions>,
    attachments: &mut Attachments,
) -> Result<(ProjectModel, Vec<String>), EditorError> {
    rig_see_through_with(options, attachments, user_face_landmarker)
}

fn rig_see_through_with(
    options: Option<RigOptions>,
    attachments: &mut Attachments,
    landmarker: impl FnOnce() -> Result<FaceLandmarker, RigError>,
) -> Result<(ProjectModel, Vec<String>), EditorError> {
    let source = layers(attachments)?;
    let options = options.map_or_else(Options::default, rig_options);
    let character = source.character(options).map_err(|error| refused(&error))?;
    rig_attachments(character, attachments, landmarker)
}

pub fn rig_layer_stack(
    tune_hair: bool,
    attachments: &mut Attachments,
) -> Result<(ProjectModel, Vec<String>), EditorError> {
    let character = Character::from_layer_stack(
        &required_attachment(attachments, "layers")?,
        &attachments.take_family("texture").into_iter().collect(),
        &required_attachment(attachments, "drawing")?,
        tune_hair,
    )
    .map_err(|error| refused(&error))?;
    rig_attachments(character, attachments, user_face_landmarker)
}

fn rig_attachments(
    character: Character,
    attachments: &mut Attachments,
    landmarker: impl FnOnce() -> Result<FaceLandmarker, RigError>,
) -> Result<(ProjectModel, Vec<String>), EditorError> {
    let art = ExpressionArt {
        mouth_sheet: attachments.take("mouth_sheet"),
        closed_eyes: attachments.take("closed_eyes"),
    };
    let graph = attachments.take("head_graph");
    let mut pictures = ExpressionPictures::default();
    for (name, bytes) in attachments.take_family("mouth") {
        let shape = serde_json::from_value(serde_json::Value::String(name.clone()))
            .map_err(|_| EditorError::BadRequest(format!("unknown mouth shape {name}")))?;
        pictures.mouths.insert(shape, bytes);
    }
    pictures.blinks = match (attachments.take("blink:l"), attachments.take("blink:r")) {
        (Some(l), Some(r)) => Some([l, r]),
        (None, None) => None,
        _ => {
            return Err(EditorError::BadRequest(
                "separate blinks need both eyes".into(),
            ));
        }
    };
    rig_character(character, &art, &pictures, graph.as_deref(), landmarker)
}

pub const fn rig_options(options: RigOptions) -> Options {
    Options {
        blush: options.blush,
        hair_shadow: options.hair_shadow,
        clothing_shadows: options.clothing_shadows,
        tune_hair: options.tune_hair,
    }
}

/// The model rigged from `character`, and why `graph` went unused: it
/// never fails the rig.
pub fn rig_source(
    character: Character,
    art: &ExpressionArt,
    graph: Option<&[u8]>,
    tuning: Vec<Override>,
    landmarker: impl FnOnce() -> Result<FaceLandmarker, RigError>,
) -> Result<(ProjectModel, Vec<String>), EditorError> {
    rig_character(
        character.with_tuning(tuning),
        art,
        &ExpressionPictures::default(),
        graph,
        landmarker,
    )
}

fn rig_character(
    mut character: Character,
    art: &ExpressionArt,
    pictures: &ExpressionPictures,
    graph: Option<&[u8]>,
    landmarker: impl FnOnce() -> Result<FaceLandmarker, RigError>,
) -> Result<(ProjectModel, Vec<String>), EditorError> {
    let mut warnings = Vec::new();
    if let Some(graph) = graph {
        match fit_head(&mut character, graph, landmarker) {
            Ok(fit) => warnings.extend(
                fit.misdrawn()
                    .into_iter()
                    .map(|line| format!("The head graph's {line}.")),
            ),
            Err(error) => warnings.push(format!(
                "The head graph was not used, so the head keeps its usual motion: {error}"
            )),
        }
    }
    let guides = character
        .guides_with_pictures(art, pictures)
        .map_err(|error| refused(&error))?;
    let model = character
        .build_project_with_guides("Character", &guides)
        .map_err(|error| refused(&error))?;
    Ok((model, warnings))
}

pub type ArtRequests = Vec<(ExpressionArtKind, Result<ArtRequest, EditorError>)>;

/// What [`Command::ExpressionArtDraw`] asks an image model for, for each kind
/// of art, from its attachments.
pub fn expression_art_requests(mut attachments: Attachments) -> Result<ArtRequests, EditorError> {
    check_source_attachments(
        Some(&SessionSource::SeeThrough { options: None }),
        &attachments,
    )?;
    let character = layers(&mut attachments)?
        .character(Options::default())
        .map_err(|error| refused(&error))?;
    Ok(art_requests_of(&character))
}

/// What an image model is asked for to draw each kind of art for
/// `character`.
pub fn art_requests_of(character: &Character) -> ArtRequests {
    let request = |drawing, missing: &str| {
        if character.has_picture(drawing) {
            return Err(EditorError::BadRequest(
                "the layers carry this picture themselves".to_owned(),
            ));
        }
        let found = character
            .request(drawing)
            .map_err(|error| refused(&error))?;
        found.ok_or_else(|| {
            EditorError::BadRequest(format!("this character has no {missing} to draw from"))
        })
    };
    vec![
        (
            ExpressionArtKind::MouthSheet,
            request(Drawing::MouthSheet, "mouth"),
        ),
        (
            ExpressionArtKind::ClosedEyes,
            request(Drawing::ClosedEyes, "pair of open eyes"),
        ),
        (
            ExpressionArtKind::HeadGraph,
            request(Drawing::HeadGraph, "head"),
        ),
    ]
}

/// Which request of a drawing's split runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitStep {
    /// The paid request for the body's layers.
    Body,
    /// The paid request for the face's layers.
    Face,
    /// Putting the layers together, which costs nothing.
    Assembling,
}

/// Named attachments, in the order they were made.
pub type NamedBytes = Vec<(String, Vec<u8>)>;

/// The body's layers of a drawing's split, paid for and kept so a split
/// that stops after them need not ask for them again. Only the drawing
/// they were split from may be split with them.
#[cfg(not(target_arch = "wasm32"))]
pub struct SplitBody(Vec<catchlight_auto_rig::grid::Rgba8>);

#[cfg(not(target_arch = "wasm32"))]
impl std::fmt::Debug for SplitBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SplitBody")
            .field("layers", &self.0.len())
            .finish_non_exhaustive()
    }
}

/// The attachments a [`SessionSource::SeeThrough`] takes, `info`, each
/// `texture:<name>` and `drawing`, from `drawing` split by `splitter`.
/// `step` is told each step before it runs, and stops the split with
/// `false`; `None` is a split stopped. The body's layers are taken from
/// `kept` when it holds them, without [`SplitStep::Body`], and else put
/// there as soon as they arrive, so they outlast whatever stops the split.
#[cfg(not(target_arch = "wasm32"))]
pub fn split_drawing_with(
    splitter: &dyn catchlight_auto_rig::image_edit::LayerSplitter,
    drawing: &[u8],
    kept: &mut Option<SplitBody>,
    step: &mut dyn FnMut(SplitStep) -> bool,
) -> Result<Option<NamedBytes>, EditorError> {
    use crate::split;
    let drawing = decode(drawing, "drawing", small_enough, on_white).map_err(|e| refused(&e))?;
    let body = match kept.take() {
        Some(body) => body,
        None => {
            if !step(SplitStep::Body) {
                return Ok(None);
            }
            SplitBody(split::body(splitter, &drawing).map_err(|e| refused(&e))?)
        }
    };
    let body = &kept.insert(body).0;
    if !step(SplitStep::Face) {
        return Ok(None);
    }
    let face = split::face(splitter, &drawing, body).map_err(|e| refused(&e))?;
    if !step(SplitStep::Assembling) {
        return Ok(None);
    }
    let split = split::assemble(&drawing, body, &face, split::ENLARGE).map_err(|e| refused(&e))?;
    let Export::Optimized { info, images } = split.export else {
        return Err(EditorError::BadRequest(
            "the split did not come back as layers".to_owned(),
        ));
    };
    let mut attachments = vec![("info".to_owned(), info)];
    attachments.extend(
        images
            .into_iter()
            .map(|(name, png)| (format!("texture:{name}"), png)),
    );
    attachments.extend(split.drawing.map(|png| ("drawing".to_owned(), png)));
    Ok(Some(attachments))
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use crate::session::Captured;
    use crate::{Editor, ImageModel, ImageModelChange, ImageService, Payload};

    impl Editor {
        /// Where this editor keeps its image models' keys and names, which
        /// a character job's run draws with.
        #[must_use]
        pub const fn image_model(&self) -> Option<&ImageModel> {
            self.image_model.as_ref()
        }

        fn refusing_image_model(&self) -> Result<&ImageModel, EditorError> {
            self.image_model.as_ref().ok_or_else(|| {
                EditorError::BadRequest("this editor has nowhere to keep an image model".to_owned())
            })
        }

        pub(crate) fn image_model_status(
            &self,
            service: ImageService,
        ) -> Result<Captured<ResponseBody>, EditorError> {
            let status = self.refusing_image_model()?.status_of(service)?;
            Ok(Captured::unscoped(ResponseBody::ImageModel {
                model: status.model,
                key: status.key,
            }))
        }

        pub(crate) fn change_image_model(
            &self,
            service: ImageService,
            model: Option<String>,
            remove_key: bool,
            attachments: &mut Attachments,
        ) -> Result<Captured<ResponseBody>, EditorError> {
            let other = match service {
                ImageService::OpenAi => ImageService::Gemini,
                ImageService::Gemini => ImageService::OpenAi,
            };
            if attachments.0.contains_key(other.key_attachment()) {
                return Err(EditorError::BadRequest(format!(
                    "attachment {} is not the key of the service being changed",
                    other.key_attachment()
                )));
            }
            let not_a_key = match service {
                ImageService::OpenAi => "that is not an OpenAI API key",
                ImageService::Gemini => "that is not a Gemini API key",
            };
            let key = attachments
                .take(service.key_attachment())
                .map(String::from_utf8);
            let key = key
                .transpose()
                .map_err(|_| EditorError::BadRequest(not_a_key.to_owned()))?;
            self.refusing_image_model()?.change(ImageModelChange {
                service,
                model,
                key,
                remove_key,
            })?;
            self.image_model_status(service)
        }

        pub(crate) fn draw_expression_art(
            &self,
            art: ExpressionArtKind,
            service: ImageService,
            attachments: &mut Attachments,
            payload: &mut Option<Payload>,
        ) -> Result<Captured<ResponseBody>, EditorError> {
            let editor = self.refusing_image_model()?.editor(service, None);
            let editor = editor.map_err(|error| refused(&error))?;
            let requests = expression_art_requests(std::mem::take(attachments))?;
            let request = requests.into_iter().find(|(kind, _)| *kind == art);
            let (_, request) = request.ok_or_else(|| {
                EditorError::BadRequest("that expression art cannot be drawn".to_owned())
            })?;
            let request = request?;
            *payload = Some(Payload {
                content_type: "image/png",
                bytes: request.draw(&*editor).map_err(|error| refused(&error))?,
            });
            Ok(Captured::unscoped(ResponseBody::ExpressionArt { art }))
        }

        /// Splits a character drawing into layers with this user's Gemini
        /// image model, as [`split_drawing_with`] does: two paid requests.
        pub fn split_drawing(
            &self,
            drawing: &[u8],
            kept: &mut Option<SplitBody>,
            step: &mut dyn FnMut(SplitStep) -> bool,
        ) -> Result<Option<NamedBytes>, EditorError> {
            let splitter = self.refusing_image_model()?.splitter(None);
            let splitter = splitter.map_err(|error| refused(&error))?;
            split_drawing_with(&*splitter, drawing, kept, step)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Mutex;

    use crate::split::LAYERS;
    use catchlight_auto_rig::grid::{Grid, Rgb8, Rgba8};
    use catchlight_auto_rig::image_edit::{LayerSplitter, Reply};

    use super::*;

    fn png(image: &image::RgbaImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    /// A face, its eyes and mouth, as See-through's layer folder.
    fn export() -> Attachments {
        let ellipse = |[cx, cy, rx, ry]: [f32; 4]| {
            move |x: f32, y: f32| ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) <= 1.0
        };
        let both = |at: [f32; 4]| {
            let (a, b) = (ellipse(at), ellipse([300.0 - at[0], at[1], at[2], at[3]]));
            move |x, y| a(x, y) || b(x, y)
        };
        let (outer, inner) = (
            both([95.0, 108.0, 29.0, 14.0]),
            both([95.0, 110.0, 27.0, 12.0]),
        );
        type Shape = Box<dyn Fn(f32, f32) -> bool>;
        let parts: [(&str, [u8; 3], Shape); 5] = [
            (
                "face",
                [250, 226, 214],
                Box::new(ellipse([150.0, 130.0, 130.0, 115.0])),
            ),
            (
                "eyewhite",
                [246, 244, 242],
                Box::new(both([95.0, 108.0, 28.0, 12.0])),
            ),
            (
                "irides",
                [40, 95, 195],
                Box::new(both([95.0, 108.0, 10.0, 11.0])),
            ),
            (
                "eyelash",
                [70, 30, 30],
                Box::new(move |x, y| y < 108.0 && outer(x, y) && !inner(x, y)),
            ),
            (
                "mouth",
                [70, 30, 30],
                Box::new(ellipse([150.0, 175.0, 22.0, 2.0])),
            ),
        ];
        let mut attachments = Attachments::none();
        let mut listed = Vec::new();
        for (index, (name, [r, g, b], covers)) in parts.into_iter().enumerate() {
            let image = image::RgbaImage::from_fn(300, 260, |x, y| {
                let alpha = if covers(x as f32, y as f32) { 255 } else { 0 };
                image::Rgba([r, g, b, alpha])
            });
            attachments.insert(format!("texture:{name}"), png(&image));
            let depth = 1.0 - index as f32 / 10.0;
            listed.push(format!(
                r#""{name}": {{"xyxy": [0, 0, 300, 260], "depth_median": {depth}}}"#
            ));
        }
        let info = format!(
            r#"{{"parts": {{{}}}, "frame_size": [260, 300]}}"#,
            listed.join(", ")
        );
        attachments.insert("info", info.into_bytes());
        attachments
    }

    fn no_weights() -> Result<FaceLandmarker, RigError> {
        Err(RigError::Source("no weights in a test".to_owned()))
    }

    #[test]
    fn a_refusal_keeps_its_kind_and_the_services_words() {
        for (failure, code) in [
            (ServiceFailure::Key, ErrorCode::ImageKey),
            (ServiceFailure::Credit, ErrorCode::ImageCredit),
            (ServiceFailure::Busy, ErrorCode::ImageBusy),
        ] {
            let said = "the service's words".to_owned();
            let error = refused(&RigError::Service { failure, said });
            assert_eq!(error.code(), code);
            assert_eq!(error.to_string(), "the service's words");
        }
        let said = "no drawing (status 400)".to_owned();
        let error = refused(&RigError::Service {
            failure: ServiceFailure::Other,
            said,
        });
        assert_eq!(error.code(), ErrorCode::BadRequest);
        assert_eq!(
            error.to_string(),
            "the image edit failed: no drawing (status 400)"
        );
    }

    #[test]
    fn a_head_graph_that_cannot_be_read_only_warns() {
        let graph = png(&image::RgbaImage::from_pixel(64, 64, image::Rgba([255; 4])));
        let mut attachments = export();
        attachments.insert("head_graph", graph);
        let (_, warnings) = rig_see_through_with(None, &mut attachments, no_weights).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("no weights in a test"), "{warnings:?}");

        let mut attachments = export();
        attachments.insert("head_graph", b"not a picture".to_vec());
        let never = || -> Result<FaceLandmarker, RigError> {
            panic!("weights are fetched for a graph that does not decode")
        };
        let (_, warnings) = rig_see_through_with(None, &mut attachments, never).unwrap();
        assert!(warnings[0].contains("usual motion"), "{warnings:?}");

        let (_, warnings) = rig_see_through_with(None, &mut export(), never).unwrap();
        assert!(warnings.is_empty());
    }

    /// Draws every layer as a block, the head's where the face request
    /// expects it.
    #[derive(Debug, Default)]
    struct Splitter {
        asked: Mutex<usize>,
        /// Refuses the face request.
        no_face: bool,
    }

    impl LayerSplitter for Splitter {
        fn ask_layers(
            &self,
            pictures: &[&Rgb8],
            _prompt: &str,
            (w, h): (usize, usize),
        ) -> catchlight_auto_rig::Result<Reply> {
            *self.asked.lock().unwrap() += 1;
            let body = pictures.len() == 1;
            if !body && self.no_face {
                return Err(RigError::Service {
                    failure: ServiceFailure::Credit,
                    said: "credits are depleted (status 402)".to_owned(),
                });
            }
            let layers = (0..LAYERS)
                .map(|layer| {
                    Grid::from_fn(h, w, |y, x| {
                        let inside = if body {
                            (h / 8..h / 3).contains(&y) && (w / 3..2 * w / 3).contains(&x)
                        } else {
                            (h / 4..3 * h / 4).contains(&y) && (w / 4..3 * w / 4).contains(&x)
                        };
                        if inside && layer > 0 {
                            [layer as u8 * 20, 90, 90, 255]
                        } else {
                            [0; 4]
                        }
                    })
                })
                .collect::<Vec<Rgba8>>();
            Reply::of_layers(&layers)
        }
    }

    fn drawing() -> Vec<u8> {
        png(&image::RgbaImage::from_pixel(
            200,
            300,
            image::Rgba([240, 240, 240, 255]),
        ))
    }

    #[test]
    fn a_split_tells_each_step_and_hands_back_a_see_through_export() {
        let splitter = Splitter::default();
        let mut told = Vec::new();
        let mut step = |at| {
            told.push(at);
            true
        };
        let found = split_drawing_with(&splitter, &drawing(), &mut None, &mut step)
            .unwrap()
            .unwrap();
        assert_eq!(
            told,
            [SplitStep::Body, SplitStep::Face, SplitStep::Assembling]
        );
        assert_eq!(*splitter.asked.lock().unwrap(), 2);
        let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names.first(), Some(&"info"));
        assert_eq!(names.last(), Some(&"drawing"));
        assert!(names.contains(&"texture:face"), "{names:?}");
        let attachments: Attachments = found.into_iter().collect();
        let source = SessionSource::SeeThrough { options: None };
        check_source_attachments(Some(&source), &attachments).unwrap();
    }

    #[test]
    fn a_split_stops_between_requests_when_told() {
        let splitter = Splitter::default();
        let mut step = |at| at != SplitStep::Face;
        let mut kept = None;
        let stopped = split_drawing_with(&splitter, &drawing(), &mut kept, &mut step).unwrap();
        assert!(stopped.is_none());
        assert_eq!(*splitter.asked.lock().unwrap(), 1);
        assert!(kept.is_some(), "the body is paid for, so kept");
        let error =
            split_drawing_with(&splitter, b"not a picture", &mut None, &mut |_| true).unwrap_err();
        assert!(error.to_string().contains("drawing"), "{error}");
    }

    #[test]
    fn a_kept_body_outlasts_a_failed_face_and_is_not_asked_for_again() {
        let failing = Splitter {
            no_face: true,
            ..Splitter::default()
        };
        let mut kept = None;
        let error = split_drawing_with(&failing, &drawing(), &mut kept, &mut |_| true).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ImageCredit);
        assert_eq!(error.to_string(), "credits are depleted (status 402)");
        assert!(kept.is_some());
        assert!(!format!("{kept:?}").contains('['), "no pixels in {kept:?}");

        let splitter = Splitter::default();
        let mut told = Vec::new();
        let mut step = |at| {
            told.push(at);
            true
        };
        let found = split_drawing_with(&splitter, &drawing(), &mut kept, &mut step).unwrap();
        assert!(found.is_some() && kept.is_some());
        assert_eq!(told, [SplitStep::Face, SplitStep::Assembling]);
        assert_eq!(*splitter.asked.lock().unwrap(), 1, "only the face");
    }
}
