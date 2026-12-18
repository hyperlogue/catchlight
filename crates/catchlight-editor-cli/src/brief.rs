//! `brief`: what the person asks of a character, kept with its review, and
//! the question an agent asks when a run needs more than its budget; and
//! `taste`, the person's own note on what they like.

use std::fmt::Write as _;

use super::*;
use crate::args::wire_enum;

#[derive(clap::Args)]
pub struct BriefArgs {
    /// The name the person sees on a question you open; as for `review`.
    #[arg(long, global = true, env = "CATCHLIGHT_AGENT")]
    name: Option<String>,
    #[command(subcommand)]
    action: BriefCmd,
}

#[derive(Subcommand)]
enum BriefCmd {
    /// Print the brief: the art, the person's words, what the character is
    /// for and the budget of paid image requests, with what is spent.
    Get,
    /// Change the brief; what is not given stays. The budget is the
    /// person's: set it only to the number they give you.
    Set {
        /// The art handed over: the character job's `drawing` or `layers/`,
        /// as `drawing@2` or `layers/@1` for one that is not current.
        #[arg(long, value_name = "KEY[@VERSION]")]
        art: Option<String>,
        /// A few words on the character, such as "shy, lively hair".
        #[arg(long)]
        words: Option<String>,
        /// What the character is for: streaming, game, video or other.
        #[arg(long = "for", value_name = "USE", value_parser = wire_enum::<CharacterUse>)]
        purpose: Option<CharacterUse>,
        /// The most paid image requests the character's job may make, all
        /// runs together; 0 allows none.
        #[arg(long, value_name = "N")]
        budget: Option<u32>,
    },
    /// Open a question on the model asking the person to raise the budget,
    /// with what a run of the whole job would ask for and cost. Run it after
    /// a run is refused with `over_budget`.
    AskBudget {
        /// More to say, put before the options.
        #[arg(short = 'm', long = "message")]
        message: Option<String>,
        /// Repeating the command with the same key opens nothing twice.
        #[arg(long, value_name = "KEY")]
        key: Option<String>,
        /// Print the question and open nothing.
        #[arg(long)]
        print: bool,
    },
}

#[derive(Subcommand)]
pub enum TasteCmd {
    /// Print the person's taste note. Read it at the start of every
    /// character.
    Get,
    /// Replace the note with TEXT, or with a file's text by `--file`; a
    /// blank one clears it. Only when the person asks you to.
    Set {
        #[arg(required_unless_present = "file", conflicts_with = "file")]
        text: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Add LINE to the end of the note, once the person agreed to it.
    Add { line: String },
}

/// `KEY[@VERSION]`.
fn art_of(text: &str) -> Result<(String, Option<u32>)> {
    match text.rsplit_once('@') {
        Some((key, version)) => {
            let version = version
                .parse()
                .map_err(|_| anyhow!("--art {text:?}: the version after @ is a number"))?;
            Ok((key.to_owned(), Some(version)))
        }
        None => Ok((text.to_owned(), None)),
    }
}

const fn unit_words(unit: JobUnit) -> &'static str {
    match unit {
        JobUnit::Body => "the body layers",
        JobUnit::Face => "the face layers",
        JobUnit::MouthSheet => "the mouth shapes",
        JobUnit::ClosedEyes => "the closed eyes",
        JobUnit::HeadGraph => "the head graph",
    }
}

const fn service_words(service: ImageService) -> &'static str {
    match service {
        ImageService::Gemini => "Gemini",
        ImageService::OpenAi => "OpenAI",
    }
}

fn requests(count: u32) -> String {
    match count {
        1 => "1 paid image request".into(),
        n => format!("{n} paid image requests"),
    }
}

