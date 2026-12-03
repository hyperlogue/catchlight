use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use catchlight_editor_server::{UserKeptStore, user_kept_dir};

use super::NAME;

const USAGE: &str = "\
usage: catchlight-editor gc [--dry-run] [--unused-days <n>] [--keep <user|dir>]

Removes the review threads and saved versions kept for models that no longer
exist and that have not changed for <n> days (default 30). It works on the
files directly; no editor needs to be running.

  --dry-run           list what would be removed, removing nothing
  --unused-days <n>   how long they must have gone unchanged (default 30)
  --keep <where>      `user` (default) or a directory; CATCHLIGHT_KEEP sets it
                      when the flag is absent";

/// Where reviews and versions are kept, from `--keep` or `CATCHLIGHT_KEEP`.
#[derive(Debug, PartialEq, Eq)]
enum Keep {
    User,
    Beside,
    In(PathBuf),
}

impl Keep {
    fn parse(value: &OsString) -> Self {
        match value.to_str() {
            Some("user") => Self::User,
            Some("beside") => Self::Beside,
            _ => Self::In(PathBuf::from(value)),
        }
    }

    /// The flag wins over the environment.
    fn chosen(flag: Option<Self>) -> Self {
        flag.or_else(|| {
            std::env::var_os("CATCHLIGHT_KEEP")
                .filter(|v| !v.is_empty())
                .map(|v| Self::parse(&v))
        })
        .unwrap_or(Self::User)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Gc {
    dry_run: bool,
    unused_days: u64,
    keep: Option<Keep>,
}

/// `false` when something could not be removed.
pub fn command(args: &[OsString]) -> Result<bool> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(true);
    }
    let mut gc = parse(args)?;
    let dir = match Keep::chosen(gc.keep.take()) {
        Keep::Beside => bail!(
            "what is kept `beside` a model lives next to its file; there is nothing to collect"
        ),
        Keep::User => user_kept_dir()
            .ok_or_else(|| anyhow!("no per-user data directory; pass --keep <dir>"))?,
        Keep::In(dir) => dir,
    };
    collect(
        &gc,
        &dir,
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    )
}

fn parse(args: &[OsString]) -> Result<Gc> {
    let mut gc = Gc {
        dry_run: false,
        unused_days: 30,
        keep: None,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--dry-run") => gc.dry_run = true,
            Some("--unused-days") => {
                let value = args.next().and_then(|v| v.to_str());
                let value = value.ok_or_else(|| anyhow!("--unused-days needs a number"))?;
                gc.unused_days = value
                    .parse()
                    .map_err(|_| anyhow!("--unused-days {value}: not a number of days"))?;
            }
            Some("--keep") => {
                let value = args
                    .next()
                    .ok_or_else(|| anyhow!("--keep needs user or a directory"))?;
                gc.keep = Some(Keep::parse(value));
            }
            _ => bail!("unexpected argument {}\n\n{USAGE}", arg.to_string_lossy()),
        }
    }
    Ok(gc)
}

/// Lists, and unless `dry_run` removes, what is kept unused under `dir`.
/// `false` when one could not be removed; the rest are removed regardless.
fn collect(gc: &Gc, dir: &Path, out: &mut dyn Write, err: &mut dyn Write) -> Result<bool> {
    const DAY: u64 = 24 * 60 * 60;
    let unused_for = gc
        .unused_days
        .checked_mul(DAY)
        .ok_or_else(|| anyhow!("--unused-days {}: too many", gc.unused_days))?;
    // Listing and removing never resolve a model key, so the root is unused.
    let store = UserKeptStore::new(".", dir);
    let unused = store
        .unused(Duration::from_secs(unused_for))
        .with_context(|| format!("listing {}", dir.display()))?;
    let now = SystemTime::now();
    let (mut count, mut bytes, mut removed_all) = (0, 0, true);
    for kept in &unused {
        if !gc.dry_run
            && let Err(e) = store.remove(kept)
        {
            writeln!(
                err,
                "{NAME}: could not remove what is kept for {}: {e}",
                kept.model.display()
            )?;
            removed_all = false;
            continue;
        }
        let days = now
            .duration_since(kept.changed)
            .unwrap_or_default()
            .as_secs()
            / DAY;
        writeln!(
            out,
            "{}  {}  unused {days} day{}",
            kept.model.display(),
            size(kept.bytes),
            if days == 1 { "" } else { "s" }
        )?;
        count += 1;
        bytes += kept.bytes;
    }
    writeln!(
        out,
        "{} what {count} model{} kept ({}) from {}",
        if gc.dry_run {
            "would remove"
        } else {
            "removed"
        },
        if count == 1 { "" } else { "s" },
        size(bytes),
        dir.display()
    )?;
    Ok(removed_all)
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KiB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MiB", bytes as f64 / 1_048_576.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn flags_parse_with_thirty_days_by_default() {
        assert_eq!(
            parse(&[]).unwrap(),
            Gc {
                dry_run: false,
                unused_days: 30,
                keep: None,
            }
        );
        assert_eq!(
            parse(&args(&["--dry-run", "--unused-days", "0", "--keep", "/r"])).unwrap(),
            Gc {
                dry_run: true,
                unused_days: 0,
                keep: Some(Keep::In(PathBuf::from("/r"))),
            }
        );
        assert!(parse(&args(&["--unused-days", "-1"])).is_err());
        assert!(parse(&args(&["--unused-days"])).is_err());
        assert!(parse(&args(&["a.clm"])).is_err());
        assert!(command(&args(&["--keep", "beside"])).is_err());
        assert!(command(&args(&["prune"])).is_err());
        assert_eq!(Keep::chosen(Some(Keep::Beside)), Keep::Beside);
    }

    #[test]
    fn a_dry_run_lists_and_a_run_removes_only_what_missing_models_kept() {
        let dir = std::env::temp_dir().join(format!("cl-editor-gc-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let kept = dir.join("kept");
        let live = dir.join("live.clm");
        let gone = dir.join("gone.clm");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&live, b"").unwrap();
        for (id, model) in [("a", &gone), ("b", &live)] {
            let one = kept.join(id);
            std::fs::create_dir_all(one.join("versions/chunks")).unwrap();
            std::fs::write(one.join("model"), model.to_str().unwrap()).unwrap();
            std::fs::write(one.join("review.json"), b"{}").unwrap();
            std::fs::write(one.join("versions/1.json"), b"{}").unwrap();
            std::fs::write(one.join("versions/chunks/ab"), b"chunk").unwrap();
        }
        let bytes = gone.to_str().unwrap().len() + 2 + 2 + 5;
        let run = |dry_run| {
            let gc = Gc {
                dry_run,
                unused_days: 0,
                keep: None,
            };
            let (mut out, mut err) = (Vec::new(), Vec::new());
            assert!(collect(&gc, &kept, &mut out, &mut err).unwrap());
            assert!(err.is_empty());
            String::from_utf8(out).unwrap()
        };

        let line = format!("{}  {bytes} B  unused 0 days", gone.display());
        assert_eq!(
            run(true),
            format!(
                "{line}\nwould remove what 1 model kept ({bytes} B) from {}\n",
                kept.display()
            )
        );
        assert!(kept.join("a").exists());
        assert_eq!(
            run(false),
            format!(
                "{line}\nremoved what 1 model kept ({bytes} B) from {}\n",
                kept.display()
            )
        );
        assert!(!kept.join("a").exists());
        assert!(kept.join("b").exists());
        assert_eq!(
            run(false),
            format!("removed what 0 models kept (0 B) from {}\n", kept.display())
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
