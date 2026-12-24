use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use catchlight_auto_rig::{ArtRequest, Character, Drawing, ExpressionArt, Override, Step};
use catchlight_editor_server::{FileStorage, ImageModel, ImageService, Storage, face_landmarker};

fn confirm_face_download(source: &str) -> bool {
    use std::io::{self, IsTerminal as _, Write as _};
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return false;
    }
    eprint!(
        "Download and cache the 39 MB face landmark model for head fitting from {source}? [y/N] "
    );
    let mut answer = String::new();
    io::stderr().flush().is_ok()
        && io::stdin().read_line(&mut answer).is_ok()
        && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// The step before those of the library: `--without` keeps the head's usual
/// turn and nod.
const HEAD_GRAPH: &str = "head-graph";

fn usage() -> String {
    let library = Step::ALL.map(|step| (step.name(), step.description()));
    let steps = [(HEAD_GRAPH, "fit the turn and nod to a picture of the head")];
    let steps = steps.into_iter().chain(library);
    let steps = steps.map(|(name, does)| format!("      {name:<25}{does}"));
    let steps = steps.collect::<Vec<_>>().join("\n");
    format!(
        "\
usage: catchlight-editor rig <source> -o <project.clp> [options]

Builds a rig from a directory containing layers.json, drawing.png and
the named textures. The manifest can also supply joints and expression art.
Use `catchlight-editor split --help` to prepare an unlayered drawing.
  catchlight-editor rig portrait-layers -o portrait.clp

  -o, --output <file>          a new .clp Project with tuning, or a .clm export
  --without <step>             leave out a step; repeat it to leave out more:
{steps}
  --tune <name=value>          replace one value of the rig's tuning, such as
                               gaze_x=0.3 or headwear_follow=0.8; repeat it
                               to replace more. An unknown name lists them
  --gpt                        draw the mouth shapes, the closed eyes and
                               the head graph with an OpenAI image model and
                               keep them beside the output: up to three paid
                               edits, one for each. See
                               `catchlight-editor config --help`
  --gpt-model <model>          use this model instead of the saved one
  --gemini                     draw them with a Gemini image model (Nano
                               Banana) instead; its key is set with
                               `catchlight-editor config set-key --gemini`
  --gemini-model <model>       use this Gemini model instead of the saved one
  --mouth-sheet <file>         use this nine-mouth sheet; not drawn again
  --closed-eyes <file>         use this closed-eye picture; not drawn again
  --head-graph <file>          use this head graph, the bald head drawn three
                               by three: turned left, ahead and right across,
                               looking up, level and down, every cell seen by
                               one fixed camera. The head's turn and nod are
                               fitted to it, and --tune still wins. Asks before
                               downloading a 39 MB model from Hugging Face.
                               Set CATCHLIGHT_HRNETV2 to a local copy
                               for unattended runs.

Set CATCHLIGHT_RIG_TIMINGS=1 to print stage times to stderr."
    )
}

fn misuse(problem: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("{problem}\n\n{}", usage())
}

#[derive(Debug, PartialEq)]
struct Draw {
    service: ImageService,
    model: Option<String>,
}

fn draw_with(draw: &mut Option<Draw>, service: ImageService) -> Result<&mut Draw> {
    let draw = draw.get_or_insert(Draw {
        service,
        model: None,
    });
    if draw.service != service {
        return Err(misuse("choose one of --gpt and --gemini"));
    }
    Ok(draw)
}

#[derive(Debug, Default, PartialEq)]
struct Rig {
    source: PathBuf,
    output: PathBuf,
    draw: Option<Draw>,
    mouth_sheet: Option<PathBuf>,
    closed_eyes: Option<PathBuf>,
    head_graph: Option<PathBuf>,
    no_head_graph: bool,
    left_out: Vec<Step>,
    tuning: Vec<Override>,
}

