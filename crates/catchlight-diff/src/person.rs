//! A diff as the person reviewing reads it: a line per part, control, clip
//! or expression, in an illustrator's words, never an Id or a size. A part
//! the rig keeps in several copies reads as one: `forearm-l front` and
//! `forearm-l pitch back` both under `Left forearm`.

use catchlight_extension_humanoid::names::{param_label, part_label};

use crate::{Change, Diff, Field, Kind, What};

/// Past this many lines the list says how many more there are.
const MOST_LINES: usize = 20;

/// Past this many parts and controls moving differently, as after a
/// re-rig, their movement is one line.
const MOST_MOVING: usize = 6;

/// Words that finish a line on their own, as in `Torso repainted`.
const DONE: &[&str] = &[
    "added",
    "removed",
    "repainted",
    "moved",
    "turned",
    "resized",
    "hidden",
    "shown",
    "renamed",
    "recoloured",
    "joined",
    "regrouped",
];

/// The order phrases about one subject are said in; others follow.
const FIRST: &[&str] = &[
    "added",
    "removed",
    "repainted",
    "shape changed",
    "moved",
    "turned",
    "resized",
    "recoloured",
];

/// What a phrase is about, which orders the lines: how it looks, its
/// tuning, then how it moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Aspect {
    Looks,
    Tuning,
    Moves,
}

/// What one change says.
enum Told {
    /// A phrase about a part, control, clip or expression.
    About(String, String),
    /// A line of its own.
    Alone(&'static str),
}

type Said = Vec<(String, Vec<String>)>;

fn add(said: &mut Said, subject: String, phrase: String) {
    match said.iter_mut().find(|(s, _)| *s == subject) {
        Some((_, phrases)) => {
            if !phrases.contains(&phrase) {
                phrases.push(phrase);
            }
        }
        None => said.push((subject, vec![phrase])),
    }
}

/// Each subject named as another and more, as `Forearm l front` is
/// `Forearm l` and more, said under the shortest such.
fn fold(said: Said) -> Said {
    let names: Vec<String> = said.iter().map(|(s, _)| s.clone()).collect();
    let root = |name: &str| {
        let name = name.to_lowercase();
        names
            .iter()
            .filter(|other| {
                let other = other.to_lowercase();
                name.len() > other.len()
                    && name.starts_with(other.as_str())
                    && name[other.len()..].starts_with(' ')
            })
            .min_by_key(|other| other.len())
            .cloned()
    };
    let mut folded = Said::new();
    for (subject, phrases) in said {
        let into = root(&subject).unwrap_or(subject);
        for phrase in phrases {
            add(&mut folded, into.clone(), phrase);
        }
    }
    folded
}

impl Diff {
    /// Lines such as `Jacket lapels repainted`, `Arms: shape changed` or
    /// `Hair swing: livelier → looser`: one per part, control, clip or
    /// expression, how they look first, then their tuning, then how they
    /// move; at most twenty.
    #[must_use]
    pub fn for_person(&self) -> Vec<String> {
        self.told(|_| true)
    }

    /// [`Self::for_person`] across a rebuild, as [`Self::rebuilt_summary`]
    /// tells it: `what` was rebuilt, said once, then only what a person
    /// sees or chose of it: parts repainted, tuning, expressions and mouth
    /// shapes.
    #[must_use]
    pub fn rebuilt_for_person(&self, what: &str) -> Vec<String> {
        let mut lines = vec![capitalized(what)];
        lines.extend(self.told(|change| {
            matches!(
                change.kind,
                Kind::Texture | Kind::Tuning | Kind::Expression | Kind::Viseme
            )
        }));
        lines
    }

