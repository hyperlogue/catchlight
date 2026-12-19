//! `guide`: how to author a character, as topics an agent reads one at a
//! time. The topics are the `author-catchlight-character` skill's own
//! files, copied into this crate by `cargo xtask generate skill`, so an
//! agent without the skill reads the same words.

use std::path::Path;

use anyhow::{Context as _, Result, bail};
use catchlight_editor_protocol::CONNECTION_ENV;

const PROGRAM: &str = "catchlight-editor-cli";

/// A topic: one of the skill's Markdown files, by its path under the
/// skill's folder.
struct Topic {
    name: &'static str,
    goal: &'static str,
    path: &'static str,
    text: &'static str,
}

/// A script the topics run, by its path under the skill's folder.
struct Script {
    path: &'static str,
    text: &'static str,
}

macro_rules! skill {
    ($path:literal) => {
        include_str!(concat!("../skill/", $path))
    };
}

/// In the order the index lists them; `scripts` follows them.
const TOPICS: [Topic; 5] = [
    Topic {
        name: "author",
        goal: "Author or change a character, round by round",
        path: "SKILL.md",
        text: skill!("SKILL.md"),
    },
    Topic {
        name: "building",
        goal: "Make the first model from a drawing or layers",
        path: "references/building.md",
        text: skill!("references/building.md"),
    },
    Topic {
        name: "clips",
        goal: "Write and look at review clips, and run the checks",
        path: "references/clips.md",
        text: skill!("references/clips.md"),
    },
    Topic {
        name: "playbooks",
        goal: "Find a fault in a clip and fix the feedback people give most",
        path: "references/playbooks.md",
        text: skill!("references/playbooks.md"),
    },
    Topic {
        name: "tools",
        goal: "Sessions, editing, versions and the review commands",
        path: "references/tools.md",
        text: skill!("references/tools.md"),
    },
];

const SCRIPTS: [Script; 3] = [
    Script {
        path: "scripts/from_drawing.py",
        text: skill!("scripts/from_drawing.py"),
    },
    Script {
        path: "scripts/ming_layers.py",
        text: skill!("scripts/ming_layers.py"),
    },
    Script {
        path: "scripts/rest_tiles.py",
        text: skill!("scripts/rest_tiles.py"),
    },
];

const SCRIPTS_GOAL: &str = "Get the Python scripts the topics run";

/// The short index `guide` prints with no topic.
pub fn index() -> String {
    let mut out = String::from("Catchlight Editor agent guide\n\n");
    for topic in &TOPICS {
        out.push_str(&format!(
            "{} → {PROGRAM} guide {}\n",
            topic.goal, topic.name
        ));
    }
    out.push_str(&format!("{SCRIPTS_GOAL} → {PROGRAM} guide scripts\n"));
    out.push_str(&format!(
        "\nThe CLI finds the Editor on this machine by its connection file; set\n\
         {CONNECTION_ENV} to that file's path when the Editor names another.\n\
         Commands act on the session `{PROGRAM} session use <id>` chose, or `--session <id>`.\n"
    ));
    out
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The topic `name` names: its name, its path under the skill, or its
/// file name, as `building`, `references/building.md` or `building.md`.
fn find(name: &str) -> Option<&'static Topic> {
    let name = name.trim_start_matches("./");
    TOPICS
        .iter()
        .find(|topic| name == topic.name || name == topic.path || name == file_name(topic.path))
}

