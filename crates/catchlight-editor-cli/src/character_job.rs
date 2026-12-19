//! `character-job`: the session's character job, as the Editor's
//! **New Character from Drawing** panel runs it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};

use super::*;
use crate::args::wire_enum;

#[derive(Subcommand)]
pub enum JobCmd {
    /// Print the job: its files and versions, layer sets, units and what a
    /// run of the whole job asks for, the latest run, rig settings and
    /// what has been spent. Paid image-model keys are only said to be set.
    Get {
        /// Print every rig tuning key instead: its value, default, range
        /// and what it does.
        #[arg(long)]
        tuning: bool,
    },
    /// Start the session's job from a drawing, from layers (a PSD, a
    /// See-through folder or a layer folder), or from nothing. The session
    /// must be kept in a `.clp` project before anything is generated.
    Create {
        /// The drawing to split, or the original drawing of the layers.
        #[arg(long)]
        drawing: Option<PathBuf>,
        /// A colour PSD, a folder of a See-through export, or a layer
        /// folder as `catchlight-editor rig` reads it: `layers.json`, its
        /// drawing and the PNGs it names, rigged as that command rigs it.
        #[arg(long)]
        layers: Option<PathBuf>,
        /// Where they came from, as the versions list says.
        #[arg(long = "file-name")]
        file_name: Option<String>,
    },
    /// Change rig settings, services, prompts and the units the whole job
    /// runs. Everything given is checked before anything changes.
    Set {
        /// `on|off`: put the blush on layers of its own, which the `blush`
        /// param fades in. On by default.
        #[arg(long, value_parser = parse_switch)]
        blush: Option<bool>,
        /// `on|off`: shade the face under the front hair. On by default.
        #[arg(long = "hair-shadow", value_parser = parse_switch)]
        hair_shadow: Option<bool>,
        /// `on|off`: shade each garment where another overlaps it. On by
        /// default.
        #[arg(long = "clothing-shadows", value_parser = parse_switch)]
        clothing_shadows: Option<bool>,
        /// `on|off`: simulate the hair while rigging, to keep its swing from
        /// folding the artwork. On by default.
        #[arg(long = "tune-hair", value_parser = parse_switch)]
        tune_hair: Option<bool>,
        /// Set a rig tuning value: `KEY=VALUE`, or `KEY=default` to drop it
        /// (repeatable). `get --tuning` lists every key with its range and
        /// what it does.
        #[arg(long = "tune")]
        tune: Vec<String>,
        /// Drop every tuning value first.
        #[arg(long = "reset-tuning")]
        reset_tuning: bool,
        /// The service that draws a picture: `UNIT=gemini|openai|default`
        /// (repeatable). The layers are always split by Gemini.
        #[arg(long = "service")]
        services: Vec<String>,
        /// The job's own prompt for a unit, read from a file:
        /// `UNIT=PATH` (repeatable).
        #[arg(long = "prompt-file")]
        prompt_files: Vec<String>,
        /// Go back to a unit's default prompt (repeatable).
        #[arg(long = "default-prompt", value_parser = parse_unit)]
        default_prompts: Vec<JobUnit>,
        /// The units a run of the whole job may ask for, comma-separated,
        /// or `all`.
        #[arg(long)]
        units: Option<String>,
    },
    /// Start a run of UNITs and those they need (`body`, `face`,
    /// `mouth_sheet`, `closed_eyes`, `head_graph`), or of the whole job; each request is
    /// paid. Answers at once unless `--wait`.
    Run {
        #[arg(value_parser = parse_unit)]
        units: Vec<JobUnit>,
        /// For this run only: `UNIT=gemini|openai` (repeatable).
        #[arg(long = "service")]
        services: Vec<String>,
        /// Refused unless the job is still at this revision, as `get` said.
        #[arg(long = "if-revision")]
        if_revision: Option<u64>,
        /// Print each unit as it starts and ends, until the run is over.
        #[arg(long)]
        wait: bool,
    },
    /// Stop the run before its next request; what it paid for is kept.
    Cancel,
    /// Make a version of a file current; `layers/` takes a layer set.
    Select { key: String, version: u32 },
    /// Give each PATH as the current version of the file KEY, as
    /// `KEY=PATH` pairs split at the first `=`: a layer as
    /// `layers/<layer>=PATH`, or `layers/=PATH` for a colour PSD, a
    /// See-through folder or a layer folder with `layers.json`.
    Give {
        #[arg(required = true, value_parser = parse_given, value_name = "KEY=PATH")]
        files: Vec<(String, PathBuf)>,
        /// Where it came from, as the versions list says; with one file only.
        #[arg(long = "file-name")]
        file_name: Option<String>,
        /// Rig after giving, keeping what was edited by hand, and end with
        /// the rest check of the parts the given layers draw.
        #[arg(long)]
        rig: bool,
    },
    /// Repaint layers from the drawing: each texel a layer shows at rest,
    /// as the current layer set puts it together, takes the drawing's
    /// colour, and every hidden texel stays as it is. So does a texel
    /// another part paints over at rest: a layer above, even its soft edge,
    /// or a shadow the rig draws. Each result becomes that layer's current
    /// version; prints the texels changed per layer and the parts over
    /// those left.
    Repaint {
        /// The layers, as `layers/<tag>`.
        #[arg(required = true, value_name = "KEY")]
        keys: Vec<String>,
        /// Repaint only within this box of canvas pixels: `x0,y0,x1,y1`,
        /// the far edges excluded.
        #[arg(long = "box", value_parser = parse_box, value_name = "x0,y0,x1,y1",
              allow_hyphen_values = true)]
        within: Option<[u32; 4]>,
        /// Keep this many pixels off the edge of what shows, so a
        /// neighbour's rim is not painted in: 1 without it, 0 for lashes
        /// and irises, whose thin strokes would vanish.
        #[arg(long, value_name = "N")]
        erode: Option<u32>,
        /// Draw each layer before and after to this PNG and change nothing.
        #[arg(long, value_name = "PATH", conflicts_with = "rig")]
        preview: Option<PathBuf>,
        /// Rig after repainting, then check the rest pose, as `give --rig`
        /// does.
        #[arg(long)]
        rig: bool,
    },
    /// Write a file of the job: a version, else the current one. A layer
    /// comes on the canvas; `layers/` is the layer set put together.
    Copy {
        key: String,
        #[arg(long)]
        version: Option<u32>,
        #[arg(long)]
        out: PathBuf,
    },
    /// Rig the model from the job's current files and settings, as one
    /// undoable edit. Layers are enough: without mouth shapes or closed
    /// eyes the rig opens the drawn mouth and closes the drawn lids. A
    /// model with anything in it is first saved as an automatic version,
    /// unless one holds it already. Every edit made by hand since the last
    /// rig is set again on the new one where its target is there by Id; a
    /// hand edit wins over the rig's own change to the same field. Deform
    /// offsets and mesh edits are kept only where the rig made the same
    /// mesh. The reply counts what was kept and what was not; `--json`
    /// gives each with the `edit` batch that redoes it. Rigging again with
    /// nothing changed leaves the model as it was. First says how long the
    /// last rig took on this model, then each stage as it begins.
    Rig {
        /// Carry nothing set by hand: start clean.
        #[arg(long = "replace-hand-edits")]
        replace_hand_edits: bool,
    },
    /// Print which image model draws for a service, `openai` unless
    /// `--service gemini`, and where its key comes from; `--model` changes
    /// the model. Keys are the person's to set, in the Editor.
    ImageModel {
        #[arg(long, value_parser = wire_enum::<ImageService>)]
        service: Option<ImageService>,
        #[arg(long)]
        model: Option<String>,
    },
    /// Draw one picture, `mouth_sheet`, `closed_eyes` or `head_graph`, from
    /// See-through artwork outside any job, to `--out`. A paid image edit;
    /// a job's `run` draws the same pictures and keeps them.
    Draw {
        #[arg(value_parser = parse_art)]
        art: ExpressionArtKind,
        #[arg(long)]
        out: PathBuf,
        /// A colour PSD of the layers.
        #[arg(long)]
        psd: Option<PathBuf>,
        /// See-through's `info.json`, with each layer's PNG by `--texture`.
        #[arg(long)]
        info: Option<PathBuf>,
        /// `TAG=PATH`: a layer's PNG under its tag in `--info` (repeatable).
        #[arg(long = "texture", value_name = "TAG=PATH")]
        textures: Vec<String>,
        /// The original drawing.
        #[arg(long)]
        drawing: Option<PathBuf>,
        /// The head alone.
        #[arg(long)]
        head: Option<PathBuf>,
        #[arg(long, value_parser = wire_enum::<ImageService>)]
        service: Option<ImageService>,
    },
}

