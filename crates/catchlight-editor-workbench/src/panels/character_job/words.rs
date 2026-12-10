//! What the panel says: titles, the services' problems in plain words, the
//! keys' wording, prices and times.

use std::time::{Duration, SystemTime};

use catchlight_editor_protocol::{ErrorCode, ExpressionArtKind, ImageService};
use catchlight_editor_server::Unit;
use catchlight_editor_server::character_job::{
    CLOSED_EYES, DRAWING, HEAD, HEAD_GRAPH, LAYER_INFO, LAYERS, MOUTH_SHEET, VersionOrigin,
};

/// Rough prices of Gemini's requests in US dollars, measured in December
/// 2026: one of the split's two requests, and one picture.
pub const SPLIT_REQUEST_PRICE: f64 = 0.48;
pub const PICTURE_PRICE: f64 = 0.08;

pub const IMAGES: &[&str] = &["png", "jpg", "jpeg", "webp"];
pub const PNG: &[&str] = &["png"];
pub const JSON: &[&str] = &["json"];
pub const PSD: &[&str] = &["psd"];

pub const fn service_name(service: ImageService) -> &'static str {
    match service {
        ImageService::OpenAi => "OpenAI",
        ImageService::Gemini => "Gemini",
    }
}

pub const fn picture_title(kind: ExpressionArtKind) -> &'static str {
    match kind {
        ExpressionArtKind::MouthSheet => "Mouth shapes",
        ExpressionArtKind::ClosedEyes => "Closed eyes",
        ExpressionArtKind::HeadGraph => "Head turns",
    }
}

pub const fn unit_title(unit: Unit) -> &'static str {
    match unit {
        Unit::Body => "Body layers",
        Unit::Face => "Face layers",
        Unit::MouthSheet => picture_title(ExpressionArtKind::MouthSheet),
        Unit::ClosedEyes => picture_title(ExpressionArtKind::ClosedEyes),
        Unit::HeadGraph => picture_title(ExpressionArtKind::HeadGraph),
    }
}

/// What a unit makes, for its row in the generation list.
pub const fn unit_makes(unit: Unit) -> &'static str {
    match unit {
        Unit::Body => "Hair, clothes, arms and legs as separate parts.",
        Unit::Face => {
            "Eyes, brows, nose and mouth as separate parts, then all the layers put together."
        }
        Unit::MouthSheet => "Nine mouths, so the character can talk and smile.",
        Unit::ClosedEyes => "So the character can blink.",
        Unit::HeadGraph => {
            "The head drawn from nine angles, so turning and nodding match your art."
        }
    }
}

/// What the service is doing while the unit runs.
pub fn unit_doing(unit: Unit, service: ImageService) -> String {
    let name = service_name(service);
    match unit {
        Unit::Body => {
            format!("{name} is drawing the hair, clothes, arms and legs as separate parts.")
        }
        Unit::Face => {
            format!("{name} is drawing the eyes, brows, nose and mouth as separate parts.")
        }
        _ => format!("{name} is drawing it."),
    }
}

/// How long the unit usually takes. Pictures are drawn in parallel.
pub const fn expected(unit: Unit) -> Duration {
    Duration::from_secs(match unit {
        Unit::Body => 135,
        Unit::Face => 70,
        Unit::MouthSheet | Unit::ClosedEyes | Unit::HeadGraph => 45,
    })
}

/// A file's title, for its row and its preview.
pub fn file_title(key: &str) -> String {
    match key {
        DRAWING => "Drawing".to_owned(),
        LAYERS => "Layers".to_owned(),
        LAYER_INFO => "Info".to_owned(),
        HEAD => "Head cut-out".to_owned(),
        MOUTH_SHEET => picture_title(ExpressionArtKind::MouthSheet).to_owned(),
        CLOSED_EYES => picture_title(ExpressionArtKind::ClosedEyes).to_owned(),
        HEAD_GRAPH => picture_title(ExpressionArtKind::HeadGraph).to_owned(),
        key => key.strip_prefix(LAYERS).unwrap_or(key).to_owned(),
    }
}