fn parse(args: &[OsString]) -> Result<Rig> {
    let mut rig = Rig::default();
    let (mut source, mut output) = (None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let flag = arg.to_str().unwrap_or_default();
        let mut value = || {
            args.next()
                .ok_or_else(|| misuse(format!("{flag} needs a value")))
        };
        let text = |value: &OsString| {
            let text = value.to_str().map(str::to_owned);
            text.ok_or_else(|| anyhow!("{flag}: expected UTF-8 text"))
        };
        match flag {
            "-o" | "--output" => output = Some(PathBuf::from(value()?)),
            "--without" => match text(value()?)?.as_str() {
                HEAD_GRAPH => rig.no_head_graph = true,
                step => {
                    let found = step.parse();
                    rig.left_out
                        .push(found.map_err(|_| misuse(format!("there is no step {step:?}")))?);
                }
            },
            "--gpt" => drop(draw_with(&mut rig.draw, ImageService::OpenAi)?),
            "--gemini" => drop(draw_with(&mut rig.draw, ImageService::Gemini)?),
            "--gpt-model" => {
                draw_with(&mut rig.draw, ImageService::OpenAi)?.model = Some(text(value()?)?);
            }
            "--gemini-model" => {
                draw_with(&mut rig.draw, ImageService::Gemini)?.model = Some(text(value()?)?);
            }
            "--tune" => {
                let pair = text(value()?)?;
                rig.tuning
                    .push(pair.parse().map_err(|e| anyhow!("--tune: {e}"))?);
            }
            "--mouth-sheet" => rig.mouth_sheet = Some(value()?.into()),
            "--closed-eyes" => rig.closed_eyes = Some(value()?.into()),
            "--head-graph" => rig.head_graph = Some(value()?.into()),
            _ if flag.starts_with('-') => return Err(misuse(format!("unknown flag {flag}"))),
            _ if source.is_none() => source = Some(PathBuf::from(arg)),
            _ => {
                let arg = arg.to_string_lossy();
                return Err(misuse(format!("unexpected argument {arg}")));
            }
        }
    }
    rig.source = source.ok_or_else(|| misuse("rig needs a source"))?;
    rig.output = output.ok_or_else(|| misuse("rig needs -o <project.clp>"))?;
    if !rig
        .output
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("clp") || ext.eq_ignore_ascii_case("clm"))
    {
        bail!("the output must have a .clp or .clm extension");
    }
    if rig.no_head_graph && rig.head_graph.is_some() {
        return Err(misuse("--head-graph is given and skipped"));
    }
    Ok(rig)
}

fn read(path: Option<&PathBuf>) -> Result<Option<Vec<u8>>> {
    path.map(|path| std::fs::read(path).with_context(|| path.display().to_string()))
        .transpose()
}

impl Rig {
    fn beside(&self, ending: &str) -> PathBuf {
        let mut name = self.output.file_stem().unwrap_or_default().to_owned();
        name.push(ending);
        self.output.with_file_name(name)
    }

    fn run(&self) -> Result<()> {
        let mut art = ExpressionArt {
            mouth_sheet: read(self.mouth_sheet.as_ref())?,
            closed_eyes: read(self.closed_eyes.as_ref())?,
        };
        let mut head_graph = read(self.head_graph.as_ref())?;
        let given = head_graph.is_some();
        let character = Character::read_layer_stack(&self.source)
            .with_context(|| self.source.display().to_string())?
            .with_tuning(self.tuning.clone());
        let left_out = self.left_out.iter().copied();
        let mut character = left_out.fold(character, Character::without);
        for note in character.notes() {
            eprintln!("{note}");
        }
        let supplied = (art.mouth_sheet.is_some() || character.has_picture(Drawing::MouthSheet))
            && (art.closed_eyes.is_some() || character.has_picture(Drawing::ClosedEyes))
            && (given || self.no_head_graph);
        let editor = match &self.draw {
            Some(draw) if !supplied => {
                let image_model = ImageModel::for_user()
                    .ok_or_else(|| anyhow!("no per-user directory for settings; set HOME"))?;
                Some(image_model.editor(draw.service, draw.model.as_deref())?)
            }
            _ => None,
        };
        if let Some(parent) = self.output.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if let Some(editor) = &editor {
            let draw = |drawing, name: &str, ending| -> Result<Option<Vec<u8>>> {
                let Some(request): Option<ArtRequest> = character.request(drawing)? else {
                    eprintln!("no {name} drawn: there is nothing in this artwork to draw from");
                    return Ok(None);
                };
                let page = request.draw(&**editor).with_context(|| name.to_owned())?;
                let path = self.beside(ending);
                std::fs::write(&path, &page).with_context(|| path.display().to_string())?;
                eprintln!("{name}: {}", path.display());
                Ok(Some(page))
            };
            let draw = &draw;
            let mut wanted = vec![
                (
                    Drawing::MouthSheet,
                    "mouth sheet",
                    "-mouth-sheet.png",
                    &mut art.mouth_sheet,
                ),
                (
                    Drawing::ClosedEyes,
                    "closed eyes",
                    "-closed-eyes.png",
                    &mut art.closed_eyes,
                ),
            ];
            if !self.no_head_graph {
                wanted.push((
                    Drawing::HeadGraph,
                    "head graph",
                    "-head-graph.png",
                    &mut head_graph,
                ));
            }
            std::thread::scope(|scope| -> Result<()> {
                let drawing: Vec<_> = wanted
                    .into_iter()
                    .filter(|(drawing, .., slot)| {
                        slot.is_none() && !character.has_picture(*drawing)
                    })
                    .map(|(drawing, name, ending, slot)| {
                        (name, slot, scope.spawn(move || draw(drawing, name, ending)))
                    })
                    .collect();
                for (name, slot, drawn) in drawing {
                    let drawn = drawn.join();
                    *slot = drawn.unwrap_or_else(|_| Err(anyhow!("drawing the {name} failed")))?;
                }
                Ok(())
            })?;
        }
        if let Some(graph) = &head_graph {
            let fitted = face_landmarker(confirm_face_download)
                .and_then(|landmarker| character.fit_head(graph, &landmarker));
            match fitted {
                Ok(fit) => {
                    eprintln!(
                        "head graph: face points {:.1} px off, from {:.1}{}",
                        fit.after,
                        fit.before,
                        fit.tracked
                            .map_or_else(String::new, |miss| format!(", {miss:.1} once tracked"))
                    );
                    for line in fit.misdrawn() {
                        eprintln!("head graph {line}");
                    }
                }
                Err(error) if given => return Err(error).context("--head-graph"),
                Err(error) => eprintln!(
                    "the drawn head graph is not used, and the head keeps its usual motion: {error}"
                ),
            }
        }
        if self
            .output
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("clp"))
        {
            let name = self
                .output
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or_else(|| anyhow!("the output name must be UTF-8"))?;
            let contents = character.build_project(name, &art)?;
            let store = catchlight_project_file::ClpFile::create(&self.output)?;
            catchlight_project::Project::create(&store, &contents)?;
            return Ok(());
        }
        let model = character.build(&art)?.to_clm_bytes()?;
        let directory = match self.output.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let name = self.output.file_name().and_then(|name| name.to_str());
        let name = name.ok_or_else(|| anyhow!("the output name must be UTF-8"))?;
        FileStorage::new(directory)?
            .write(name, &model)
            .with_context(|| format!("writing {}", self.output.display()))
    }
}

