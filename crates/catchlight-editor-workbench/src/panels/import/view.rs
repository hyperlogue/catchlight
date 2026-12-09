//! What the import panel shows.

use std::sync::Arc;

use catchlight_editor_protocol::{ApiKeySource, ExpressionArtKind};

use super::{ART, ArtSource, Importer, Phase, Picture, RigStep, slot};
use crate::workbench::Workbench;

/// The file dialog's title for a picture.
const CHOOSE_IMAGE: &str = "Choose image";

/// Where the key is kept, as the web says it for an editor on a computer.
const KEY_PLACE: &str = "in your user settings on the computer running the editor. It is sent \
                         only to its OpenAI service";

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayersSection {
    pub title: &'static str,
    pub hint: &'static str,
    pub choose_psd: &'static str,
    /// The title of the file dialog [`Self::choose_psd`] opens.
    pub psd_dialog: &'static str,
    pub choose_folder: &'static str,
    pub folder_dialog: &'static str,
    pub enabled: bool,
    /// As in "akari (12 layers)".
    pub chosen: Option<String>,
    pub pictures: [PictureRow; 2],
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
    /// While a picture is to be drawn and the model is known.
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
        ExpressionArtKind::ClosedEyes | ExpressionArtKind::HeadGraph => (
            "Closed eyes",
            "The same face with its eyes shut, for blinking.",
            "closed-eyes.png",
        ),
    }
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
        let ready = self.layers.is_some()
            && !reading
            && !rigging
            && !art.drawing
            && self
                .image_model
                .as_ref()
                .is_some_and(|m| m.key != ApiKeySource::Missing);
        ArtRow {
            kind,
            label,
            detail,
            source: art.source,
            sources: [
                (ArtSource::None, "Off"),
                (ArtSource::Draw, "Draw with GPT"),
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
                    label: if art.drawing {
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
        Some(if self.phase() == Some(Phase::Rigging) {
            "Building the rig. This can take a minute.".to_owned()
        } else if self.reads > 0 {
            "Reading files.".to_owned()
        } else if self.busy() {
            "Drawing. Each picture can take a few minutes; you can close this panel.".to_owned()
        } else if self.key_missing() {
            "Save an OpenAI API key to draw, or turn drawing off.".to_owned()
        } else if to_draw > 0 {
            format!(
                "Draws {to_draw} {} first. OpenAI charges for each.",
                if to_draw == 1 { "picture" } else { "pictures" }
            )
        } else {
            return None;
        })
    }

    /// What the import panel shows now.
    #[must_use]
    pub fn view(&self) -> ImportView {
        let busy = self.busy();
        let rigging = self.phase() == Some(Phase::Rigging);
        let reading = self.reads > 0;
        let draws = self.art.iter().any(|a| a.source == ArtSource::Draw);
        ImportView {
            title: "Import from layers",
            busy,
            layers: LayersSection {
                title: "Layers",
                hint: "The layers See-through splits a character drawing into: its colour PSD, \
                       or its folder of PNGs with info.json.",
                choose_psd: if self.layers.is_some() {
                    "Choose another PSD…"
                } else {
                    "Choose PSD…"
                },
                psd_dialog: "Choose PSD",
                choose_folder: "Choose folder…",
                folder_dialog: "Choose folder",
                enabled: !busy,
                chosen: self.layers.as_ref().map(|layers| match layers.images() {
                    0 => layers.title.clone(),
                    n => format!("{} ({n} layers)", layers.title),
                }),
                pictures: [
                    self.picture_row(Picture::Drawing),
                    self.picture_row(Picture::Head),
                ],
            },
            steps_title: "Rigging",
            art_title: "Expressions",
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
            image_model: self
                .image_model
                .as_ref()
                .filter(|_| draws)
                .map(|m| ImageModelView {
                    label: "OpenAI image model",
                    model: m.model.clone(),
                    key: match m.key {
                        ApiKeySource::Environment => KeyView::Environment {
                            text: "Using the API key in OPENAI_API_KEY.",
                        },
                        ApiKeySource::Saved => KeyView::Saved {
                            text: "OpenAI API key saved",
                            place: format!("Kept {KEY_PLACE}."),
                            remove: "Remove",
                        },
                        ApiKeySource::Missing => KeyView::Missing {
                            label: "OpenAI API key",
                            placeholder: "sk-…",
                            save: "Save key",
                            place: format!("Kept {KEY_PLACE}."),
                        },
                    },
                    enabled: !busy,
                }),
            error: self.error.clone(),
            hint: self.hint(),
            submit: if rigging {
                "Building…"
            } else if reading {
                "Reading…"
            } else if busy {
                "Drawing…"
            } else {
                "Import"
            },
            close: "Close",
            submit_enabled: self.layers.is_some() && !busy && !self.key_missing(),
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
