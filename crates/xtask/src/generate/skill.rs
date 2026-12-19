//! Copies the `author-catchlight-character` skill's text into
//! `catchlight-editor-cli`, which prints it as its guide.
//!
//! The skill under `skills/` is the one edited. The CLI is published to
//! crates.io, whose package cannot reach files outside the crate, and a
//! symlink would break on a Windows checkout, so the crate keeps a copy.
//! Its pictures stay out: they are Git LFS objects, and the guide prints
//! their alt text.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

const SKILL: &str = "skills/author-catchlight-character";
const COPY: &str = "crates/catchlight-editor-cli/skill";

/// Each copied file's path under the skill, with its bytes: `SKILL.md`,
/// `references/*.md` and `scripts/*.py`, sorted.
fn files(root: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let skill = root.join(SKILL);
    let mut files = vec![("SKILL.md".to_owned(), read(&skill.join("SKILL.md"))?)];
    for (dir, extension) in [("references", "md"), ("scripts", "py")] {
        let mut names: Vec<PathBuf> = std::fs::read_dir(skill.join(dir))
            .with_context(|| format!("reading {SKILL}/{dir}"))?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<Result<_, _>>()?;
        names.retain(|path| path.extension().is_some_and(|e| e == extension));
        names.sort();
        for path in names {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            files.push((format!("{dir}/{name}"), read(&path)?));
        }
    }
    Ok(files)
}

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("reading {}", path.display()))
}

/// Replaces the copy with the skill's files, removing any the skill no
/// longer has.
pub fn write() -> Result<()> {
    let root = crate::workspace_root()?;
    let copy = root.join(COPY);
    if copy.exists() {
        std::fs::remove_dir_all(&copy).with_context(|| format!("clearing {COPY}"))?;
    }
    let files = files(&root)?;
    for (name, bytes) in &files {
        let out = copy.join(name);
        if let Some(dir) = out.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&out, bytes).with_context(|| format!("writing {COPY}/{name}"))?;
    }
    eprintln!("wrote {COPY} ({} files)", files.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every file under the copy, relative to it.
    fn copied(dir: &Path, under: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let name = if under.is_empty() {
                name
            } else {
                format!("{under}/{name}")
            };
            if path.is_dir() {
                copied(&path, &name, out);
            } else {
                out.push(name);
            }
        }
    }

    #[test]
    fn the_clis_copy_of_the_skill_matches_the_skill() {
        let root = crate::workspace_root().expect("a workspace root");
        let files = files(&root).expect("the skill reads");
        let stale = "is out of date with the skill. Run `cargo xtask generate skill` and commit";
        for (name, bytes) in &files {
            let committed = std::fs::read(root.join(COPY).join(name))
                .unwrap_or_else(|e| panic!("{COPY}/{name}: {e}. {stale}"));
            assert!(committed == *bytes, "{COPY}/{name} {stale}");
        }
        let mut present = Vec::new();
        copied(&root.join(COPY), "", &mut present);
        present.sort();
        let mut expected: Vec<String> = files.into_iter().map(|(name, _)| name).collect();
        expected.sort();
        assert_eq!(present, expected, "{COPY} {stale}");
    }
}
