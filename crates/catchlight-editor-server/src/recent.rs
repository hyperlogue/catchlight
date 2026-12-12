//! The `.clp` Projects this user opened lately, newest first, which the
//! native Editor offers to open again: `recent.json` in the user's state
//! directory, and beside it, under `recent/`, a small picture of each
//! Project's drawing, written while the Project is open. A list that is
//! missing or cannot be read starts empty.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// How many Projects the list keeps.
pub const MOST: usize = 30;

const LIST: &str = "recent.json";
const PICTURES: &str = "recent";
const FORMAT: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentProject {
    pub path: PathBuf,
    pub name: String,
    /// When it was last opened or first saved.
    pub opened: SystemTime,
}

#[derive(Serialize, Deserialize)]
struct List {
    format: u32,
    projects: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    name: String,
    /// Milliseconds since the Unix epoch.
    opened: u64,
}

/// The list kept in one directory.
#[derive(Debug, Clone)]
pub struct RecentProjects {
    dir: PathBuf,
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

impl RecentProjects {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// This user's, in the state directory `CATCHLIGHT_STATE_DIR` names
    /// when it is set; `None` when the environment names none.
    #[must_use]
    pub fn for_user() -> Option<Self> {
        Some(Self::new(crate::state_dir::user_state_dir(|name| {
            std::env::var_os(name)
        })?))
    }

    fn entries(&self) -> Vec<Entry> {
        let Ok(bytes) = std::fs::read(self.dir.join(LIST)) else {
            return Vec::new();
        };
        match serde_json::from_slice::<List>(&bytes) {
            Ok(list) if list.format == FORMAT => list.projects,
            Ok(_) | Err(_) => {
                tracing::warn!("the recent projects list cannot be read; it starts again");
                Vec::new()
            }
        }
    }

    fn write(&self, projects: Vec<Entry>) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let list = List {
            format: FORMAT,
            projects,
        };
        let bytes = serde_json::to_vec_pretty(&list).map_err(io::Error::other)?;
        crate::atomic::write(&self.dir.join(LIST), &bytes)
    }

    /// Newest first, without the Projects whose file is gone.
    #[must_use]
    pub fn list(&self) -> Vec<RecentProject> {
        self.entries()
            .into_iter()
            .filter(|entry| entry.path.is_file())
            .map(|entry| RecentProject {
                path: entry.path,
                name: entry.name,
                opened: UNIX_EPOCH + Duration::from_millis(entry.opened),
            })
            .collect()
    }

    /// Puts the Project at `path`, named `name`, first, as opened `at`.
    pub fn opened(&self, path: &Path, name: &str, at: SystemTime) -> io::Result<()> {
        let mut projects = self.entries();
        projects.retain(|entry| entry.path != path && entry.path.is_file());
        projects.insert(
            0,
            Entry {
                path: path.to_path_buf(),
                name: name.to_owned(),
                opened: millis(at),
            },
        );
        for dropped in projects.drain(MOST.min(projects.len())..) {
            let _ = std::fs::remove_file(self.picture_path(&dropped.path));
        }
        self.write(projects)
    }

    /// Takes the Project at `path` off the list; its file stays.
    pub fn remove(&self, path: &Path) -> io::Result<()> {
        let mut projects = self.entries();
        projects.retain(|entry| entry.path != path);
        let _ = std::fs::remove_file(self.picture_path(path));
        self.write(projects)
    }

    fn picture_path(&self, path: &Path) -> PathBuf {
        let name = crate::lifecycle::sha256(path.to_string_lossy().as_bytes());
        self.dir.join(PICTURES).join(format!("{name}.png"))
    }

    /// The picture of the Project's drawing, a PNG, if one was kept.
    #[must_use]
    pub fn picture(&self, path: &Path) -> Option<Vec<u8>> {
        std::fs::read(self.picture_path(path)).ok()
    }

    /// Keeps `png` as the picture of the Project at `path`.
    pub fn set_picture(&self, path: &Path, png: &[u8]) -> io::Result<()> {
        let at = self.picture_path(path);
        if let Some(dir) = at.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::atomic::write(&at, png)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(format!("{name}.clp"));
        std::fs::write(&path, b"a project").unwrap();
        path
    }

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn opening_puts_a_project_first_and_a_gone_file_drops_out() {
        let dir = tempfile::tempdir().unwrap();
        let recent = RecentProjects::new(dir.path().join("state"));
        assert!(recent.list().is_empty());
        let (ana, bea) = (project(dir.path(), "ana"), project(dir.path(), "bea"));
        recent.opened(&ana, "ana", at(1)).unwrap();
        recent.opened(&bea, "bea", at(2)).unwrap();
        recent.opened(&ana, "Ana", at(3)).unwrap();
        let listed = recent.list();
        let names: Vec<&str> = listed.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Ana", "bea"]);
        assert_eq!(listed[0].opened, at(3));

        recent.set_picture(&bea, b"png").unwrap();
        assert_eq!(recent.picture(&bea).as_deref(), Some(&b"png"[..]));
        std::fs::remove_file(&bea).unwrap();
        assert_eq!(recent.list().len(), 1);
        recent.remove(&ana).unwrap();
        assert!(recent.list().is_empty());
        assert!(ana.is_file(), "removing it from the list keeps its file");
    }

    #[test]
    fn a_damaged_list_starts_empty_and_the_list_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join(LIST), b"{\"format\": 1, \"proj").unwrap();
        let recent = RecentProjects::new(&state);
        assert!(recent.list().is_empty());

        for n in 0..MOST + 5 {
            let path = project(dir.path(), &format!("p{n}"));
            recent
                .opened(&path, &format!("p{n}"), at(n as u64))
                .unwrap();
        }
        let listed = recent.list();
        assert_eq!(listed.len(), MOST);
        assert_eq!(listed[0].name, format!("p{}", MOST + 4));
    }
}