/// `target`, a link in the file at `from`, as a path under the skill's
/// folder; `None` when it leaves the folder or is a URL.
fn resolve(from: &str, target: &str) -> Option<String> {
    if target.contains("://") || target.starts_with('#') {
        return None;
    }
    let target = target.split('#').next().unwrap_or(target);
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// `topic`'s text as the guide prints it: without the skill's front
/// matter, with each link to another topic naming the command that prints
/// it, and each picture as its description.
fn render(topic: &Topic) -> String {
    let mut text = topic.text;
    if let Some(rest) = text.strip_prefix("---\n")
        && let Some(end) = rest.find("\n---\n")
    {
        text = rest[end + "\n---\n".len()..].trim_start_matches('\n');
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let image = rest[..open].ends_with('!');
        let link = rest[open + 1..].find("](").and_then(|close| {
            let label = &rest[open + 1..open + 1 + close];
            let after = &rest[open + 1 + close + 2..];
            let end = after.find(')')?;
            (!label.contains(['[', '\n'])).then(|| (label, &after[..end], close + 2 + end + 1))
        });
        let Some((label, target, length)) = link else {
            out.push_str(&rest[..=open]);
            rest = &rest[open + 1..];
            continue;
        };
        let replaced = match resolve(topic.path, target).as_deref() {
            Some(path) if image && path.starts_with("pictures/") => {
                Some(format!("(Picture: {label})"))
            }
            Some(path) => find(path).map(|to| format!("{label} (`{PROGRAM} guide {}`)", to.name)),
            None => None,
        };
        match replaced {
            Some(replaced) => {
                out.push_str(&rest[..open - usize::from(image)]);
                out.push_str(&replaced);
            }
            None => out.push_str(&rest[..open + 1 + length]),
        }
        rest = &rest[open + 1 + length..];
    }
    out.push_str(rest);
    out
}

/// What `guide scripts` prints: each script with the first paragraph of
/// its docstring.
fn scripts() -> String {
    let mut out = format!("{SCRIPTS_GOAL}. Each needs Python 3.\n\n");
    for script in &SCRIPTS {
        let docstring = script
            .text
            .find("\"\"\"")
            .map_or("", |at| &script.text[at + 3..]);
        let about = docstring
            .split("\n\n")
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        out.push_str(&format!("{}: {about}\n", script.path));
    }
    out.push_str(&format!(
        "\n`{PROGRAM} guide scripts --write scripts` writes them into ./scripts, where the\n\
         topics run them from, replacing files of the same name.\n"
    ));
    out
}

/// Writes every script into `dir`, replacing files of the same name.
fn write_scripts(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    for script in &SCRIPTS {
        let path = dir.join(file_name(script.path));
        std::fs::write(&path, script.text)
            .with_context(|| format!("writing {}", path.display()))?;
        println!("wrote {}", path.display());
    }
    Ok(())
}

fn names() -> String {
    TOPICS
        .iter()
        .map(|topic| topic.name)
        .chain(["scripts"])
        .collect::<Vec<_>>()
        .join(", ")
}

/// Prints the index or `topic`; `write` writes the scripts into a folder.
pub fn run(topic: Option<&str>, write: Option<&Path>) -> Result<i32> {
    match (topic, write) {
        (Some("scripts"), Some(dir)) => write_scripts(dir)?,
        (_, Some(_)) => bail!("--write goes with `guide scripts`"),
        (None, None) => print!("{}", index()),
        (Some("scripts"), None) => print!("{}", scripts()),
        (Some(name), None) => match find(name) {
            Some(topic) => print!("{}", render(topic)),
            None => bail!("no guide named {name:?}; the guides are {}", names()),
        },
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The skill's files the crate's copy holds, by path under it.
    fn copied() -> Vec<String> {
        fn walk(dir: &Path, under: &str, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                let name = if under.is_empty() {
                    name
                } else {
                    format!("{under}/{name}")
                };
                if path.is_dir() {
                    walk(&path, &name, out);
                } else {
                    out.push(name);
                }
            }
        }
        let mut out = Vec::new();
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("skill"),
            "",
            &mut out,
        );
        out
    }

    #[test]
    fn every_file_of_the_skill_is_reachable_from_the_index() {
        let index = index();
        assert!(index.lines().count() < 60, "{index}");
        assert!(
            index.contains("catchlight-editor-cli guide scripts\n"),
            "{index}"
        );
        let scripts = scripts();
        for file in copied() {
            let reached = TOPICS.iter().any(|topic| {
                topic.path == file
                    && index.contains(&format!("{PROGRAM} guide {}\n", topic.name))
                    && !render(topic).trim().is_empty()
            }) || SCRIPTS
                .iter()
                .any(|script| script.path == file && scripts.contains(&format!("{file}: ")));
            assert!(reached, "{file} is in the skill, but no guide prints it");
        }
        assert!(
            !scripts.contains("# ///"),
            "a script is summed up by its docstring, not its header: {scripts}"
        );
    }

    #[test]
    fn a_topic_goes_by_its_name_its_path_or_its_file_name() {
        for topic in &TOPICS {
            for name in [topic.name, topic.path, file_name(topic.path)] {
                assert_eq!(find(name).map(|t| t.path), Some(topic.path), "{name}");
            }
        }
        let error = run(Some("budget"), None).unwrap_err().to_string();
        assert!(error.contains("author, building"), "{error}");
        assert!(error.ends_with("scripts"), "{error}");
    }

    #[test]
    fn links_to_the_skills_files_name_the_command_that_prints_them() {
        let author = render(find("author").unwrap());
        assert!(author.starts_with("# Author"), "{author}");
        assert!(
            author.contains("building.md (`catchlight-editor-cli guide building`)"),
            "{author}"
        );
        assert!(!author.contains("](references/"), "{author}");
        let playbooks = render(find("playbooks").unwrap());
        assert!(
            playbooks.contains("(Picture: check all --sheet: a cut-off piece boxed at its frame)"),
            "{playbooks}"
        );
        assert!(!playbooks.contains("pictures/"), "{playbooks}");
        let building = render(find("building").unwrap());
        assert!(
            building.contains("[Ming-Image](https://github.com/"),
            "{building}"
        );
        assert!(
            building.contains("python scripts/from_drawing.py"),
            "{building}"
        );
    }

    #[test]
    fn write_puts_every_script_in_the_folder() {
        let dir = std::env::temp_dir().join(format!("guide-scripts-{}", std::process::id()));
        run(Some("scripts"), Some(&dir)).unwrap();
        for script in &SCRIPTS {
            let written = std::fs::read_to_string(dir.join(file_name(script.path))).unwrap();
            assert_eq!(written, script.text);
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(run(Some("author"), Some(&dir)).is_err());
    }

    /// The word after each `program ` in `text`, unless it is a flag or a
    /// path.
    fn named(text: &str, program: &str) -> Vec<String> {
        let mut words = Vec::new();
        for line in text.lines() {
            for (index, _) in line.match_indices(program) {
                if line[..index].ends_with(['-', '/', '@']) {
                    continue;
                }
                let rest = &line[index + program.len()..];
                let word: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                    .collect();
                if !word.is_empty() && !word.starts_with('-') && !rest.starts_with('/') {
                    words.push(word);
                }
            }
        }
        words
    }

    /// Otherwise the guide teaches an agent to fail.
    #[test]
    fn the_guide_names_only_real_commands() {
        let commands = crate::command_names();
        let mut printed = vec![("index", index()), ("scripts", scripts())];
        printed.extend(TOPICS.iter().map(|topic| (topic.name, render(topic))));
        let mut client = 0;
        for (topic, text) in printed {
            for word in named(&text, "catchlight-editor-cli ") {
                client += 1;
                assert!(
                    commands.contains(&word) || word == "help",
                    "guide {topic} names `catchlight-editor-cli {word}`, which is no command"
                );
            }
            for word in named(&text, "catchlight-editor ") {
                assert!(
                    matches!(word.as_str(), "split" | "rig" | "config" | "gc"),
                    "guide {topic} names `catchlight-editor {word}`, which the app has not"
                );
            }
        }
        assert!(client > 10, "only {client} commands in the guide");
    }
}