fn parse_art(s: &str) -> std::result::Result<ExpressionArtKind, String> {
    wire_enum(&s.replace('-', "_"))
}

fn parse_switch(s: &str) -> Result<bool> {
    match s {
        "on" | "true" | "yes" => Ok(true),
        "off" | "false" | "no" => Ok(false),
        other => bail!("{other:?}: on or off"),
    }
}

fn parse_unit(s: &str) -> std::result::Result<JobUnit, String> {
    wire_enum(&s.replace('-', "_"))
}

fn unit_pairs(pairs: &[String]) -> Result<Vec<(JobUnit, &str)>> {
    pairs
        .iter()
        .map(|pair| {
            let (unit, value) = pair
                .split_once('=')
                .ok_or_else(|| anyhow!("{pair:?}: UNIT=VALUE"))?;
            Ok((parse_unit(unit).map_err(|e| anyhow!(e))?, value))
        })
        .collect()
}

fn services(pairs: &[String], default: bool) -> Result<Vec<JobServiceChoice>> {
    unit_pairs(pairs)?
        .into_iter()
        .map(|(unit, service)| {
            let service = match service {
                "default" if default => None,
                service => Some(wire_enum(service).map_err(|e| anyhow!(e))?),
            };
            Ok(JobServiceChoice { unit, service })
        })
        .collect()
}

/// Each file of `dir` the editor may take from a See-through export or a
/// layer folder, named from the folder itself as a folder picker names them.
fn folder(dir: &Path, files: &mut Map<String, Value>) -> Result<()> {
    fn walk(dir: &Path, name: &str, files: &mut Map<String, Value>) -> Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let Some(file) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let named = format!("{name}/{file}");
            if entry.file_type()?.is_dir() {
                walk(&entry.path(), &named, files)?;
                continue;
            }
            let lower = file.to_lowercase();
            let used = [".png", ".json", ".psd"]
                .iter()
                .any(|ext| lower.ends_with(ext))
                && !lower.ends_with("_depth.png")
                && !lower.ends_with("_depth.psd");
            if used {
                let path = entry.path();
                let path = path
                    .to_str()
                    .ok_or_else(|| anyhow!("{}: not a UTF-8 path", path.display()))?;
                files.insert(format!("folder:{named}"), absolute(path)?.into());
            }
        }
        Ok(())
    }
    let name = dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow!("{}: no folder name", dir.display()))?;
    walk(dir, name, files)
}

