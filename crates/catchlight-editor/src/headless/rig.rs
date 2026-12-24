use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use catchlight_auto_rig::{ArtRequest, Character, Drawing, ExpressionArt, Override, Step};
use catchlight_editor_server::{FileStorage, ImageModel, ImageService, Storage};

fn usage() -> String {
    let steps = Step::ALL.map(|step| format!("      {step:<25}{}", step.description()));
    let steps = steps.join("\n");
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
                               gaze_x=0.3 or turn_degrees=18; repeat it to
                               replace more. An unknown name lists them
  --gpt                        draw the mouth shapes and the closed eyes with
                               an OpenAI image model and keep them beside the
                               output: up to two paid edits, one for each. See
                               `catchlight-editor config --help`
  --gpt-model <model>          use this model instead of the saved one
  --gemini                     draw them with a Gemini image model (Nano
                               Banana) instead; its key is set with
                               `catchlight-editor config set-key --gemini`
  --gemini-model <model>       use this Gemini model instead of the saved one
  --mouth-sheet <file>         use this nine-mouth sheet; not drawn again
  --closed-eyes <file>         use this closed-eye picture; not drawn again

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
            "--without" => {
                let step = text(value()?)?;
                let unknown = |_| misuse(format!("there is no step {step:?}"));
                rig.left_out.push(step.parse().map_err(unknown)?);
            }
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
        let character = Character::read_layer_stack(&self.source)
            .with_context(|| self.source.display().to_string())?
            .with_tuning(self.tuning.clone());
        let left_out = self.left_out.iter().copied();
        let character = left_out.fold(character, Character::without);
        for note in character.notes() {
            eprintln!("{note}");
        }
        let supplied = (art.mouth_sheet.is_some() || character.has_picture(Drawing::MouthSheet))
            && (art.closed_eyes.is_some() || character.has_picture(Drawing::ClosedEyes));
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
            let wanted = [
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
            left_out: Vec::new(),
            tuning: vec!["gaze_x=0.3".parse().unwrap()],
        };
        assert_eq!(rig.unwrap(), wanted);
        let mut without = vec!["girl.layers", "-o", "girl.clp"];
        for step in Step::ALL {
            assert!(usage().contains(step.description()));
            without.extend(["--without", step.name()]);
        }
        let without = parsed(&without).unwrap();
        assert_eq!(without.left_out, Step::ALL);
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
            (
                &["girl.layers", "--tune", "headwear_follow=1"],
                "no tuning \"headwear_follow\"",
            ),
            (&["girl.layers", "--gpt", "--gemini"], "choose one of"),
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
