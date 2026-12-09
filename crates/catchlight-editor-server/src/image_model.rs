//! The image model that draws expression art, and where its key is saved.

use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

use catchlight_auto_rig::RigError;
use catchlight_auto_rig::image_edit::{
    DEFAULT_MODEL, GEMINI_DEFAULT_MODEL, GeminiEditor, GptEditor, ImageEditor, LayerSplitter,
};
use catchlight_editor_protocol::{ApiKeySource, ResponseBody};
use serde::{Deserialize, Serialize};

use crate::atomic;
use crate::editor::lock;

#[derive(Clone)]
pub struct ImageModel {
    path: PathBuf,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    openai_api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gemini_api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gemini_image_model: Option<String>,
}

impl Saved {
    /// The saved key and model.
    const fn of(&mut self, service: ImageService) -> (&mut Option<String>, &mut Option<String>) {
        match service {
            ImageService::OpenAi => (&mut self.openai_api_key, &mut self.image_model),
            ImageService::Gemini => (&mut self.gemini_api_key, &mut self.gemini_image_model),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ImageService {
    #[default]
    OpenAi,
    Gemini,
}

impl ImageService {
    const fn default_model(self) -> &'static str {
        match self {
            Self::OpenAi => DEFAULT_MODEL,
            Self::Gemini => GEMINI_DEFAULT_MODEL,
        }
    }

    #[must_use]
    pub const fn key_variable(self) -> &'static str {
        match self {
            Self::OpenAi => "OPENAI_API_KEY",
            Self::Gemini => "GEMINI_API_KEY",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageServiceStatus {
    pub model: String,
    pub key: ApiKeySource,
}

/// A change to what is saved; an absent field is left alone.
#[derive(Default)]
pub struct ImageModelChange {
    pub service: ImageService,
    pub model: Option<String>,
    pub key: Option<String>,
    pub remove_key: bool,
}

impl std::fmt::Debug for ImageModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageModel").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ImageModelChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageModelChange")
            .field("service", &self.service)
            .field("model", &self.model)
            .field("remove_key", &self.remove_key)
            .finish_non_exhaustive()
    }
}

/// `CATCHLIGHT_CONFIG_DIR`, else this user's `catchlight` configuration
/// directory, else `None`.
fn config_dir(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let absolute = |name: &str| {
        var(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if let Some(dir) = absolute("CATCHLIGHT_CONFIG_DIR") {
        return Some(dir);
    }
    let base = if cfg!(windows) {
        absolute("APPDATA")?
    } else if cfg!(target_os = "macos") {
        absolute("HOME")?.join("Library/Application Support")
    } else {
        absolute("XDG_CONFIG_HOME").or_else(|| Some(absolute("HOME")?.join(".config")))?
    };
    Some(base.join("catchlight"))
}

fn trimmed(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

impl ImageModel {
    /// This user's, or `None` when the environment names no directory for it.
    #[must_use]
    pub fn for_user() -> Option<Self> {
        Some(Self::in_dir(config_dir(|name| std::env::var_os(name))?))
    }

    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            path: dir.into().join("settings.json"),
        }
    }

    fn read(&self) -> io::Result<Saved> {
        let named = |error: String| {
            let path = self.path.display();
            io::Error::other(format!("{path}: {error}"))
        };
        match std::fs::read(&self.path) {
            // A parse error quotes the file, which may hold the key.
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| named("not valid settings".to_owned()))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Saved::default()),
            Err(error) => Err(named(error.to_string())),
        }
    }