fn parse_box(s: &str) -> Result<[u32; 4]> {
    let bad = || anyhow!("a box is x0,y0,x1,y1 in canvas pixels, got {s:?}");
    let sides: Vec<u32> = s
        .split(',')
        .map(|v| v.trim().parse().map_err(|_| bad()))
        .collect::<Result<_>>()?;
    let [x0, y0, x1, y1] = <[u32; 4]>::try_from(sides).map_err(|_| bad())?;
    if x0 >= x1 || y0 >= y1 {
        bail!("a box's far corner is right of and below its near one, got {s:?}");
    }
    Ok([x0, y0, x1, y1])
}

fn path_str(path: &Path) -> Result<String> {
    absolute(
        path.to_str()
            .ok_or_else(|| anyhow!("{}: not a UTF-8 path", path.display()))?,
    )
}

/// `layers` as attachments: a PSD as `psd`, a folder file by file.
fn attach_layers(layers: &Path, files: &mut Map<String, Value>) -> Result<()> {
    if layers.is_dir() {
        folder(layers, files)
    } else {
        files.insert("psd".into(), path_str(layers)?.into());
        Ok(())
    }
}

fn file_name_of(path: &Path) -> Option<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
}

/// `KEY=PATH`, split at the first `=`.
fn parse_given(pair: &str) -> Result<(String, PathBuf)> {
    match pair.split_once('=') {
        Some((key, path)) if !key.is_empty() && !path.is_empty() => {
            Ok((key.to_owned(), PathBuf::from(path)))
        }
        _ => bail!("{pair:?}: KEY=PATH, such as layers/torso=fixed/torso.png"),
    }
}

/// Gives each file in turn, stopping at the first refused; with `rig`,
/// then rigs and checks the rest pose.
fn give(
    cli: &Cli,
    stream: &mut transport::Transport,
    given: &[(String, PathBuf)],
    file_name: Option<&str>,
    rig: bool,
) -> Result<i32> {
    if file_name.is_some() && given.len() > 1 {
        bail!("--file-name names one file; give one KEY=PATH with it");
    }
    let session = resolve_session(cli)?;
    let was = if rig {
        rest_check(stream, session).ok()
    } else {
        None
    };
    for (key, path) in given {
        let mut files = Map::new();
        if key == "layers/" || key == "layers" {
            attach_layers(path, &mut files)?;
        } else {
            files.insert("file".into(), path_str(path)?.into());
        }
        let command = Command::CharacterJobFileGive {
            session,
            key: key.clone(),
            file_name: file_name.map(str::to_owned).or_else(|| file_name_of(path)),
        };
        let mut siblings = Map::new();
        siblings.insert("files".into(), files.into());
        let reply = stream.call(Request::new(1, command), siblings)?;
        print_reply(cli, &reply);
        if matches!(reply, Reply::Err { .. }) {
            return Ok(1);
        }
    }
    if !rig {
        return Ok(0);
    }
    let keys: Vec<String> = given.iter().map(|(key, _)| key.clone()).collect();
    rig_and_check_rest(cli, stream, session, &keys, was.as_ref())
}

/// The rest check of the live model against the job's drawing.
pub fn rest_check(stream: &mut transport::Transport, session: SessionId) -> Result<RestCheck> {
    let command = Command::CheckRest {
        session,
        version: None,
        image: false,
        rect: None,
        sheet: false,
    };
    match stream.call(Request::new(1, command), Map::new())? {
        Reply::Ok {
            body: ResponseBody::CheckRest { check },
            ..
        } => Ok(*check),
        Reply::Err { message, .. } => bail!("{message}"),
        _ => bail!("check_rest returned an unexpected body"),
    }
}

/// Rigs the job, keeping what was edited by hand, prints the reply, then
/// the rest check of the parts the layers `keys` draw (`layers/<layer>`),
/// against `was`, the check from before the layers were given.
pub fn rig_and_check_rest(
    cli: &Cli,
    stream: &mut transport::Transport,
    session: SessionId,
    keys: &[String],
    was: Option<&RestCheck>,
) -> Result<i32> {
    let command = Command::CharacterJobRig {
        session,
        replace_hand_edits: false,
    };
    let timed = timing::begin(cli, stream, session, "rig");
    let reply = stream.call(Request::new(1, command), Map::new());
    timed.end(stream, matches!(reply, Ok(Reply::Ok { .. })))?;
    let reply = reply?;
    print_reply(cli, &reply);
    if matches!(reply, Reply::Err { .. }) {
        return Ok(1);
    }
    match rest_check(stream, session) {
        Ok(now) if cli.json => println!("{}", serde_json::json!({ "rest": now })),
        Ok(now) => print!("{}", rest_line(&now, was, keys)),
        Err(why) => println!("rest: not checked: {why}"),
    }
    Ok(0)
}

