//! Who changed the model and why, and what changed between two of its
//! models, as a person reads them.

use std::fmt::Write as _;

use catchlight_editor_protocol::*;

/// One line per retained entry, oldest first: its revisions, who made it,
/// their note, and which one the model is at.
pub fn describe_history(
    root: u64,
    current: u64,
    pruned: bool,
    entries: &[EditHistoryEntry],
) -> String {
    let mut out = String::new();
    for entry in entries {
        let mut revisions = format!("r{}", entry.revision);
        let aliases: Vec<String> = entry
            .revisions
            .iter()
            .filter(|&&r| r != entry.revision)
            .map(|r| format!("r{r}"))
            .collect();
        if !aliases.is_empty() {
            let _ = write!(revisions, " (also {})", aliases.join(", "));
        }
        let who = match (&entry.author, entry.parent) {
            (None, None) if entry.revision == root && !pruned => "as opened".to_owned(),
            (author, _) => who(author.as_ref()),
        };
        let note = entry
            .note
            .as_deref()
            .map_or_else(String::new, |note| format!(": {note}"));
        let here = if entry.revision == current {
            "  <- current"
        } else {
            ""
        };
        let _ = writeln!(out, "{revisions}  {who}{note}{here}");
    }
    if pruned {
        out.push_str("(older entries are no longer kept)\n");
    }
    out
}

/// A diff's summary, a line each, or that the two models are the same.
pub fn describe_diff(summary: &[String]) -> String {
    if summary.is_empty() {
        return "no changes\n".to_owned();
    }
    summary.iter().map(|line| format!("{line}\n")).collect()
}

/// How the person sees an edit's author: an agent by its name.
pub fn who(author: Option<&ReviewAuthor>) -> String {
    match author {
        None => "someone".to_owned(),
        Some(ReviewAuthor::Human { name: None, .. }) => "the person".to_owned(),
        Some(ReviewAuthor::Human {
            name: Some(name), ..
        }) => name.clone(),
        Some(ReviewAuthor::Agent { name, .. }) => name.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        revision: u64,
        parent: Option<u64>,
        revisions: &[u64],
        author: Option<ReviewAuthor>,
        note: Option<&str>,
    ) -> EditHistoryEntry {
        EditHistoryEntry {
            revision,
            parent,
            redo: None,
            revisions: revisions.to_vec(),
            author,
            note: note.map(str::to_owned),
        }
    }

    #[test]
    fn a_diff_prints_its_summary_or_that_nothing_changed() {
        assert_eq!(describe_diff(&[]), "no changes\n");
        assert_eq!(
            describe_diff(&[
                "added param smile".into(),
                "shift: tuning value 0 → 1".into()
            ]),
            "added param smile\nshift: tuning value 0 → 1\n"
        );
    }

    #[test]
    fn each_entry_says_who_made_it_and_why() {
        let claude = ReviewAuthor::Agent {
            id: "claude:1".into(),
            name: "claude".into(),
        };
        let person = ReviewAuthor::Human {
            id: None,
            name: None,
        };
        let text = describe_history(
            0,
            1,
            false,
            &[
                entry(0, None, &[0], None, None),
                entry(1, Some(0), &[1, 4], Some(claude), Some("fit hair sway")),
                entry(2, Some(1), &[2], Some(person), None),
                entry(3, Some(2), &[3], None, None),
            ],
        );
        assert_eq!(
            text,
            "r0  as opened\n\
             r1 (also r4)  claude: fit hair sway  <- current\n\
             r2  the person\n\
             r3  someone\n"
        );
    }
}
