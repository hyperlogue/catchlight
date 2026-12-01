//! The image model that draws expression art, and where its key is saved.

use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

use catchlight_auto_rig::image_edit::{DEFAULT_MODEL, GptEditor};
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
}

/// A change to what is saved; an absent field is left alone.
#[derive(Default)]
pub struct ImageModelChange {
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
        if let Some(model) = change.model {
            saved.image_model = trimmed(&model).filter(|model| model != DEFAULT_MODEL);
        }
        if change.remove_key {
            saved.openai_api_key = None;
        }
        if let Some(key) = change.key {
            let key = trimmed(&key).filter(|key| key.bytes().all(|byte| byte.is_ascii_graphic()));
            saved.openai_api_key = Some(key.ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "that is not an OpenAI API key")
            })?);
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let bytes = serde_json::to_vec_pretty(&saved)?;
        atomic::write_with_mode(&self.path, &bytes, 0o600)
    }

    pub fn status(&self) -> io::Result<ResponseBody> {
        let saved = self.read()?;
        let environment = std::env::var("OPENAI_API_KEY").ok();
        let key = if environment.is_some_and(|key| trimmed(&key).is_some()) {
            ApiKeySource::Environment
        } else if saved.openai_api_key.is_some() {
            ApiKeySource::Saved
        } else {
            ApiKeySource::Missing
        };
        Ok(ResponseBody::ImageModel {
            model: saved
                .image_model
                .unwrap_or_else(|| DEFAULT_MODEL.to_owned()),
            key,
        })
    }

    /// `model` in place of the saved one.
    pub fn editor(&self, model: Option<&str>) -> Result<GptEditor, catchlight_auto_rig::RigError> {
        let saved = self.read()?;
        let model = model.map(str::to_owned).or(saved.image_model);
        let model = model.unwrap_or_else(|| DEFAULT_MODEL.to_owned());
        GptEditor::new(model, saved.openai_api_key)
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