/// `rest: 0.7 % differs (was 2.4 %); torso 0.3 %, back-hair 1.1 %`: the
/// whole, then each given layer's parts, by the layer's name.
fn rest_line(now: &RestCheck, was: Option<&RestCheck>, keys: &[String]) -> String {
    let mut line = format!("rest: {:.1} % differs", now.differs);
    if let Some(was) = was {
        let _ = write!(line, " (was {:.1} %)", was.differs);
    }
    let layers: Vec<String> = keys
        .iter()
        .filter_map(|key| key.strip_prefix("layers/"))
        .filter(|layer| !layer.is_empty())
        .map(|layer| {
            let slug = layer.trim().to_lowercase().replace([' ', '_'], "-");
            let pixels: f32 = now
                .problems
                .iter()
                .filter(|p| p.kind == CheckProblemKind::Differs)
                .filter(|p| {
                    p.parts.first().is_some_and(|part| {
                        let id = part.as_str();
                        id.rsplit('/').next().unwrap_or(id).starts_with(&slug)
                    })
                })
                .map(|p| p.size)
                .fold(0.0, |sum, size| sum + size);
            let share = pixels * 100.0 / now.character_pixels.max(1) as f32;
            format!("{slug} {share:.1} %")
        })
        .collect();
    if !layers.is_empty() {
        let _ = write!(line, "; {}", layers.join(", "));
    }
    line.push('\n');
    line
}

pub fn run(cli: &Cli, action: &JobCmd, stream: &mut transport::Transport) -> Result<i32> {
    let session = || resolve_session(cli);
    let mut files = Map::new();
    let mut siblings = Map::new();
    let command = match action {
        JobCmd::Get { .. } => Command::CharacterJobGet {
            session: session()?,
        },
        JobCmd::Create {
            drawing,
            layers,
            file_name,
        } => {
            if let Some(drawing) = drawing {
                files.insert("drawing".into(), path_str(drawing)?.into());
            }
            if let Some(layers) = layers {
                attach_layers(layers, &mut files)?;
            }
            let from = layers.as_ref().or(drawing.as_ref());
            Command::CharacterJobCreate {
                session: session()?,
                file_name: file_name
                    .clone()
                    .or_else(|| from.and_then(|p| file_name_of(p))),
            }
        }
        JobCmd::Set {
            blush,
            hair_shadow,
            clothing_shadows,
            tune_hair,
            tune,
            reset_tuning,
            services: chosen,
            prompt_files,
            default_prompts,
            units,
        } => {
            let tuning = tune
                .iter()
                .map(|pair| {
                    let (key, value) = pair
                        .split_once('=')
                        .ok_or_else(|| anyhow!("{pair:?}: KEY=VALUE"))?;
                    let value = match value {
                        "default" => None,
                        value => Some(
                            value
                                .parse()
                                .map_err(|_| anyhow!("{key}: {value:?} is not a number"))?,
                        ),
                    };
                    Ok(JobTuningValue {
                        key: key.to_owned(),
                        value,
                    })
                })
                .collect::<Result<_>>()?;
            let mut prompts = Vec::new();
            for (unit, path) in unit_pairs(prompt_files)? {
                let prompt = std::fs::read_to_string(path)
                    .map_err(|e| anyhow!("reading the prompt {path}: {e}"))?;
                prompts.push(JobPromptChoice {
                    unit,
                    prompt: Some(prompt.trim_end().to_owned()),
                });
            }
            prompts.extend(
                default_prompts
                    .iter()
                    .map(|&unit| JobPromptChoice { unit, prompt: None }),
            );
            let units = match units.as_deref() {
                None => None,
                Some("all") => Some(vec![
                    JobUnit::Body,
                    JobUnit::Face,
                    JobUnit::MouthSheet,
                    JobUnit::ClosedEyes,
                    JobUnit::HeadGraph,
                ]),
                Some(list) => Some(
                    list.split(',')
                        .map(|unit| parse_unit(unit.trim()).map_err(|e| anyhow!(e)))
                        .collect::<Result<_>>()?,
                ),
            };
            Command::CharacterJobSettingsSet {
                session: session()?,
                settings: JobSettings {
                    blush: *blush,
                    hair_shadow: *hair_shadow,
                    clothing_shadows: *clothing_shadows,
                    tune_hair: *tune_hair,
                    tuning_reset: *reset_tuning,
                    tuning,
                    services: services(chosen, true)?,
                    prompts,
                    units,
                },
            }
        }
        JobCmd::Run {
            units,
            services: chosen,
            if_revision,
            ..
        } => Command::CharacterJobRun {
            session: session()?,
            units: units.clone(),
            services: services(chosen, false)?,
            if_revision: *if_revision,
        },
        JobCmd::Cancel => Command::CharacterJobCancel {
            session: session()?,
        },
        JobCmd::Select { key, version } => Command::CharacterJobFileSelect {
            session: session()?,
            key: key.clone(),
            version: *version,
        },
        JobCmd::Give {
            files: given,
            file_name,
            rig,
        } => return give(cli, stream, given, file_name.as_deref(), *rig),
        JobCmd::Copy { key, version, out } => {
            siblings.insert("out".into(), path_str(out)?.into());
            Command::CharacterJobFileGet {
                session: session()?,
                key: key.clone(),
                version: *version,
            }
        }
        JobCmd::Repaint {
            keys,
            within,
            erode,
            preview,
            ..
        } => {
            if let Some(out) = preview {
                siblings.insert("out".into(), path_str(out)?.into());
            }
            Command::CharacterJobRepaint {
                session: session()?,
                keys: keys.clone(),
                within: *within,
                erode: *erode,
                preview: preview.is_some(),
            }
        }
        JobCmd::Rig { replace_hand_edits } => Command::CharacterJobRig {
            session: session()?,
            replace_hand_edits: *replace_hand_edits,
        },
        JobCmd::ImageModel { service, model } => match model {
            Some(model) => Command::ImageModelSet {
                service: *service,
                model: Some(model.clone()),
                remove_key: false,
            },
            None => Command::ImageModelGet { service: *service },
        },
        JobCmd::Draw {
            art,
            out,
            psd,
            info,
            textures,
            drawing,
            head,
            service,
        } => {
            for (name, path) in [
                ("psd", psd),
                ("info", info),
                ("drawing", drawing),
                ("head", head),
            ] {
                if let Some(path) = path {
                    files.insert(name.into(), path_str(path)?.into());
                }
            }
            for pair in textures {
                let (tag, path) = pair
                    .split_once('=')
                    .ok_or_else(|| anyhow!("--texture {pair:?}: TAG=PATH"))?;
                files.insert(format!("texture:{tag}"), path_str(Path::new(path))?.into());
            }
            siblings.insert("out".into(), path_str(out)?.into());
            Command::ExpressionArtDraw {
                art: *art,
                service: *service,
            }
        }
    };
    if !files.is_empty() {
        siblings.insert("files".into(), files.into());
    }
    let was = match action {
        JobCmd::Repaint {
            rig: true,
            preview: None,
            ..
        } => rest_check(stream, session()?).ok(),
        _ => None,
    };
    let timed = match action {
        JobCmd::Rig { .. } => Some(timing::begin(cli, stream, session()?, "rig")),
        _ => None,
    };
    let reply = stream.call(Request::new(1, command), siblings);
    if let Some(timed) = timed {
        timed.end(stream, matches!(reply, Ok(Reply::Ok { .. })))?;
    }
    let reply = reply?;
    let failed = matches!(reply, Reply::Err { .. });
    match (action, &reply) {
        (JobCmd::Copy { out, .. } | JobCmd::Draw { out, .. }, Reply::Ok { .. }) if !cli.json => {
            println!("wrote {}", out.display());
        }
        (
            JobCmd::Repaint {
                preview: Some(out), ..
            },
            Reply::Ok { body, .. },
        ) if !cli.json => {
            print!("{}", describe(body));
            println!(
                "wrote {}: each layer before and after; nothing was given",
                out.display()
            );
        }
        (
            JobCmd::Get { tuning: true },
            Reply::Ok {
                body: ResponseBody::CharacterJob { job: Some(job) },
                ..
            },
        ) if !cli.json => print!("{}", tuning_keys(&job.rig.tuning)),
        _ => print_reply(cli, &reply),
    }
    if failed {
        return Ok(1);
    }
    match action {
        JobCmd::Run { wait: true, .. } => wait(cli, session()?, stream),
        JobCmd::Repaint {
            keys,
            rig: true,
            preview: None,
            ..
        } => rig_and_check_rest(cli, stream, session()?, keys, was.as_ref()),
        _ => Ok(0),
    }
}

