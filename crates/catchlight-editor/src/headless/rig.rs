use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use catchlight_auto_rig::{
    ArtRequest, Character, Drawing, ExpressionArt, Options, Override, SeeThrough,
};
use catchlight_editor_server::{FileStorage, ImageModel, ImageService, Storage, face_landmarker};

const USAGE: &str = "\
usage: catchlight-editor rig <source> -o <project.clp> [options]

Builds a rigged model from the layers See-through splits a character drawing
into: its colour PSD or its layer directory. No editor needs to be running.

For an unlayered drawing, see `catchlight-editor split --help` (two paid
Gemini requests). To rig the resulting folder without further requests:
  catchlight-editor rig portrait-layers -o portrait.clp

  -o, --output <file>          a new .clp Project with tuning, or a .clm export
  --without <step>             skip blush, hair-shadow, clothing-shadows,
                               hair-tuning or head-graph; repeat it to skip
                               more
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
                               looking up, level and down. The head's turn
                               and nod are fitted to it, and --tune still
                               wins. Reading one fetches a 39 MB face
                               landmark network once and keeps it;
                               CATCHLIGHT_HRNETV2 names a local copy instead";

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
        bail!("choose one of --gpt and --gemini\n\n{USAGE}");
    }
    Ok(draw)
}

#[derive(Debug, Default, PartialEq)]
struct Rig {
    source: PathBuf,
    output: PathBuf,
    options: Options,
    draw: Option<Draw>,
    mouth_sheet: Option<PathBuf>,
    closed_eyes: Option<PathBuf>,
    head_graph: Option<PathBuf>,
    no_head_graph: bool,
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
                .ok_or_else(|| anyhow!("{flag} needs a value\n\n{USAGE}"))
        };
        let text = |value: &OsString| {
            let text = value.to_str().map(str::to_owned);
            text.ok_or_else(|| anyhow!("{flag}: expected UTF-8 text"))
        };
        match flag {
            "-o" | "--output" => output = Some(PathBuf::from(value()?)),
            "--without" => {
                let step = text(value()?)?;
                let mut head_graph = true;
                let on = match step.as_str() {
                    "blush" => &mut rig.options.blush,
                    "hair-shadow" => &mut rig.options.hair_shadow,
                    "clothing-shadows" => &mut rig.options.clothing_shadows,
                    "hair-tuning" => &mut rig.options.tune_hair,
                    "head-graph" => &mut head_graph,
                    _ => bail!("there is no step {step:?}\n\n{USAGE}"),
                };
                *on = false;
                rig.no_head_graph |= !head_graph;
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
            "--head-graph" => rig.head_graph = Some(value()?.into()),
            _ if flag.starts_with('-') => bail!("unknown flag {flag}\n\n{USAGE}"),
            _ if source.is_none() => source = Some(PathBuf::from(arg)),
            _ => bail!("unexpected argument {}\n\n{USAGE}", arg.to_string_lossy()),
        }
    }
    rig.source = source.ok_or_else(|| anyhow!("rig needs a source\n\n{USAGE}"))?;
    rig.output = output.ok_or_else(|| anyhow!("rig needs -o <project.clp>\n\n{USAGE}"))?;
    if !rig
        .output
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("clp") || ext.eq_ignore_ascii_case("clm"))
    {
        bail!("the output must have a .clp or .clm extension");
    }
    if rig.no_head_graph && rig.head_graph.is_some() {
        bail!("--head-graph is given and skipped\n\n{USAGE}");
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
        let supplied =
            art.mouth_sheet.is_some() && art.closed_eyes.is_some() && (given || self.no_head_graph);
        let editor = match &self.draw {
            Some(draw) if !supplied => {
                let image_model = ImageModel::for_user()
                    .ok_or_else(|| anyhow!("no per-user directory for settings; set HOME"))?;
                Some(image_model.editor(draw.service, draw.model.as_deref())?)
            }
            _ => None,
        };
        let source =
            SeeThrough::read(&self.source).with_context(|| self.source.display().to_string())?;
        let mut character = Character::new(&source, self.options)?.with_tuning(self.tuning.clone());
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
                    .filter(|(.., slot)| slot.is_none())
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
            let fitted = face_landmarker(|source| {
                eprintln!("fetching the face landmark network, 39 MB, once: {source}");
            })
            .and_then(|landmarker| character.fit_head(graph, &landmarker));
            match fitted {
                Ok(fit) => eprintln!(
                    "head graph: face points {:.1} px off, from {:.1}{}",
                    fit.after,
                    fit.before,
                    fit.tracked
                        .map_or_else(String::new, |miss| format!(", {miss:.1} once tracked"))
                ),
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
            let store = catchlight_project_sqlite::ClpFile::create(&self.output)?;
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
        println!("{USAGE}");
        return Ok(());
    }
    let rig = parse(args)?;
    rig.run()?;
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
            "girl.psd",
            "-o",
            "out/girl.clp",
            "--without",
            "blush",
            "--without",
            "hair-shadow",
            "--without",
            "clothing-shadows",
            "--without",
            "hair-tuning",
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
            source: "girl.psd".into(),
            output: "out/girl.clp".into(),
            options: Options {
                blush: false,
                hair_shadow: false,
                clothing_shadows: false,
                tune_hair: false,
            },
            draw: Some(Draw {
                service: ImageService::OpenAi,
                model: Some("image-model".to_owned()),
            }),
            mouth_sheet: Some("mouths.png".into()),
            closed_eyes: Some("eyes.png".into()),
            head_graph: Some("heads.png".into()),
            no_head_graph: false,
            tuning: vec!["gaze_x=0.3".parse().unwrap()],
        };
        assert_eq!(rig.unwrap(), wanted);
    }

    #[test]
    fn a_gemini_drawing_is_read() {
        for list in [
            &["girl.psd", "-o", "girl.clm", "--gemini"] as &[_],
            &[
                "girl.psd",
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
            (&["girl.psd"], "needs -o"),
            (&["girl.psd", "-o"], "needs a value"),
            (&["girl.psd", "-o", "girl.json"], ".clm extension"),
            (&["girl.psd", "other.psd"], "unexpected argument"),
            (&["girl.psd", "--fast"], "unknown flag"),
            (&["girl.psd", "--without", "face"], "no step \"face\""),
            (&["girl.psd", "--tune", "nope=1"], "no tuning \"nope\""),
            (&["girl.psd", "--gpt", "--gemini"], "choose one of"),
            (
                &[
                    "girl.psd",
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
                &["girl.psd", "--gemini", "--gpt-model", "m"],
                "choose one of",
            ),
        ] {
            let message = parsed(list).unwrap_err().to_string();
            assert!(message.contains(wanted), "{message}");
        }
    }
}
