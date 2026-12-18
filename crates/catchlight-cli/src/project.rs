//! `project <command>` — a `.clp` Project file: make one from a model,
//! export its model, check it, and delete what nothing in it names.

use std::fmt;
use std::path::{Path, PathBuf};

use catchlight_project::{Checked, Contents, Project};
use catchlight_project_file::ClpFile;

use crate::{Error, file};

fn failed(path: &Path) -> impl Fn(catchlight_project::ProjectError) -> Error + '_ {
    move |source| Error::Project {
        path: path.to_path_buf(),
        source,
    }
}

/// To read: a Project open in an editor can still be exported and checked.
fn read(path: &Path) -> Result<ClpFile, Error> {
    ClpFile::open_read_only(path).map_err(|e| failed(path)(e.into()))
}

/// Makes `out`, which must not exist, a Project holding the models at
/// `models`, each named after its file. Texture bytes are kept as they are.
pub fn create(models: &[PathBuf], out: &Path) -> Result<Checked, Error> {
    let mut contents = Contents::default();
    for path in models {
        let name = path.file_stem().map_or_else(
            || "model".to_string(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        contents.add(name, file::load_model(path)?);
    }
    let made = ClpFile::create(out).map_err(|e| failed(out)(e.into()))?;
    let written = Project::create(&made, &contents)
        .and_then(|_| catchlight_project::check(&made))
        .map_err(failed(out));
    if written.is_err() {
        drop(made);
        // Only what this call made: `create` refused a path that was taken.
        let _ = std::fs::remove_file(out);
    }
    written
}

/// Writes one of the Project's models to `out` as a `.clm`, which holds
/// nothing of the Project but that model. `model` is its Id or its name,
/// and may be left out when the Project holds one model.
pub fn export(project: &Path, model: Option<&str>, out: &Path) -> Result<(), Error> {
    file::check_output_path(project, out)?;
    let (_, contents) = Project::open(&read(project)?).map_err(failed(project))?;
    let wanted: Vec<_> = contents
        .models
        .iter()
        .filter(|(id, held)| model.is_none_or(|m| m == id.as_str() || m == held.name))
        .collect();
    let [(_, held)] = wanted.as_slice() else {
        return Err(Error::ProjectModel {
            path: project.to_path_buf(),
            asked: model.map(str::to_string),
            held: contents
                .models
                .iter()
                .map(|(id, held)| format!("{id} ({})", held.name))
                .collect::<Vec<_>>()
                .join(", "),
        });
    };
    file::write_model(&held.model, out)
}

#[derive(Debug)]
pub struct Report {
    pub checked: Checked,
    /// What SQLite finds wrong with the file itself.
    pub file: Vec<String>,
}

impl Report {
    #[must_use]
    pub const fn sound(&self) -> bool {
        self.file.is_empty() && self.checked.problems.is_empty()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Checked {
            revision,
            models,
            records,
            record_bytes,
            blobs,
            blob_bytes,
            unnamed,
            problems,
        } = &self.checked;
        writeln!(f, "revision {revision}")?;
        for (id, name) in models {
            writeln!(f, "model {id}: {name}")?;
        }
        writeln!(f, "{records} records, {record_bytes} bytes")?;
        writeln!(f, "{blobs} blobs, {blob_bytes} bytes")?;
        let unnamed_bytes: u64 = unnamed.iter().map(|blob| blob.len).sum();
        write!(
            f,
            "{} blobs nothing names, {unnamed_bytes} bytes",
            unnamed.len()
        )?;
        for problem in self.file.iter().chain(problems) {
            write!(f, "\nproblem: {problem}")?;
        }
        Ok(())
    }
}

/// Reads everything: every blob is hashed and the model is loaded.
pub fn check(project: &Path) -> Result<Report, Error> {
    let opened = read(project)?;
    Ok(Report {
        file: opened.integrity().map_err(|e| failed(project)(e.into()))?,
        checked: catchlight_project::check(&opened).map_err(failed(project))?,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Collected {
    pub blobs: usize,
    pub bytes: u64,
    pub file_before: u64,
    pub file_after: u64,
}

impl fmt::Display for Collected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "deleted {} blobs, {} bytes; the file went from {} to {} bytes",
            self.blobs, self.bytes, self.file_before, self.file_after
        )
    }
}

/// Deletes the blobs nothing names and gives their room back to the file
/// system.
pub fn gc(project: &Path) -> Result<Collected, Error> {
    let size = || {
        std::fs::metadata(project)
            .map(|meta| meta.len())
            .map_err(|e| Error::io(project, e))
    };
    let file_before = size()?;
    let opened = ClpFile::open(project).map_err(|e| failed(project)(e.into()))?;
    let unnamed = catchlight_project::collect_garbage(&opened).map_err(failed(project))?;
    opened.compact().map_err(|e| failed(project)(e.into()))?;
    drop(opened);
    Ok(Collected {
        blobs: unnamed.len(),
        bytes: unnamed.iter().map(|blob| blob.len).sum(),
        file_before,
        file_after: size()?,
    })
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    if_revision: u64,
    #[serde(flatten)]
    edit: catchlight_project::tuning::TuningEdit,
}

pub fn tuning(
    path: &Path,
    model: Option<&str>,
    definition: Option<&str>,
    update: Option<&Path>,
    preview: bool,
) -> Result<serde_json::Value, Error> {
    use catchlight_project::{Revision, StoreError, tuning};
    let write = update.is_some() && !preview;
    let store = if write {
        ClpFile::open(path).map_err(|e| failed(path)(e.into()))?
    } else {
        read(path)?
    };
    let (mut project, mut contents) = Project::open(&store).map_err(failed(path))?;
    let mut candidates = contents
        .models
        .iter_mut()
        .filter(|(id, _)| model.is_none_or(|m| m == id.as_str()));
    let (Some((id, held)), None) = (candidates.next(), candidates.next()) else {
        return Err(Error::ProjectModel {
            path: path.into(),
            asked: model.map(str::to_owned),
            held: contents
                .models
                .keys()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        });
    };
    let mut current = project.revision();
    if let Some(file) = update {
        let bytes = std::fs::read(file).map_err(|source| Error::Io {
            path: file.into(),
            source,
        })?;
        let update: Update = serde_json::from_slice(&bytes)?;
        let expected = Revision(update.if_revision);
        if expected != current {
            return Err(failed(path)(
                StoreError::Conflict {
                    expected,
                    actual: current,
                }
                .into(),
            ));
        }
        tuning::update(held, &store, update.edit).map_err(failed(path))?;
    }
    let mut report =
        serde_json::to_value(tuning::inspect(held, &store, definition).map_err(failed(path))?)?;
    report["model"] = id.as_str().into();
    report["preview"] = preview.into();
    if write {
        current = project
            .save(&store, &contents)
            .map_err(failed(path))?
            .revision;
    }
    report["revision"] = current.0.into();
    Ok(report)
}

fn json_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, Error> {
    let input = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
    serde_json::from_reader(std::io::BufReader::new(input))
        .map_err(|e| Error::Scene(format!("{} {e}", path.display())))
}

pub fn scene(path: &Path, layout: Option<&Path>, check: bool) -> Result<serde_json::Value, Error> {
    use catchlight_extension_scene::{Layout, Scene};
    let mut clm = file::read(path)?;
    let (mut model, _) = file::load(&clm, path)?;
    if let Some(input) = layout {
        match json_file::<Option<Layout>>(input)? {
            None => {
                model.remove_extension::<Scene>();
            }
            Some(value) => {
                let scene = Scene::new(&model, value).map_err(|e| Error::Scene(e.to_string()))?;
                *model
                    .extension_or_default::<Scene>()
                    .map_err(|e| Error::Scene(e.to_string()))? = scene;
            }
        }
        crate::extension::store::<Scene>(&mut clm, &model)?;
        file::write(path, &file::encode(&clm, path)?)?;
    }
    let value = match model.extension::<Scene>() {
        Ok(s) => s.layout(),
        Err(catchlight_core::extension::ExtensionError::Missing) => Layout::default(),
        Err(e) => return Err(Error::Scene(e.to_string())),
    };
    if check {
        let plan = value
            .validate(&model)
            .map_err(|e| Error::Scene(e.to_string()))?;
        let mut warnings = plan.warnings.clone();
        for id in plan.mismatched_slots(&model).keys() {
            warnings.push(format!(
                "cast slot {id} preset differs from its embedded occupant"
            ));
        }
        return Ok(serde_json::json!({
            "planes": plan.layout.planes.len(), "warnings": warnings, "nodes": plan.routes.len(),
        }));
    }
    Ok(serde_json::to_value(value)?)
}

pub fn casts(path: &Path) -> Result<catchlight_project::Casts, Error> {
    Ok(Project::open(&read(path)?).map_err(failed(path))?.1.casts)
}

fn validate_cast(
    contents: &Contents,
    cast: &catchlight_extension_scene::Cast,
) -> Result<(), Error> {
    cast.validate(|key| {
        contents
            .models
            .iter()
            .find(|(id, _)| id.as_str() == key)
            .map(|(_, held)| &held.model)
    })
    .map_err(|e| Error::Scene(e.to_string()))
}
pub fn set_cast(
    path: &Path,
    id: &str,
    input: &Path,
    expected: u64,
) -> Result<catchlight_project::SavedCast, Error> {
    let store = ClpFile::open(path).map_err(|e| failed(path)(e.into()))?;
    let (mut project, mut contents) = Project::open(&store).map_err(failed(path))?;
    let revision = contents.casts.get(id).map_or(0, |s| s.revision);
    if revision != expected {
        return Err(Error::Scene(format!("cast {id} is at revision {revision}")));
    }
    let cast = json_file(input)?;
    validate_cast(&contents, &cast)?;
    let result = catchlight_project::SavedCast {
        revision: revision
            .checked_add(1)
            .ok_or_else(|| Error::Scene("cast revision exhausted".into()))?,
        cast: Some(cast),
        missing: vec![],
    };
    contents.casts.insert(id.into(), result.clone());
    project.save(&store, &contents).map_err(failed(path))?;
    Ok(result)
}

pub fn export_cast(
    path: &Path,
    id: &str,
    out: &Path,
) -> Result<catchlight_extension_scene::Recipe, Error> {
    let (_, contents) = Project::open(&read(path)?).map_err(failed(path))?;
    let saved = contents
        .casts
        .get(id)
        .ok_or_else(|| Error::Scene(format!("missing cast {id}")))?;
    if !saved.missing.is_empty() {
        return Err(Error::Scene(saved.missing.join(", ")));
    }
    let cast = saved
        .cast
        .as_ref()
        .ok_or_else(|| Error::Scene(format!("deleted cast {id}")))?;
    validate_cast(&contents, cast)?;
    if out.exists() {
        return Err(Error::Scene(format!("{} already exists", out.display())));
    }
    let temp = tempfile::tempdir_in(
        out.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new(".")),
    )
    .map_err(|e| Error::io(out, e))?;
    let mut assets = std::collections::BTreeMap::new();
    for (key, held) in &contents.models {
        if key.as_str() == cast.scene || cast.placements.iter().any(|p| p.model == key.as_str()) {
            let filename = format!("{key}.clm");
            file::write_model(&held.model, &temp.path().join(&filename))?;
            assets.insert(key.to_string(), filename);
        }
    }
    let recipe = catchlight_extension_scene::Recipe {
        version: 1,
        assets,
        cast: cast.clone(),
    };
    file::write(
        &temp.path().join("scene.json"),
        &serde_json::to_vec_pretty(&recipe)?,
    )?;
    std::fs::rename(temp.path(), out).map_err(|e| Error::io(out, e))?;
    Ok(recipe)
}