/// Prints each unit of the session's run as it moves on, until the run is
/// over; fails when a unit failed or the run stopped on an error.
fn wait(cli: &Cli, session: SessionId, stream: &mut transport::Transport) -> Result<i32> {
    let mut told: Vec<(JobUnit, String)> = Vec::new();
    loop {
        let reply = stream.call(
            Request::new(1, Command::CharacterJobGet { session }),
            Map::new(),
        )?;
        let job = match reply {
            Reply::Ok {
                body: ResponseBody::CharacterJob { job: Some(job) },
                ..
            } => job,
            Reply::Ok { .. } => bail!("the session no longer has a character job"),
            other => {
                print_reply(cli, &other);
                return Ok(1);
            }
        };
        let run = job
            .run
            .as_ref()
            .ok_or_else(|| anyhow!("the editor holds no run of this job"))?;
        for unit in &run.units {
            let said = state(&unit.state, false);
            let before = told.iter_mut().find(|(u, _)| *u == unit.unit);
            let changed = before.as_ref().is_none_or(|(_, was)| *was != said);
            if changed && !cli.json && !matches!(unit.state, JobUnitState::Waiting) {
                println!("{}: {said}", unit_name(unit.unit));
            }
            match before {
                Some((_, was)) => *was = said,
                None => told.push((unit.unit, said)),
            }
        }
        if !run.going {
            if cli.json {
                print::emit_body(&job);
            } else {
                print!("{}", ended(&job, run));
            }
            let failed = run.error.is_some()
                || run
                    .units
                    .iter()
                    .any(|unit| matches!(unit.state, JobUnitState::Failed { .. }));
            return Ok(i32::from(failed));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn ended(job: &CharacterJobInfo, run: &JobRunInfo) -> String {
    let mut out = String::new();
    match &run.error {
        Some(error) => {
            let _ = writeln!(out, "run {} stopped: {error}", run.run);
        }
        None => {
            let _ = writeln!(out, "run {} is over", run.run);
        }
    }
    let _ = writeln!(out, "spent {}", spent(&job.spent));
    out
}

const fn unit_name(unit: JobUnit) -> &'static str {
    match unit {
        JobUnit::Body => "body",
        JobUnit::Face => "face",
        JobUnit::MouthSheet => "mouth_sheet",
        JobUnit::ClosedEyes => "closed_eyes",
        JobUnit::HeadGraph => "head_graph",
    }
}

const fn service_name(service: ImageService) -> &'static str {
    match service {
        ImageService::Gemini => "gemini",
        ImageService::OpenAi => "openai",
    }
}

fn state(state: &JobUnitState, with_time: bool) -> String {
    match state {
        JobUnitState::Idle => "idle".into(),
        JobUnitState::Waiting => "waiting".into(),
        JobUnitState::Running {
            seconds, expected, ..
        } if with_time => format!("running {seconds} s, usually {expected} s"),
        JobUnitState::Running { .. } => "running".into(),
        JobUnitState::Done { seconds } => format!("done in {seconds} s"),
        JobUnitState::Failed {
            code,
            message,
            kept,
        } => {
            let kept = kept.map_or(String::new(), |r| format!(" (reply {r} is kept)"));
            format!("failed [{}]: {message}{kept}", code_name(*code))
        }
        JobUnitState::Stopped => "stopped".into(),
        JobUnitState::Skipped => "skipped".into(),
    }
}

fn usd(usd: f64, unpriced: u32) -> String {
    match unpriced {
        0 => format!("about ${usd:.2}"),
        n => format!("about ${usd:.2} and {n} of unknown price"),
    }
}

fn requests(count: u32) -> String {
    match count {
        1 => "1 paid request".into(),
        n => format!("{n} paid requests"),
    }
}

fn spent(spent: &JobSpentInfo) -> String {
    format!(
        "{}, {}",
        requests(spent.requests),
        usd(spent.usd, spent.unpriced)
    )
}

fn origin(origin: &JobOrigin) -> String {
    match origin {
        JobOrigin::Generated { service, model, .. } => {
            format!("generated by {} {model}", service_name(*service))
        }
        JobOrigin::Given { file_name } => format!("given as {file_name}"),
    }
}

fn plan(plan: &JobPlanInfo) -> String {
    let units: Vec<String> = plan
        .units
        .iter()
        .map(|unit| {
            let paid = if unit.paid { "" } else { ", kept reply" };
            format!(
                "{} ({}{paid})",
                unit_name(unit.unit),
                service_name(unit.service)
            )
        })
        .collect();
    format!(
        "{}: {}, {}, about {} s",
        units.join(", "),
        requests(plan.requests),
        usd(plan.usd, plan.unpriced),
        plan.seconds
    )
}

const fn on(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn job(job: &CharacterJobInfo) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "character job {} (revision {})",
        job.name, job.revision
    );
    let _ = writeln!(out, "files:");
    for file in &job.files {
        let state = match file.state {
            JobFileState::AwaitingFile => "awaiting a file",
            JobFileState::ReadyToGenerate => "ready to generate",
            JobFileState::Generated => "generated",
            JobFileState::Given => "given",
        };
        let mut line = format!("  {:<24} {state}", file.key);
        if let Some(current) = file.current {
            let _ = write!(line, ", version {current} current");
        }
        if file.versions.len() > 1 {
            let ids: Vec<String> = file
                .versions
                .iter()
                .map(|v| v.version.to_string())
                .collect();
            let _ = write!(line, " (versions {})", ids.join(", "));
        }
        if file.optional {
            line.push_str(", optional");
        }
        if file.outdated {
            line.push_str(", outdated");
        }
        let _ = writeln!(out, "{line}");
    }
    if !job.layer_sets.is_empty() {
        let _ = writeln!(out, "layer sets:");
        for set in &job.layer_sets {
            let [w, h] = set.size;
            let _ = writeln!(
                out,
                "  set {} {w}x{h}, {}{}{}",
                set.set,
                origin(&set.origin),
                if set.current { ", current" } else { "" },
                if set.outdated { ", outdated" } else { "" },
            );
        }
    }
    let _ = writeln!(out, "units:");
    for unit in &job.units {
        let price = unit
            .usd
            .map_or_else(|| "price unknown".into(), |p| format!("${p:.2}"));
        let mut line = format!(
            "  {:<12} {:<7} {price}, about {} s, {}",
            unit_name(unit.unit),
            service_name(unit.service),
            unit.seconds,
            state(&unit.state, true),
        );
        if !unit.included {
            line.push_str(", left out of the whole job");
        }
        if unit.prompt_edited {
            line.push_str(", own prompt");
        }
        if let Some(why) = &unit.unavailable {
            let _ = write!(line, "; cannot run: {why}");
        }
        if let Some(why) = &unit.unusable {
            let _ = write!(line, "; last reply unusable: {why}");
        }
        let _ = writeln!(out, "{line}");
    }
    match &job.whole.unavailable {
        Some(why) => {
            let _ = writeln!(out, "whole job: {why}");
        }
        None => {
            let _ = writeln!(out, "whole job: {}", plan(&job.whole));
        }
    }
    if let Some(run) = &job.run {
        let mut line = format!("run {}: ", run.run);
        if run.going {
            line.push_str(if run.stopping { "stopping" } else { "going" });
            if let Some(left) = run.seconds_left {
                let _ = write!(line, ", about {left} s left");
            }
        } else {
            line.push_str("over");
        }
        if let Some(error) = &run.error {
            let _ = write!(line, "; stopped: {error}");
        }
        let _ = writeln!(out, "{line}");
    }
    let rig = &job.rig;
    let options = rig.options;
    let _ = writeln!(
        out,
        "rig: blush {}, hair shadow {}, clothing shadows {}, tune hair {}",
        on(options.blush),
        on(options.hair_shadow),
        on(options.clothing_shadows),
        on(options.tune_hair)
    );
    for tuning in rig.tuning.iter().filter(|t| t.value.is_some()) {
        let _ = writeln!(
            out,
            "  tuning {} = {} (default {})",
            tuning.key,
            tuning.value.unwrap_or(tuning.default),
            tuning.default
        );
    }
    let rigged = match (&rig.unavailable, rig.rigged) {
        (Some(why), _) => why.clone(),
        (None, None) => "ready to rig".into(),
        (None, Some(_)) if rig.outdated => "rigged from files or settings since changed".into(),
        (None, Some(_)) => "rigged".into(),
    };
    let hand = if rig.hand_edited {
        "; the model holds edits made by hand since its last rig"
    } else {
        ""
    };
    let _ = writeln!(out, "  {rigged}{hand}");
    for provider in &job.providers {
        let key = match provider.key {
            ApiKeySource::Missing => "no key",
            ApiKeySource::Saved => "key saved",
            ApiKeySource::Environment => "key from the environment",
        };
        let _ = writeln!(
            out,
            "provider {} {}, {key}",
            service_name(provider.service),
            provider.model
        );
    }
    let _ = writeln!(out, "spent {}", spent(&job.spent));
    for set in &job.set_by {
        let who = match &set.by {
            ReviewAuthor::Agent { name, .. } => name.as_str(),
            ReviewAuthor::Human { .. } => "the person",
        };
        let _ = writeln!(out, "  {} set by {who}", set.setting);
    }
    out
}