    fn told(&self, keep: impl Fn(&Change) -> bool) -> Vec<String> {
        let (mut looks, mut tuning, mut moves) = (Said::new(), Said::new(), Said::new());
        let mut alone: Vec<&'static str> = Vec::new();
        for change in &self.changes {
            if !keep(change) || self.said_by_items(change) {
                continue;
            }
            for told in tell(change) {
                match told {
                    Told::About(subject, phrase) => {
                        let into = match aspect(change.kind, &phrase) {
                            Aspect::Looks => &mut looks,
                            Aspect::Tuning => &mut tuning,
                            Aspect::Moves => &mut moves,
                        };
                        add(into, subject, phrase);
                    }
                    Told::Alone(line) => {
                        if !alone.contains(&line) {
                            alone.push(line);
                        }
                    }
                }
            }
        }
        let moves = fold(moves);
        let mut lines: Vec<String> = fold(looks)
            .into_iter()
            .chain(tuning)
            .map(|(subject, phrases)| line(&subject, phrases))
            .collect();
        if moves.len() > MOST_MOVING {
            lines.push(format!(
                "Movement reworked on {} parts and controls",
                moves.len()
            ));
        } else {
            lines.extend(moves.into_iter().map(|(s, phrases)| line(&s, phrases)));
        }
        lines.extend(alone.into_iter().map(str::to_owned));
        if lines.len() > MOST_LINES {
            let more = lines.len() - (MOST_LINES - 1);
            lines.truncate(MOST_LINES - 1);
            lines.push(format!("and {more} more"));
        }
        lines
    }
}

fn aspect(kind: Kind, phrase: &str) -> Aspect {
    match kind {
        Kind::Tuning => Aspect::Tuning,
        Kind::Binding | Kind::Weld | Kind::Param | Kind::MotionResponse => Aspect::Moves,
        _ if phrase == "movement changed" => Aspect::Moves,
        _ => Aspect::Looks,
    }
}

/// `Torso repainted and moved`, or `Hair: swings slower, settles sooner`.
fn line(subject: &str, mut phrases: Vec<String>) -> String {
    for whole in ["added", "removed"] {
        if phrases.iter().any(|p| p == whole) {
            phrases = vec![whole.to_owned()];
        }
    }
    phrases.sort_by_key(|p| FIRST.iter().position(|f| f == p).unwrap_or(FIRST.len()));
    if phrases.iter().all(|p| DONE.contains(&p.as_str())) {
        let said = match phrases.as_slice() {
            [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => phrases.join(""),
        };
        format!("{subject} {said}")
    } else {
        format!("{subject}: {}", phrases.join(", "))
    }
}

fn tell(change: &Change) -> Vec<Told> {
    let about = |phrase: &str| vec![Told::About(subject(change), phrase.to_owned())];
    match (change.what, change.kind) {
        (What::Reordered, kind) => vec![Told::Alone(match kind {
            Kind::Node | Kind::Mesh | Kind::MotionResponse => "Layer order changed",
            Kind::Param => "Control order changed",
            Kind::Animation => "Clip order changed",
            Kind::Expression | Kind::Viseme => "Expression order changed",
            _ => "Order changed",
        })],
        (_, Kind::Model) => vec![Told::Alone("Other changes")],
        (_, Kind::Extension) => vec![Told::Alone("Other settings changed")],
        (What::Added | What::Removed | What::Changed, Kind::Texture) => about("repainted"),
        (What::Added | What::Removed | What::Changed, Kind::Binding) => about("movement changed"),
        (What::Added, Kind::Weld) => about("joined"),
        (What::Removed, Kind::Weld) => about("no longer joined"),
        (What::Added, Kind::Param) => about("control added"),
        (What::Removed, Kind::Param) => about("control removed"),
        (What::Added, _) => about("added"),
        (What::Removed, _) => about("removed"),
        (What::Changed, Kind::Mesh) => about("shape changed"),
        (What::Changed, Kind::Weld) => about("join changed"),
        (What::Changed, Kind::Animation | Kind::Expression | Kind::Viseme) => about("changed"),
        (What::Changed, _) if change.fields.is_empty() => about("changed"),
        (What::Changed, kind) => change
            .fields
            .iter()
            .filter_map(|field| Some(Told::About(subject(change), phrase(kind, field)?)))
            .collect(),
    }
}

/// What a person calls the item, as a line starts: `Front hair`,
/// `Clip “idle”`.
fn subject(change: &Change) -> String {
    let named = change
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty());
    let key = change.item.as_deref().unwrap_or_default();
    match change.kind {
        Kind::Animation => format!("Clip “{key}”"),
        Kind::Expression => format!("Expression “{key}”"),
        Kind::Viseme => format!("Mouth shape “{key}”"),
        Kind::Texture => named.map_or_else(|| "Other artwork".to_owned(), part_label),
        Kind::Param => named.map_or_else(|| "A control".to_owned(), param_label),
        Kind::Tuning => named.map_or_else(|| "A setting".to_owned(), capitalized),
        _ => named.map_or_else(|| "A part".to_owned(), part_label),
    }
}

/// A tuning control's name or a rebuild, already in words, as a line
/// starts.
fn capitalized(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// What a changed field says; `None` for what a person would not see,
/// such as a tuning control's options or a value that reads the same.
fn phrase(kind: Kind, field: &Field) -> Option<String> {
    let name = field.name.as_str();
    let rose = match (
        number(field.before.as_deref()),
        number(field.after.as_deref()),
    ) {
        (Some(before), Some(after)) if after > before => Some(true),
        (Some(before), Some(after)) if after < before => Some(false),
        _ => None,
    };
    let text = match (kind, name) {
        (Kind::Tuning, "value") => {
            let shown = |value: Option<&str>| crate::summary::rounded(&unquoted(value), 0);
            let (was, is) = (
                shown(field.before.as_deref()),
                shown(field.after.as_deref()),
            );
            return (was != is).then(|| format!("{was} → {is}"));
        }
        (Kind::Tuning, _) => return None,
        (Kind::Param, "min" | "max") => "range changed",
        (Kind::Param, "default") => "rest value changed",
        (Kind::MotionResponse, "period_s") => match rose {
            Some(true) => "swings slower",
            Some(false) => "swings faster",
            None => "swing changed",
        },
        (Kind::MotionResponse, "damping_ratio") => match rose {
            Some(true) => "settles sooner",
            Some(false) => "swings on longer",
            None => "swing changed",
        },
        (Kind::MotionResponse, "inputs" | "output_param") => "swing changed",
        (_, "enabled") => match field.after.as_deref() {
            Some("false") => "hidden",
            Some("true") => "shown",
            _ => "changed",
        },
        (_, "albedo") => "repainted",
        (_, "name") => "renamed",
        (_, "parent") => "regrouped",
        (_, "opacity") => "opacity changed",
        (_, "z_order") => "layer order changed",
        (_, "blend_mode") => "blend changed",
        (_, "masks" | "mask_threshold") => "clipping changed",
        (_, "slots") => "shape changed",
        (_, field) if field.starts_with("translation.") => "moved",
        (_, field) if field.starts_with("rotation.") => "turned",
        (_, field) if field.starts_with("scale.") => "resized",
        (_, field) if field.starts_with("tint.") || field.starts_with("screen_tint.") => {
            "recoloured"
        }
        (_, field) if field.starts_with("mesh.") => "shape changed",
        _ => "changed",
    };
    Some(text.to_owned())
}

fn number(value: Option<&str>) -> Option<f64> {
    value?.parse().ok()
}

/// A tuning value as a person reads it: a choice without its quotes.
fn unquoted(value: Option<&str>) -> String {
    let value = value.unwrap_or("none");
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value)
        .to_owned()
}