    pub fn change(&self, change: ImageModelChange) -> io::Result<()> {
        static CHANGING: Mutex<()> = Mutex::new(());
        let _changing = lock(&CHANGING);
        let mut saved = self.read()?;
        let service = change.service;
        let (saved_key, saved_model) = saved.of(service);
        if let Some(model) = change.model {
            *saved_model = trimmed(&model).filter(|model| model != service.default_model());
        }
        if change.remove_key {
            *saved_key = None;
        }
        if let Some(key) = change.key {
            let key = trimmed(&key).filter(|key| key.bytes().all(|byte| byte.is_ascii_graphic()));
            let refused = match service {
                ImageService::OpenAi => "that is not an OpenAI API key",
                ImageService::Gemini => "that is not a Gemini API key",
            };
            *saved_key =
                Some(key.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, refused))?);
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let bytes = serde_json::to_vec_pretty(&saved)?;
        atomic::write_with_mode(&self.path, &bytes, 0o600)
    }

    /// The `ImageService::OpenAi` settings, in the protocol's reply.
    pub fn status(&self) -> io::Result<ResponseBody> {
        let ImageServiceStatus { model, key } = self.status_of(ImageService::OpenAi)?;
        Ok(ResponseBody::ImageModel { model, key })
    }

    pub fn status_of(&self, service: ImageService) -> io::Result<ImageServiceStatus> {
        let mut saved = self.read()?;
        let (saved_key, saved_model) = saved.of(service);
        let environment = std::env::var(service.key_variable()).ok();
        let key = if environment.is_some_and(|key| trimmed(&key).is_some()) {
            ApiKeySource::Environment
        } else if saved_key.is_some() {
            ApiKeySource::Saved
        } else {
            ApiKeySource::Missing
        };
        let model = saved_model.take();
        let model = model.unwrap_or_else(|| service.default_model().to_owned());
        Ok(ImageServiceStatus { model, key })
    }

    /// `model` in place of the saved one.
    pub fn editor(
        &self,
        service: ImageService,
        model: Option<&str>,
    ) -> Result<Box<dyn ImageEditor + Send + Sync>, RigError> {
        let mut saved = self.read()?;
        let (key, saved_model) = saved.of(service);
        let model = model.map(str::to_owned).or_else(|| saved_model.take());
        let model = model.unwrap_or_else(|| service.default_model().to_owned());
        Ok(match service {
            ImageService::OpenAi => Box::new(GptEditor::new(model, key.take())?),
            ImageService::Gemini => Box::new(GeminiEditor::new(model, key.take())?),
        })
    }

    /// The model that splits a drawing into layers, which only Gemini's
    /// does; `model` in place of the saved one.
    pub fn splitter(
        &self,
        model: Option<&str>,
    ) -> Result<Box<dyn LayerSplitter + Send + Sync>, RigError> {
        let saved = self.read()?;
        let model = model.map(str::to_owned).or(saved.gemini_image_model);
        let model = model.unwrap_or_else(|| GEMINI_DEFAULT_MODEL.to_owned());
        Ok(Box::new(GeminiEditor::new(model, saved.gemini_api_key)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "test-Zq7Xw9Kv3Jm5";

    fn model(name: &str) -> ImageModel {
        let name = format!("catchlight-image-model-{name}-{}", std::process::id());
        ImageModel::in_dir(std::env::temp_dir().join(name))
    }

    fn clean(model: &ImageModel) {
        let _ = std::fs::remove_dir_all(model.path.parent().unwrap());
    }

    #[test]
    fn a_key_and_model_are_saved_privately_and_removed() {
        let model = model("saved");
        clean(&model);
        let named = ImageModelChange {
            model: Some(" another-model ".to_owned()),
            key: Some(format!("{KEY}\n")),
            ..ImageModelChange::default()
        };
        assert!(!format!("{named:?}").contains(KEY));
        model.change(named).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&model.path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let saved = model.read().unwrap();
        assert_eq!(saved.openai_api_key.as_deref(), Some(KEY));
        assert_eq!(saved.image_model.as_deref(), Some("another-model"));
        let status = serde_json::to_string(&model.status().unwrap()).unwrap();
        assert!(status.contains("another-model") && !status.contains(KEY));

        let removed = ImageModelChange {
            model: Some(String::new()),
            remove_key: true,
            ..ImageModelChange::default()
        };
        model.change(removed).unwrap();
        let saved = model.read().unwrap();
        assert_eq!((saved.openai_api_key, saved.image_model), (None, None));
        clean(&model);
    }

    #[test]
    fn each_service_keeps_its_own_key_and_model() {
        let model = model("services");
        clean(&model);
        let gemini = |change: ImageModelChange| ImageModelChange {
            service: ImageService::Gemini,
            ..change
        };
        model
            .change(gemini(ImageModelChange {
                model: Some("a-gemini-model".to_owned()),
                key: Some(KEY.to_owned()),
                ..ImageModelChange::default()
            }))
            .unwrap();
        let saved = model.read().unwrap();
        assert_eq!(saved.gemini_api_key.as_deref(), Some(KEY));
        assert_eq!(saved.gemini_image_model.as_deref(), Some("a-gemini-model"));
        assert_eq!((saved.openai_api_key, saved.image_model), (None, None));
        let status = model.status_of(ImageService::Gemini).unwrap();
        assert_eq!(status.model, "a-gemini-model");
        let status = model.status_of(ImageService::OpenAi).unwrap();
        assert_eq!(status.model, DEFAULT_MODEL);

        model
            .change(gemini(ImageModelChange {
                model: Some(GEMINI_DEFAULT_MODEL.to_owned()),
                remove_key: true,
                ..ImageModelChange::default()
            }))
            .unwrap();
        let saved = model.read().unwrap();
        assert_eq!(
            (saved.gemini_api_key, saved.gemini_image_model),
            (None, None)
        );
        let refused = model.change(gemini(ImageModelChange {
            key: Some("two words".to_owned()),
            ..ImageModelChange::default()
        }));
        assert!(
            refused
                .unwrap_err()
                .to_string()
                .contains("not a Gemini API key")
        );
        clean(&model);
    }

    #[test]
    fn changes_made_together_are_all_kept() {
        let model = model("together");
        clean(&model);
        for round in 0..20 {
            let (name, key) = (format!("model-{round}"), format!("{KEY}-{round}"));
            let named = ImageModelChange {
                model: Some(name.clone()),
                ..ImageModelChange::default()
            };
            let keyed = ImageModelChange {
                key: Some(key.clone()),
                ..ImageModelChange::default()
            };
            std::thread::scope(|scope| {
                scope.spawn(|| model.change(named).unwrap());
                scope.spawn(|| model.change(keyed).unwrap());
            });
            let saved = model.read().unwrap();
            assert_eq!(
                (saved.image_model, saved.openai_api_key),
                (Some(name), Some(key))
            );
        }
        clean(&model);
    }

    #[test]
    fn a_bad_key_changes_nothing_and_a_bad_file_is_not_quoted() {
        let model = model("bad");
        clean(&model);
        for key in ["", " ", "two words", "new\nline"] {
            let change = ImageModelChange {
                key: Some(key.to_owned()),
                ..ImageModelChange::default()
            };
            assert!(model.change(change).is_err());
        }
        assert!(!model.path.exists());
        std::fs::create_dir_all(model.path.parent().unwrap()).unwrap();
        std::fs::write(&model.path, format!("{{\"openai_api_key\": {KEY}")).unwrap();
        let error = model.status().unwrap_err().to_string();
        assert!(error.contains("not valid settings") && !error.contains(KEY));
        clean(&model);
    }

    #[test]
    fn the_configuration_directory_follows_the_platform() {
        let root = std::env::temp_dir();
        let only = |wanted: &'static str| {
            let root = root.clone();
            move |name: &str| (name == wanted).then(|| root.clone().into_os_string())
        };
        assert_eq!(
            config_dir(only("CATCHLIGHT_CONFIG_DIR")),
            Some(root.clone())
        );
        assert_eq!(config_dir(|_| None), None);
        assert_eq!(config_dir(|_| Some("relative".into())), None);
        #[cfg(target_os = "linux")]
        {
            let xdg = config_dir(only("XDG_CONFIG_HOME"));
            assert_eq!(xdg, Some(root.join("catchlight")));
            let home = config_dir(only("HOME"));
            assert_eq!(home, Some(root.join(".config/catchlight")));
        }
    }
}