/// Each tuning key: its value, default, range and meaning.
fn tuning_keys(keys: &[JobTuningInfo]) -> String {
    let mut out = String::new();
    for key in keys {
        let mut line = format!("{} = {}", key.key, key.value.unwrap_or(key.default));
        match key.value {
            Some(_) => {
                let _ = write!(line, " (set; default {}", key.default);
            }
            None => line.push_str(" (default"),
        }
        if let (Some(min), Some(max)) = (key.min, key.max) {
            let _ = write!(line, ", {min}..{max}");
        }
        line.push(')');
        let _ = writeln!(out, "{line}");
        if !key.doc.is_empty() {
            let _ = writeln!(
                out,
                "    {}",
                key.doc.split_whitespace().collect::<Vec<_>>().join(" ")
            );
        }
    }
    out
}

/// `heading:` and one line per kind with its count, or `heading: nothing`.
fn hand_edits(heading: &str, edits: &[&HandEdit]) -> String {
    let mut counts: std::collections::BTreeMap<HandEditKind, usize> = Default::default();
    for edit in edits {
        *counts.entry(edit.kind).or_default() += 1;
    }
    if counts.is_empty() {
        return format!("{heading}: nothing\n");
    }
    let mut out = format!("{heading}:\n");
    for (kind, count) in counts {
        let (one, many) = kind.nouns();
        let noun = if count == 1 { one } else { many };
        let _ = writeln!(out, "  {count} {noun}");
    }
    out
}