/// The question asking the person to raise the budget so the whole job
/// can run, with the estimate and what else can be done.
fn question(brief: &BriefInfo, plan: &JobPlanInfo, more: Option<&str>) -> Result<String> {
    if let Some(why) = &plan.unavailable {
        bail!("a run of the whole job asks for nothing now: {why}");
    }
    let paid: Vec<String> = plan
        .units
        .iter()
        .filter(|unit| unit.paid)
        .map(|unit| {
            format!(
                "{} ({})",
                unit_words(unit.unit),
                service_words(unit.service)
            )
        })
        .collect();
    if paid.is_empty() {
        bail!("a run of the whole job pays for nothing now, so the budget holds it");
    }
    let price = match plan.unpriced {
        0 => format!("about ${:.2}", plan.usd),
        n => format!("about ${:.2}, and {n} of unknown price", plan.usd),
    };
    let left = brief.left();
    let mut text = String::new();
    if let Some(more) = more.map(str::trim).filter(|more| !more.is_empty()) {
        let _ = write!(text, "{more}\n\n");
    }
    let _ = write!(
        text,
        "Making this character needs {} for {}: {price}. The brief's budget is {} with {} \
         spent, so {} {} left.\n\nWhich should I do?\nA · Raise the budget to {} in the \
         brief, and I run them.\nB · Keep the budget. I go on with what the job holds, and \
         you can give me those pictures as files instead.",
        requests(plan.requests),
        paid.join(", "),
        requests(brief.budget),
        brief.spent,
        left,
        if left == 1 { "is" } else { "are" },
        brief.spent.saturating_add(plan.requests),
    );
    Ok(text)
}

fn ask(cli: &Cli, args: &BriefArgs, stream: &mut transport::Transport) -> Result<i32> {
    let BriefCmd::AskBudget {
        message,
        key,
        print,
    } = &args.action
    else {
        bail!("not a question");
    };
    let session = resolve_session(cli)?;
    let mut call = |command| stream.call(Request::new(1, command), serde_json::Map::new());
    let brief = match call(Command::BriefGet { session })? {
        Reply::Ok {
            body: ResponseBody::Brief { brief: Some(brief) },
            ..
        } => brief,
        Reply::Ok { .. } => bail!("the session has no brief, so no budget holds its runs"),
        other => {
            print_reply(cli, &other);
            return Ok(1);
        }
    };
    let job = match call(Command::CharacterJobGet { session })? {
        Reply::Ok {
            body: ResponseBody::CharacterJob { job: Some(job) },
            ..
        } => job,
        Reply::Ok { .. } => bail!("the session has no character job to run"),
        other => {
            print_reply(cli, &other);
            return Ok(1);
        }
    };
    let body = question(&brief, &job.whole, message.as_deref())?;
    if *print {
        println!("{body}");
        return Ok(0);
    }
    let who = review::agent(args.name.as_deref());
    let reply = call(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: ReviewAuthor::Agent {
            id: who.id,
            name: who.name,
        },
        body,
        pose: Vec::new(),
        images: Vec::new(),
        key: key.clone(),
        version: None,
        place: None,
        options: Vec::new(),
    })?;
    print_reply(cli, &reply);
    Ok(i32::from(matches!(reply, Reply::Err { .. })))
}

pub fn run(cli: &Cli, args: &BriefArgs, stream: &mut transport::Transport) -> Result<i32> {
    let session = resolve_session(cli)?;
    let command = match &args.action {
        BriefCmd::Get => Command::BriefGet { session },
        BriefCmd::Set {
            art,
            words,
            purpose,
            budget,
        } => {
            let (art, art_version) = match art {
                Some(art) => {
                    let (key, version) = art_of(art)?;
                    (Some(key), version)
                }
                None => (None, None),
            };
            Command::BriefSet {
                session,
                art,
                art_version,
                words: words.clone(),
                purpose: *purpose,
                budget: *budget,
            }
        }
        BriefCmd::AskBudget { .. } => return ask(cli, args, stream),
    };
    let reply = stream.call(Request::new(1, command), serde_json::Map::new())?;
    print_reply(cli, &reply);
    Ok(i32::from(matches!(reply, Reply::Err { .. })))
}