/// The file a saved copy is offered as.
pub fn save_name(key: &str) -> String {
    match key {
        DRAWING => "drawing.png".to_owned(),
        LAYER_INFO => "info.json".to_owned(),
        HEAD => "head.png".to_owned(),
        MOUTH_SHEET => "mouth-shapes.png".to_owned(),
        CLOSED_EYES => "closed-eyes.png".to_owned(),
        HEAD_GRAPH => "head-turns.png".to_owned(),
        key => format!("{}.png", key.strip_prefix(LAYERS).unwrap_or(key)),
    }
}

/// The job's name as a zip file's, without what file systems refuse.
pub fn export_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Windows drops a trailing dot or space from a file name.
    let name = name.trim().trim_end_matches(['.', ' ']);
    if name.is_empty() {
        "character.zip".to_owned()
    } else {
        format!("{name}.zip")
    }
}

/// What may be dropped or chosen for the file, as a hint.
pub fn accepts(key: &str) -> &'static str {
    match key {
        DRAWING => "PNG, JPG or WebP: one character, standing, whole body, on a plain background",
        LAYERS => "A colour PSD, or a folder of PNGs with info.json",
        LAYER_INFO => "See-through's info.json, on the layers' canvas",
        HEAD => "See-through's head.png",
        MOUTH_SHEET | CLOSED_EYES | HEAD_GRAPH => "PNG, JPG or WebP",
        _ => "A PNG as large as the canvas, or as the layer's own box",
    }
}

pub fn extensions(key: &str) -> &'static [&'static str] {
    match key {
        LAYER_INFO => JSON,
        DRAWING | MOUTH_SHEET | CLOSED_EYES | HEAD_GRAPH => IMAGES,
        _ => PNG,
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub fn minutes(seconds: u64) -> u64 {
    seconds.div_ceil(60).max(1)
}

/// "about 3 minutes", or "less than a minute".
pub fn minutes_left(seconds: u64) -> String {
    if seconds < 60 {
        "less than a minute".to_owned()
    } else {
        let n = usize::try_from(minutes(seconds)).unwrap_or(usize::MAX);
        format!("about {}", plural(n, "minute", "minutes"))
    }
}

/// "a, b and c".
pub fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// How long ago `at` was, from `now`.
pub fn ago(at: SystemTime, now: SystemTime) -> String {
    let seconds = now.duration_since(at).unwrap_or_default().as_secs();
    let n = |unit: u64| usize::try_from(seconds / unit).unwrap_or(usize::MAX);
    match seconds {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} ago", plural(n(60), "minute", "minutes")),
        3600..86_400 => format!("{} ago", plural(n(3600), "hour", "hours")),
        _ => date(at),
    }
}

/// `at` as a day in UTC: "9 Dec 2026".
pub fn date(at: SystemTime) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let seconds = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    // Howard Hinnant's days-to-civil, in the proleptic Gregorian calendar.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let name = usize::try_from(month - 1).map_or("", |at| MONTHS[at]);
    format!("{day} {name} {year}")
}

/// Where a version or a layer set came from, and when.
pub fn origin(origin: &VersionOrigin, at: SystemTime, now: SystemTime) -> String {
    format!("{} · {}", source(origin, usize::MAX), ago(at, now))
}

/// Where a version came from, without when: "From girl.png", "Generated
/// by Gemini (model)". A file name over `room` characters loses its
/// middle, so both its start and its extension show.
pub fn source(origin: &VersionOrigin, room: usize) -> String {
    match origin {
        VersionOrigin::Generated { service, model, .. } if model.is_empty() => {
            format!("Generated by {}", service_name(*service))
        }
        VersionOrigin::Generated { service, model, .. } => {
            format!("Generated by {} ({model})", service_name(*service))
        }
        VersionOrigin::Given { file_name } => {
            let name = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
            format!("From {}", middle_cut(name, room))
        }
    }
}