/// A job reply as text.
pub fn describe(body: &ResponseBody) -> String {
    match body {
        ResponseBody::CharacterJob { job: None } => "(this model has no character job)\n".into(),
        ResponseBody::CharacterJob { job: Some(info) } => job(info),
        ResponseBody::CharacterJobFile { key, version } => {
            format!("{key}: version {version} is current\n")
        }
        ResponseBody::CharacterJobRepainted { layers } => {
            let mut out = String::new();
            for layer in layers {
                let _ = write!(
                    out,
                    "{}: {} texels show at rest, {} changed colour",
                    layer.key, layer.shown, layer.changed
                );
                let _ = match layer.version {
                    Some(version) => writeln!(out, "; version {version} is current"),
                    None => writeln!(out),
                };
                if layer.left > 0 {
                    let under: Vec<&str> = layer
                        .under
                        .iter()
                        .take(3)
                        .map(|u| u.part.as_str())
                        .collect();
                    let _ = writeln!(
                        out,
                        "  left {} texels under {}",
                        layer.left,
                        under.join(", ")
                    );
                }
            }
            out
        }
        ResponseBody::CharacterJobRun { run, plan: planned } => format!(
            "run {} started: {}\n`character-job get` or `--wait` follows it\n",
            run.run,
            plan(planned)
        ),
        ResponseBody::CharacterJobRigged {
            name,
            warnings,
            kept,
            not_kept,
            notes,
            saved,
        } => {
            let mut out = format!("rigged {name}; `undo` takes it back\n");
            if let Some(saved) = saved {
                let _ = writeln!(
                    out,
                    "the model as it was is version {} (automatic: `version list --all`)",
                    saved.version
                );
            }
            let (over, by_hand): (Vec<&HandEdit>, Vec<&HandEdit>) =
                kept.iter().partition(|e| e.over_rig);
            out.push_str(&hand_edits("kept by hand", &by_hand));
            out.push_str(&hand_edits("kept over the rig's own change", &over));
            out.push_str(&hand_edits(
                "not kept",
                &not_kept.iter().collect::<Vec<_>>(),
            ));
            for warning in warnings {
                let _ = writeln!(out, "warning: {warning}");
            }
            for note in notes {
                let _ = writeln!(out, "note: {note}");
            }
            out
        }
        other => serde_json::to_string_pretty(other).unwrap_or_default() + "\n",
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use crate::commands::many::fake;

    fn rest(differs: f32, problems: Vec<CheckProblem>) -> ResponseBody {
        ResponseBody::CheckRest {
            check: Box::new(RestCheck {
                level: CheckLevel::Warn,
                against: RestReference::Drawing,
                differs,
                differs_unshifted: differs,
                character_pixels: 1000,
                differing_pixels: 0,
                scale: 1.0,
                problems,
                regions: Vec::new(),
            }),
        }
    }

    #[test]
    fn give_takes_pairs_and_rigs_then_checks_the_rest_pose() {
        let mut checks = 0;
        let (code, seen) = fake::run(
            &[
                "cli",
                "--session",
                "7",
                "character-job",
                "give",
                "layers/torso=fixed/torso.png",
                "layers/back hair=fixed/a=b.png",
                "--rig",
            ],
            move |command| match command {
                Command::CheckRest { .. } => {
                    checks += 1;
                    rest(if checks == 1 { 2.4 } else { 0.7 }, Vec::new())
                }
                Command::CharacterJobFileGive { key, .. } => ResponseBody::CharacterJobFile {
                    key: key.clone(),
                    version: 66,
                },
                Command::CharacterJobRig { .. } => ResponseBody::CharacterJobRigged {
                    name: "c3".to_owned(),
                    warnings: Vec::new(),
                    kept: Vec::new(),
                    not_kept: Vec::new(),
                    notes: Vec::new(),
                    saved: None,
                },
                _ => ResponseBody::Empty,
            },
        );
        assert_eq!(code, 0);
        let order: Vec<&str> = seen
            .iter()
            .map(|c| match c {
                Command::CheckRest { .. } => "rest",
                Command::CharacterJobFileGive { .. } => "give",
                Command::CharacterJobRig {
                    replace_hand_edits: false,
                    ..
                } => "rig",
                _ => "",
            })
            .filter(|c| !c.is_empty())
            .collect();
        assert_eq!(order, ["rest", "give", "give", "rig", "rest"]);
        let keys: Vec<&str> = seen
            .iter()
            .filter_map(|c| match c {
                Command::CharacterJobFileGive { key, file_name, .. } => {
                    assert!(file_name.as_deref().is_some_and(|f| f.ends_with(".png")));
                    Some(key.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            keys,
            ["layers/torso", "layers/back hair"],
            "split at the first ="
        );
    }

    #[test]
    fn repaint_with_rig_rigs_then_checks_the_rest_pose() {
        let (code, seen) = fake::run(
            &[
                "cli",
                "--session",
                "7",
                "character-job",
                "repaint",
                "layers/eyelash-l",
                "--rig",
            ],
            |command| match command {
                Command::CheckRest { .. } => rest(1.0, Vec::new()),
                Command::CharacterJobRepaint { .. } => {
                    ResponseBody::CharacterJobRepainted { layers: Vec::new() }
                }
                Command::CharacterJobRig { .. } => ResponseBody::CharacterJobRigged {
                    name: "c3".to_owned(),
                    warnings: Vec::new(),
                    kept: Vec::new(),
                    not_kept: Vec::new(),
                    notes: Vec::new(),
                    saved: None,
                },
                _ => ResponseBody::Empty,
            },
        );
        assert_eq!(code, 0);
        let order: Vec<&str> = seen
            .iter()
            .map(|c| match c {
                Command::CheckRest { .. } => "rest",
                Command::CharacterJobRepaint { preview: false, .. } => "repaint",
                Command::CharacterJobRig { .. } => "rig",
                _ => "",
            })
            .filter(|c| !c.is_empty())
            .collect();
        assert_eq!(order, ["rest", "repaint", "rig", "rest"]);
    }

    #[test]
    fn give_refuses_the_two_argument_form() {
        use clap::Parser;
        let parse = |args: &[&str]| Cli::try_parse_from(args).map(|_| ());
        assert!(parse(&["cli", "character-job", "give", "layers/torso", "torso.png"]).is_err());
        assert!(parse(&["cli", "character-job", "give", "layers/torso=torso.png"]).is_ok());
    }

    #[test]
    fn the_rest_line_gives_the_whole_and_each_layers_parts() {
        let problem = |part: &str, size: f32| CheckProblem {
            kind: CheckProblemKind::Differs,
            level: CheckLevel::Warn,
            line: String::new(),
            source: None,
            time: None,
            span: None,
            controls: Vec::new(),
            params: Vec::new(),
            parts: vec![NodeId::new(part).unwrap()],
            min: [0.0; 2],
            max: [0.0; 2],
            size,
        };
        let ResponseBody::CheckRest { check: now } = rest(
            0.7,
            vec![
                problem("torso", 3.0),
                problem("back-hair", 8.0),
                problem("back-hair-shadow", 3.0),
            ],
        ) else {
            unreachable!()
        };
        let ResponseBody::CheckRest { check: was } = rest(2.4, Vec::new()) else {
            unreachable!()
        };
        let keys = ["layers/torso".to_owned(), "layers/back hair".to_owned()];
        assert_eq!(
            rest_line(&now, Some(&was), &keys),
            "rest: 0.7 % differs (was 2.4 %); torso 0.3 %, back-hair 1.1 %\n"
        );
    }
}