pub fn taste(cli: &Cli, action: &TasteCmd, stream: &mut transport::Transport) -> Result<i32> {
    let command = match action {
        TasteCmd::Get => Command::TasteGet,
        TasteCmd::Set { text, file } => {
            let note = match (text, file) {
                (Some(text), _) => text.clone(),
                (None, Some(file)) => std::fs::read_to_string(file)
                    .with_context(|| format!("reading {}", file.display()))?,
                (None, None) => bail!("give the note, or --file"),
            };
            Command::TasteSet { note }
        }
        TasteCmd::Add { line } => Command::TasteAdd { line: line.clone() },
    };
    let reply = stream.call(Request::new(1, command), serde_json::Map::new())?;
    print_reply(cli, &reply);
    Ok(i32::from(matches!(reply, Reply::Err { .. })))
}

/// A brief or a taste note as text.
pub fn describe(body: &ResponseBody) -> String {
    match body {
        ResponseBody::Brief { brief: None } => {
            "(no brief: the person has not briefed this character)\n".into()
        }
        ResponseBody::Brief { brief: Some(brief) } => {
            let mut out = String::new();
            let art = brief.art.as_ref().map_or_else(
                || "none named".to_owned(),
                |art| {
                    let name = brief
                        .art_name
                        .as_ref()
                        .map_or_else(String::new, |name| format!(", given as {name}"));
                    if art.key == "drawing" {
                        format!("drawing version {}{name}", art.version)
                    } else {
                        format!("layer set {}{name}", art.version)
                    }
                },
            );
            let _ = writeln!(out, "art: {art}");
            let words = if brief.words.is_empty() {
                "(none)"
            } else {
                brief.words.as_str()
            };
            let _ = writeln!(out, "words: {words}");
            let purpose = brief.purpose.map_or("not said", CharacterUse::name);
            let _ = writeln!(out, "for: {purpose}");
            let _ = writeln!(
                out,
                "budget: {}, {} spent, {} left",
                requests(brief.budget),
                brief.spent,
                brief.left()
            );
            out
        }
        ResponseBody::Taste { note } if note.trim().is_empty() => "(no taste note yet)\n".into(),
        ResponseBody::Taste { note } => format!("{note}\n"),
        other => serde_json::to_string_pretty(other).unwrap_or_default() + "\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brief(budget: u32, spent: u32) -> BriefInfo {
        BriefInfo {
            art: None,
            art_name: None,
            words: "shy".into(),
            purpose: Some(CharacterUse::Streaming),
            budget,
            spent,
            changed: 0,
        }
    }

    fn plan(units: &[(JobUnit, bool)]) -> JobPlanInfo {
        JobPlanInfo {
            units: units
                .iter()
                .map(|&(unit, paid)| JobPlannedUnit {
                    unit,
                    service: ImageService::Gemini,
                    paid,
                })
                .collect(),
            requests: u32::try_from(units.iter().filter(|(_, paid)| *paid).count()).unwrap(),
            usd: 0.39,
            unpriced: 0,
            seconds: 300,
            unavailable: None,
        }
    }

    #[test]
    fn the_question_carries_the_estimate_and_the_options() {
        let text = question(
            &brief(0, 0),
            &plan(&[(JobUnit::MouthSheet, true), (JobUnit::ClosedEyes, true)]),
            Some("The layers are in."),
        )
        .unwrap();
        assert!(text.starts_with("The layers are in.\n\n"), "{text}");
        assert!(
            text.contains("needs 2 paid image requests for the mouth shapes (Gemini), the closed eyes (Gemini): about $0.39"),
            "{text}"
        );
        assert!(
            text.contains("budget is 0 paid image requests with 0 spent, so 0 are left"),
            "{text}"
        );
        assert!(text.contains("A · Raise the budget to 2"), "{text}");
        assert!(text.contains("B · Keep the budget."), "{text}");
    }

    #[test]
    fn nothing_to_pay_for_asks_nothing() {
        assert!(question(&brief(0, 0), &plan(&[(JobUnit::Face, false)]), None).is_err());
        let mut nothing = plan(&[]);
        nothing.unavailable = Some("Nothing is missing".into());
        assert!(question(&brief(0, 0), &nothing, None).is_err());
    }

    #[test]
    fn art_takes_a_version_after_an_at() {
        assert_eq!(art_of("drawing").unwrap(), ("drawing".into(), None));
        assert_eq!(art_of("layers/@3").unwrap(), ("layers/".into(), Some(3)));
        assert!(art_of("drawing@x").is_err());
    }
}
