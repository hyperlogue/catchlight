//! `usage show`: how much manual mode has been used, as the native Editor
//! counted it on this computer.

use anyhow::{Context as _, Result};
use catchlight_editor_protocol::{ManualUsage, USAGE_FILE};
use clap::Subcommand;

#[derive(Subcommand)]
pub enum UsageCmd {
    /// Print how often manual mode was switched on, for how long, and the
    /// edits made by hand in it by kind, beside the rounds agents
    /// presented: overall, then per project. `--json` prints the file.
    Show,
}

pub fn show(json: bool) -> Result<i32> {
    let dir = crate::discovery::state_dir(&|name| std::env::var_os(name))
        .context("no per-user state folder; set HOME or CATCHLIGHT_STATE_DIR")?;
    let path = dir.join(USAGE_FILE);
    let usage = match std::fs::read(&path) {
        Ok(bytes) => ManualUsage::parse(&bytes)
            .with_context(|| format!("{} is not a manual mode use file", path.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ManualUsage::default(),
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&usage)?);
        return Ok(0);
    }
    print!("{}", text(&usage, &path.display().to_string()));
    Ok(0)
}

fn text(usage: &ManualUsage, path: &str) -> String {
    let mut out = format!("{}\n", usage.overall.summary());
    if let Some(kinds) = usage.overall.kinds() {
        out.push_str(&format!("  by kind: {kinds}\n"));
    }
    for (key, project) in &usage.projects {
        out.push_str(&format!(
            "{} ({key}): {}\n",
            project.title,
            project.counts.counted()
        ));
        if let Some(kinds) = project.counts.kinds() {
            out.push_str(&format!("  by kind: {kinds}\n"));
        }
    }
    out.push_str(&format!("{}\nKept in {path}\n", usage.note));
    out
}

#[cfg(test)]
mod tests {
    use catchlight_editor_protocol::{ProjectUsage, UsageCounts};

    use super::*;

    #[test]
    fn it_prints_the_overall_counts_then_each_project() {
        let mut usage = ManualUsage {
            overall: UsageCounts {
                switched_on: 2,
                millis_on: 600_000,
                edits: 3,
                edits_by_kind: [("mesh".to_owned(), 2), ("opacity".to_owned(), 1)].into(),
                rounds: 7,
            },
            ..ManualUsage::default()
        };
        usage.projects.insert(
            "/p/mika.clp".to_owned(),
            ProjectUsage {
                title: "Mika".to_owned(),
                counts: usage.overall.clone(),
            },
        );
        let printed = text(&usage, "/s/manual-mode-usage.json");
        assert_eq!(
            printed,
            "Manual mode: on 2 times for 10 min, 3 edits by hand in 7 rounds\n\
             \x20 by kind: mesh 2, opacity 1\n\
             Mika (/p/mika.clp): on 2 times for 10 min, 3 edits by hand in 7 rounds\n\
             \x20 by kind: mesh 2, opacity 1\n\
             Counted by the Catchlight Editor on this computer only. Nothing in this file is \
             ever sent anywhere.\n\
             Kept in /s/manual-mode-usage.json\n"
        );
    }
}
