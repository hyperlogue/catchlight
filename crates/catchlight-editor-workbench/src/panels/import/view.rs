//! What the import panel shows.

use std::sync::Arc;

use catchlight_editor_protocol::{ApiKeySource, ExpressionArtKind, ImageService};

use super::{ART, ArtSource, Importer, Phase, Picture, RigStep, SERVICES, SplitStep, slot};
use crate::workbench::Workbench;

/// The file dialog's title for a picture.
const CHOOSE_IMAGE: &str = "Choose image";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureRow {
    pub picture: Picture,
    pub label: &'static str,
    pub detail: &'static str,
    /// Held: the action removes it. Else it picks a PNG.
    pub attached: bool,
    pub action: &'static str,
    pub aria: &'static str,
    pub extensions: &'static [&'static str],
    /// The title of the file dialog the action opens.
    pub dialog: &'static str,
    pub enabled: bool,
}

/// The artwork to import: a drawing, or See-through's layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayersSection {
    pub title: &'static str,
    pub hint: &'static str,
    /// Picks one file: a drawing, or a PSD.
    pub choose_psd: &'static str,
    /// The title of the file dialog [`Self::choose_psd`] opens.
    pub psd_dialog: &'static str,
    pub choose_folder: &'static str,
    pub folder_dialog: &'static str,
    pub enabled: bool,
    /// As in "akari (12 layers)" or "akari (drawing)".
    pub chosen: Option<String>,
    /// The drawing chosen, to show.
    pub drawing: Option<Arc<[u8]>>,
    /// The pictures that go with See-through's layers; none for a drawing.
    pub pictures: Vec<PictureRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepRow {
    pub step: RigStep,
    pub label: &'static str,
    pub detail: &'static str,
    pub on: bool,
    pub enabled: bool,
}