pub fn command(args: &[OsString]) -> Result<()> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{}", usage());
        return Ok(());
    }
    let rig = parse(args)?;
    let start = std::time::Instant::now();
    rig.run()?;
    if std::env::var_os("CATCHLIGHT_RIG_TIMINGS").is_some() {
        eprintln!("rig total: {:.3}s", start.elapsed().as_secs_f64());
    }
    println!("{}", rig.output.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(list: &[&str]) -> Result<Rig> {
        parse(&list.iter().map(OsString::from).collect::<Vec<_>>())
    }

    #[test]
    fn every_option_is_read() {
        let rig = parsed(&[
            "girl.layers",
            "-o",
            "out/girl.clp",
            "--gpt",
            "--gpt-model",
            "image-model",
            "--mouth-sheet",
            "mouths.png",
            "--closed-eyes",
            "eyes.png",
            "--head-graph",
            "heads.png",
            "--tune",
            "gaze-x=0.3",
        ]);
        let wanted = Rig {
            source: "girl.layers".into(),
            output: "out/girl.clp".into(),
            draw: Some(Draw {
                service: ImageService::OpenAi,
                model: Some("image-model".to_owned()),
            }),
            mouth_sheet: Some("mouths.png".into()),
            closed_eyes: Some("eyes.png".into()),
            head_graph: Some("heads.png".into()),
            no_head_graph: false,
            left_out: Vec::new(),
            tuning: vec!["gaze_x=0.3".parse().unwrap()],
        };
        assert_eq!(rig.unwrap(), wanted);
        let mut without = vec!["girl.layers", "-o", "girl.clp", "--without", "head-graph"];
        for step in Step::ALL {
            assert!(usage().contains(step.description()));
            without.extend(["--without", step.name()]);
        }
        let without = parsed(&without).unwrap();
        assert!(without.no_head_graph && without.left_out == Step::ALL);
    }

    #[test]
    fn a_gemini_drawing_is_read() {
        for list in [
            &["girl.layers", "-o", "girl.clm", "--gemini"] as &[_],
            &[
                "girl.layers",
                "-o",
                "girl.clm",
                "--gemini-model",
                "m",
                "--gemini",
            ],
        ] {
            let draw = parsed(list).unwrap().draw.unwrap();
            assert_eq!(draw.service, ImageService::Gemini);
            assert_eq!(draw.model.is_some(), list.contains(&"m"));
        }
    }

    #[test]
    fn unclear_arguments_are_refused() {
        for (list, wanted) in [
            (&["-o", "girl.clm"] as &[_], "needs a source"),
            (&["girl.layers"], "needs -o"),
            (&["girl.layers", "-o"], "needs a value"),
            (&["girl.layers", "-o", "girl.json"], ".clm extension"),
            (&["girl.layers", "other.layers"], "unexpected argument"),
            (&["girl.layers", "--fast"], "unknown flag"),
            (&["girl.layers", "--without", "face"], "no step \"face\""),
            (&["girl.layers", "--tune", "nope=1"], "no tuning \"nope\""),
            (&["girl.layers", "--gpt", "--gemini"], "choose one of"),
            (
                &[
                    "girl.layers",
                    "-o",
                    "girl.clm",
                    "--head-graph",
                    "heads.png",
                    "--without",
                    "head-graph",
                ],
                "given and skipped",
            ),
            (
                &["girl.layers", "--gemini", "--gpt-model", "m"],
                "choose one of",
            ),
        ] {
            let message = parsed(list).unwrap_err().to_string();
            assert!(message.contains(wanted), "{message}");
        }
    }
}