fn middle_cut(text: &str, room: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= room || room < 5 {
        return text.to_owned();
    }
    let tail = (room - 1) / 2;
    let head = room - 1 - tail;
    let mut cut: String = chars[..head].iter().collect();
    cut.push('…');
    cut.extend(&chars[chars.len() - tail..]);
    cut
}

/// What went wrong with a unit, in plain words, with the service's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub title: String,
    /// A page that fixes it, as its label and address.
    pub link: Option<(&'static str, &'static str)>,
    /// What the service or the editor said.
    pub said: String,
    pub code: ErrorCode,
}

/// The editor keeps this before a reason an image service gave that is
/// none of the kinds it has a code for.
const SERVICE_SAID: &str = "the image edit failed: ";

impl Problem {
    #[must_use]
    pub fn of(unit: Unit, service: ImageService, code: ErrorCode, message: &str) -> Self {
        let name = service_name(service);
        let from_service = matches!(
            code,
            ErrorCode::ImageKey | ErrorCode::ImageCredit | ErrorCode::ImageBusy
        );
        let (title, link) = match code {
            ErrorCode::ImageKey => (format!("{name} did not accept the key."), None),
            ErrorCode::ImageCredit => (
                format!("Your {name} account is out of credit."),
                Some(match service {
                    ImageService::Gemini => (
                        "Open billing in Google AI Studio ↗",
                        "https://aistudio.google.com/",
                    ),
                    ImageService::OpenAi => (
                        "Open billing at OpenAI ↗",
                        "https://platform.openai.com/settings/organization/billing",
                    ),
                }),
            ),
            ErrorCode::ImageBusy => (format!("{name} is busy right now."), None),
            _ => (format!("{} did not finish.", unit_title(unit)), None),
        };
        let message = message.trim();
        let said = match message.strip_prefix(SERVICE_SAID) {
            Some(said) => Some(said),
            None if from_service => Some(message),
            None => None,
        };
        let said = said.map_or_else(
            || message.to_owned(),
            |said| {
                let (said, status) = split_status(said);
                let status = status.map_or_else(String::new, |s| format!(" ({s})"));
                format!("{name} said: “{said}”{status}")
            },
        );
        Self {
            title,
            link,
            said,
            code,
        }
    }
}

/// `text` without the " (status 402)" a refusal ends with.
fn split_status(text: &str) -> (&str, Option<&str>) {
    if let Some(open) = text.rfind(" (status ")
        && let Some(status) = text[open + 9..].strip_suffix(')')
        && !status.is_empty()
        && status.bytes().all(|b| b.is_ascii_digit())
    {
        return (&text[..open], Some(status));
    }
    (text, None)
}

pub struct KeyText {
    pub connect: &'static str,
    pub placeholder: &'static str,
    pub link: (&'static str, &'static str),
    pub place: &'static str,
}

pub const fn key_text(service: ImageService) -> KeyText {
    match service {
        ImageService::Gemini => KeyText {
            connect: "Catchlight uses Google's Gemini image model to split and draw your \
                      character. Paste an API key from Google AI Studio.",
            placeholder: "AIza…",
            link: (
                "Get a key at aistudio.google.com/apikey ↗",
                "https://aistudio.google.com/apikey",
            ),
            place: "Kept in your user settings on this computer, sent only to Google.",
        },
        ImageService::OpenAi => KeyText {
            connect: "Catchlight uses OpenAI's image model to draw your character's pictures. \
                      Paste an API key from the OpenAI platform.",
            placeholder: "sk-…",
            link: (
                "Get a key at platform.openai.com/api-keys ↗",
                "https://platform.openai.com/api-keys",
            ),
            place: "Kept in your user settings on this computer, sent only to OpenAI.",
        },
    }
}

/// `message` with every trace of `secret` taken out.
pub fn redact(message: &str, secret: &str) -> String {
    let secret = secret.trim();
    if secret.is_empty() {
        message.to_owned()
    } else {
        message.replace(secret, "…")
    }
}