/// What a picture row's button does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtAction {
    /// "Draw now", "Draw again" or "Drawing…"; costs money.
    Draw { label: &'static str, enabled: bool },
    /// Picks a PNG or JPEG.
    Pick {
        label: &'static str,
        aria: String,
        extensions: &'static [&'static str],
        /// The title of the file dialog it opens.
        dialog: &'static str,
        enabled: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtRow {
    pub kind: ExpressionArtKind,
    pub label: &'static str,
    pub detail: &'static str,
    pub source: ArtSource,
    pub sources: [(ArtSource, &'static str); 3],
    pub source_enabled: bool,
    /// The picture held for the chosen source, with the name to save it as.
    pub picture: Option<Arc<[u8]>>,
    pub save_as: &'static str,
    /// The button that keeps the picture where the person chooses.
    pub save: &'static str,
    /// `None` while the picture is off.
    pub action: Option<ArtAction>,
    pub error: Option<String>,
}

/// Where the image model's key comes from, never the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyView {
    Environment {
        text: &'static str,
    },
    Saved {
        text: &'static str,
        place: String,
        remove: &'static str,
    },
    /// A password field and its button.
    Missing {
        label: &'static str,
        /// Shown in the empty field; never a key.
        placeholder: &'static str,
        save: &'static str,
        place: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageModelView {
    /// Which service draws, and the choices.
    pub service: ImageService,
    pub service_label: &'static str,
    pub services: [(ImageService, &'static str); 2],
    pub service_enabled: bool,
    /// Why the service cannot be changed, when it cannot.
    pub service_hint: Option<&'static str>,
    pub label: &'static str,
    pub model: String,
    pub key: KeyView,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportView {
    pub title: &'static str,
    pub busy: bool,
    pub layers: LayersSection,
    pub steps_title: &'static str,
    pub steps: Vec<StepRow>,
    pub art_title: &'static str,
    pub art: Vec<ArtRow>,
    /// While a drawing is to be split or a picture drawn, and the service's
    /// model is known.
    pub image_model: Option<ImageModelView>,
    pub error: Option<String>,
    /// What runs, or what the import will do first.
    pub hint: Option<String>,
    pub submit: &'static str,
    pub submit_enabled: bool,
    /// While an import runs.
    pub cancel: Option<&'static str>,
    /// Closes the panel; an import keeps running.
    pub close: &'static str,
    /// The import's job, while one runs.
    pub job: Option<crate::JobId>,
}

const fn step_text(step: RigStep) -> (&'static str, &'static str) {
    match step {
        RigStep::Blush => ("Separate blush", "Lets the blush fade in and out."),
        RigStep::HairShadow => (
            "Hair shadow",
            "The front hair shades the face and moves with it.",
        ),
        RigStep::ClothingShadows => ("Clothing shadows", "Each garment shades what it overlaps."),
        RigStep::TuneHair => (
            "Tune hair motion",
            "Keeps hair from folding as it swings. Slower to import.",
        ),
    }
}

const fn art_text(kind: ExpressionArtKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        ExpressionArtKind::MouthSheet => (
            "Mouth shapes",
            "A sheet of nine mouths, for talking and expressions.",
            "mouth-sheet.png",
        ),
        ExpressionArtKind::ClosedEyes => (
            "Closed eyes",
            "The same face with its eyes shut, for blinking.",
            "closed-eyes.png",
        ),
        ExpressionArtKind::HeadGraph => (
            "Head graph",
            "The bald head turned and tilted nine ways, which fits how far the head turns and \
             nods. Reading one downloads a 39 MB face landmark network once.",
            "head-graph.png",
        ),
    }
}

const fn service_text(service: ImageService) -> ServiceText {
    match service {
        ImageService::OpenAi => ServiceText {
            name: "OpenAI",
            draw: "Draw with GPT",
            model: "OpenAI image model",
            environment: "Using the API key in OPENAI_API_KEY.",
            saved: "OpenAI API key saved",
            key: "OpenAI API key",
            placeholder: "sk-…",
            place: "Kept in your user settings on the computer running the editor. It is sent \
                    only to its OpenAI service.",
        },
        ImageService::Gemini => ServiceText {
            name: "Gemini",
            draw: "Draw with Gemini",
            model: "Gemini image model",
            environment: "Using the API key in GEMINI_API_KEY.",
            saved: "Gemini API key saved",
            key: "Gemini API key",
            placeholder: "AIza…",
            place: "Kept in your user settings on the computer running the editor. It is sent \
                    only to its Gemini service.",
        },
    }
}

struct ServiceText {
    name: &'static str,
    draw: &'static str,
    model: &'static str,
    environment: &'static str,
    saved: &'static str,
    key: &'static str,
    placeholder: &'static str,
    place: &'static str,
}

impl Importer {
    const fn step_on(&self, step: RigStep) -> bool {
        let mut options = self.options;
        *step.on(&mut options)
    }

    fn picture_row(&self, picture: Picture) -> PictureRow {
        let attached = self
            .layers
            .as_ref()
            .is_some_and(|l| l.has(picture.attachment()));
        let busy = self.busy();
        let (label, detail, aria) = match picture {
            Picture::Drawing => (
                "Original drawing",
                "Optional. Restores details the layers lost. Same size as the layers.",
                "Choose the original drawing",
            ),
            Picture::Head => (
                "Head cut-out",
                "Optional. See-through's head.png, which helps restore the ears.",
                "Choose the head cut-out",
            ),
        };
        PictureRow {
            picture,
            label,
            detail,
            attached,
            action: if attached { "Remove" } else { "Choose…" },
            aria,
            extensions: &["png"],
            dialog: CHOOSE_IMAGE,
            enabled: !busy && (attached || self.layers.is_some()),
        }
    }

    fn art_row(&self, kind: ExpressionArtKind) -> ArtRow {
        let art = &self.art[slot(kind)];
        let (label, detail, save_as) = art_text(kind);
        let busy = self.busy();
        let reading = self.reads > 0;
        let rigging = self.phase() == Some(Phase::Rigging);
        let splitting = matches!(self.phase(), Some(Phase::Splitting(_)));
        let ready = self.layers.is_some()
            && !reading
            && !rigging
            && !art.drawing
            && self
                .image_model(self.service)
                .is_some_and(|m| m.key != ApiKeySource::Missing);
        ArtRow {
            kind,
            label,
            detail,
            source: art.source,
            sources: [
                (ArtSource::None, "Off"),
                (ArtSource::Draw, service_text(self.service).draw),
                (ArtSource::File, "Use my image"),
            ],
            source_enabled: !busy,
            picture: match art.source {
                ArtSource::Draw => art.drawn.clone(),
                ArtSource::File => art.picked.clone(),
                ArtSource::None => None,
            },
            save_as,
            save: "Save image",
            action: match art.source {
                ArtSource::None => None,
                ArtSource::Draw => Some(ArtAction::Draw {
                    label: if art.drawing && splitting {
                        "After the split"
                    } else if art.drawing {
                        "Drawing…"
                    } else if art.drawn.is_some() {
                        "Draw again"
                    } else {
                        "Draw now"
                    },
                    enabled: ready,
                }),
                ArtSource::File => Some(ArtAction::Pick {
                    label: if art.picked.is_some() {
                        "Choose another…"
                    } else {
                        "Choose image…"
                    },
                    aria: format!("Choose the {} image", label.to_lowercase()),
                    extensions: &["png", "jpg", "jpeg"],
                    dialog: CHOOSE_IMAGE,
                    enabled: !busy,
                }),
            },
            error: art.error.clone(),
        }
    }

    fn hint(&self) -> Option<String> {
        let to_draw = self.to_draw();
        let pictures = if to_draw == 1 { "picture" } else { "pictures" };
        Some(match self.phase() {
            Some(Phase::Splitting(SplitStep::Body)) => {
                "Splitting the drawing: Gemini draws the body's layers. This can take a few \
                 minutes; you can close this panel."
                    .to_owned()
            }
            Some(Phase::Splitting(SplitStep::Face)) => {
                "Splitting the drawing: Gemini draws the face's layers.".to_owned()
            }
            Some(Phase::Splitting(SplitStep::Assembling)) => {
                "Putting the layers together.".to_owned()
            }
            Some(Phase::Rigging) => "Building the rig. This can take a minute.".to_owned(),
            _ if self.reads > 0 => "Reading files.".to_owned(),
            _ if self.busy() => {
                "Drawing. Each picture can take a few minutes; you can close this panel.".to_owned()
            }
            _ => {
                if let Some(wanted) = self.key_missing() {
                    wanted
                } else if self.to_split() && self.body_kept() {
                    "Finishes splitting the drawing with the face's request: the body's layers \
                     are kept. Gemini charges for it."
                        .to_owned()
                } else if self.to_split() && to_draw > 0 {
                    format!(
                        "Splits the drawing in two requests, then draws {to_draw} {pictures}. \
                         Gemini charges for each."
                    )
                } else if self.to_split() {
                    "Splits the drawing in two requests first. Gemini charges for each.".to_owned()
                } else if to_draw > 0 {
                    let service = service_text(self.service).name;
                    format!("Draws {to_draw} {pictures} first. {service} charges for each.")
                } else {
                    return None;
                }
            }
        })
    }

    fn image_model_view(&self) -> Option<ImageModelView> {
        let draws = self.art.iter().any(|a| a.source == ArtSource::Draw);
        if !draws && !self.to_split() {
            return None;
        }
        let model = self.image_model(self.service)?;
        let text = service_text(self.service);
        let busy = self.busy();
        let drawing = self.drawing.is_some();
        Some(ImageModelView {
            service: self.service,
            service_label: "Draws with",
            services: SERVICES.map(|service| (service, service_text(service).name)),
            service_enabled: !busy && !drawing,
            service_hint: drawing.then_some("Gemini splits the drawing, so it draws too."),
            label: text.model,
            model: model.model.clone(),
            key: match model.key {
                ApiKeySource::Environment => KeyView::Environment {
                    text: text.environment,
                },
                ApiKeySource::Saved => KeyView::Saved {
                    text: text.saved,
                    place: text.place.to_owned(),
                    remove: "Remove",
                },
                ApiKeySource::Missing => KeyView::Missing {
                    label: text.key,
                    placeholder: text.placeholder,
                    save: "Save key",
                    place: text.place.to_owned(),
                },
            },
            enabled: !busy,
        })
    }

    /// What the import panel shows now.
    #[must_use]
    pub fn view(&self) -> ImportView {
        let busy = self.busy();
        let phase = self.phase();
        let reading = self.reads > 0;
        let chosen = match (&self.drawing, &self.layers) {
            (Some(drawing), None) => Some(format!("{} (drawing)", drawing.title)),
            (Some(drawing), Some(layers)) => Some(format!(
                "{} (drawing, split into {} layers)",
                drawing.title,
                layers.images()
            )),
            (None, Some(layers)) => Some(match layers.images() {
                0 => layers.title.clone(),
                n => format!("{} ({n} layers)", layers.title),
            }),
            (None, None) => None,
        };
        ImportView {
            title: "Import a character",
            busy,
            layers: LayersSection {
                title: "Character",
                hint: "A character drawing, which Gemini splits into layers, or the layers \
                       See-through split one into: its colour PSD, or its folder of PNGs with \
                       info.json.",
                choose_psd: if chosen.is_some() {
                    "Choose another drawing or PSD…"
                } else {
                    "Choose drawing or PSD…"
                },
                psd_dialog: "Choose a drawing or PSD",
                choose_folder: "Choose folder…",
                folder_dialog: "Choose folder",
                enabled: !busy,
                chosen,
                drawing: self.drawing.as_ref().map(|drawing| drawing.bytes.clone()),
                pictures: if self.drawing.is_some() {
                    Vec::new()
                } else {
                    vec![
                        self.picture_row(Picture::Drawing),
                        self.picture_row(Picture::Head),
                    ]
                },
            },
            steps_title: "Rigging",
            art_title: "Expressions and head motion",
            steps: RigStep::ALL
                .into_iter()
                .map(|step| {
                    let (label, detail) = step_text(step);
                    StepRow {
                        step,
                        label,
                        detail,
                        on: self.step_on(step),
                        enabled: !busy,
                    }
                })
                .collect(),
            art: ART.into_iter().map(|kind| self.art_row(kind)).collect(),
            image_model: self.image_model_view(),
            error: self.error.clone(),
            hint: self.hint(),
            submit: match phase {
                Some(Phase::Splitting(_)) => "Splitting…",
                Some(Phase::Rigging) => "Building…",
                _ if reading => "Reading…",
                _ if busy => "Drawing…",
                _ => "Import",
            },
            close: "Close",
            submit_enabled: (self.layers.is_some() || self.drawing.is_some())
                && !busy
                && self.key_missing().is_none(),
            cancel: self.run.is_some().then_some("Cancel import"),
            job: self.run.as_ref().map(|run| run.job),
        }
    }
}

impl Workbench {
    /// What the import panel shows now; `None` while it is closed.
    #[must_use]
    pub fn import_view(&self) -> Option<ImportView> {
        self.importer.is_open().then(|| self.importer.view())
    }
}