/// The rig's warning when the head turns could not be read.
pub fn about_head(warning: &str) -> bool {
    warning.contains("head graph")
}

pub const HEAD_UNREAD: &str = "The head turns could not be read, so the head uses standard motion.";

/// The prompt affordance on a unit's row, as the job sends the default or
/// its own.
pub const PROMPT: &str = "Prompt";
pub const EDITED_PROMPT: &str = "Edited prompt";
pub const SAVE_PROMPT: &str = "Save";
pub const RESET_PROMPT: &str = "Reset to default";
pub const PROMPT_UNCHANGED: &str = "Nothing changed yet.";
pub const PROMPT_IS_DEFAULT: &str = "This is already the default prompt.";
pub const PROMPT_WHILE_GENERATING: &str =
    "The prompts cannot change while this character is generating.";

pub const READY_IN_ITS_TAB: &str = "The character is ready in its own tab.";

/// The guidance once a character is made, as the import gave it.
pub fn ready(name: &str, talks: bool) -> String {
    let next = if talks {
        "Next: move the sliders in Params, under the character, to pose it, then open \
         Expressions beside it to try the mouths."
    } else {
        "Next: move the sliders in Params, under the character, to pose it."
    };
    format!("{name} is open in a new tab but not saved yet. Save it to keep it. {next}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_file_name_keeps_its_start_and_its_extension() {
        let given = |name: &str| VersionOrigin::Given {
            file_name: name.to_owned(),
        };
        assert_eq!(source(&given("girl.png"), 26), "From girl.png");
        let cut = source(&given("dir/mouth-sheet-redder-final-version-3.png"), 26);
        assert_eq!(cut, "From mouth-sheet-r…ersion-3.png");
        assert_eq!(cut.chars().count(), "From ".len() + 26);
    }

    #[test]
    fn an_export_is_named_after_its_job_as_any_file_system_takes_it() {
        assert_eq!(export_name("Mira"), "Mira.zip");
        assert_eq!(export_name("a/b: c?. "), "a_b_ c_.zip");
        assert_eq!(export_name(" ... "), "character.zip");
    }

    #[test]
    fn a_problem_names_what_failed_in_plain_words() {
        let problem = Problem::of(
            Unit::Face,
            ImageService::Gemini,
            ErrorCode::ImageCredit,
            "Your prepayment credits are depleted. (status 402)",
        );
        assert_eq!(problem.title, "Your Gemini account is out of credit.");
        assert_eq!(
            problem.said,
            "Gemini said: “Your prepayment credits are depleted.” (402)"
        );
        assert_eq!(problem.link.unwrap().1, "https://aistudio.google.com/");
        let other = Problem::of(
            Unit::MouthSheet,
            ImageService::OpenAi,
            ErrorCode::BadRequest,
            "this character has no mouth to draw from",
        );
        assert_eq!(other.title, "Mouth shapes did not finish.");
        assert_eq!(other.said, "this character has no mouth to draw from");
    }

    #[test]
    fn times_read_in_words() {
        let now = SystemTime::now();
        assert_eq!(ago(now, now), "just now");
        assert_eq!(ago(now - Duration::from_secs(150), now), "2 minutes ago");
        assert_eq!(ago(now - Duration::from_secs(7200), now), "2 hours ago");
        let day = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_774_400);
        assert_eq!(date(day), "9 Dec 2026");
        assert_eq!(
            ago(day, day + Duration::from_secs(3 * 86_400)),
            "9 Dec 2026"
        );
        assert_eq!(date(SystemTime::UNIX_EPOCH), "1 Jan 1970");
        assert_eq!(minutes_left(30), "less than a minute");
        assert_eq!(minutes_left(130), "about 3 minutes");
        let names = ["a".to_owned(), "b".to_owned(), "c".to_owned()];
        assert_eq!(listed(&names), "a, b and c");
    }
}
