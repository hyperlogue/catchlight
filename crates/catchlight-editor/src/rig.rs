use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use catchlight_editor_server::{FileStorage, Storage};
use catchlight_rig::decompose::{Decompose, is_picture};
use catchlight_rig::image_edit::{GptEditor, ImageEditor};
use catchlight_rig::{ExpressionArt, SeeThrough, build_model};

const USAGE: &str = "\
usage: catchlight-editor rig <source> -o <model.clm> [options]

Builds a rigged model from the layers See-through splits a character drawing
into: its colour PSD, its layer directory, or, with --see-through, a picture.
No editor needs to be running.

  -o, --output <file>          the .clm to write
  --see-through <dir>          a See-through checkout, which splits a picture
  --see-through-python <path>  its Python interpreter (default python)
  --see-through-args <args>    more arguments for its script, quoted as one
  --quantized                  run its 4-bit script, for 8 GB GPUs
  --layers <dir>               where to keep a picture's layers
                               (default: the output's name with -layers)
  --gpt <model>                draw the mouth shapes and closed eyes with this
                               GPT Image model: two paid edits, one for each;
                               needs OPENAI_API_KEY
  --mouth-sheet <file>         use a nine-mouth sheet drawn earlier
  --closed-eyes <file>         use a closed-eye picture drawn earlier";

#[derive(Debug, Default, PartialEq)]
struct Rig {
    source: PathBuf,
    output: PathBuf,
    see_through: Option<PathBuf>,
    python: Option<PathBuf>,
    args: Vec<OsString>,
    quantized: bool,
    layers: Option<PathBuf>,
    gpt: Option<String>,
    mouth_sheet: Option<PathBuf>,
    closed_eyes: Option<PathBuf>,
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
            "--see-through" => rig.see_through = Some(value()?.into()),
            "--see-through-python" => rig.python = Some(value()?.into()),
            "--see-through-args" => {
                let words = shlex::split(&text(value()?)?);
                let words = words.ok_or_else(|| anyhow!("{flag}: unbalanced quotes"))?;
                rig.args = words.into_iter().map(OsString::from).collect();
            }
            "--quantized" => rig.quantized = true,
            "--layers" => rig.layers = Some(value()?.into()),
            "--gpt" => rig.gpt = Some(text(value()?)?),
            "--mouth-sheet" => rig.mouth_sheet = Some(value()?.into()),
            "--closed-eyes" => rig.closed_eyes = Some(value()?.into()),
            _ if flag.starts_with('-') => bail!("unknown flag {flag}\n\n{USAGE}"),
            _ if source.is_none() => source = Some(PathBuf::from(arg)),
            _ => bail!("unexpected argument {}\n\n{USAGE}", arg.to_string_lossy()),
        }
    }
    rig.source = source.ok_or_else(|| anyhow!("rig needs a source\n\n{USAGE}"))?;
    rig.output = output.ok_or_else(|| anyhow!("rig needs -o <model.clm>\n\n{USAGE}"))?;
    if !rig
        .output
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("clm"))
    {
        bail!("the output must have the .clm extension");
    }
    Ok(rig)
}

fn read(path: Option<&PathBuf>) -> Result<Option<Vec<u8>>> {
    path.map(|path| std::fs::read(path).with_context(|| path.display().to_string()))
        .transpose()
}

impl Rig {
    fn layers(&self) -> Result<PathBuf> {
        if !is_picture(&self.source) {
            return Ok(self.source.clone());
        }
        let Some(checkout) = &self.see_through else {
            bail!("a picture needs --see-through");
        };
        let layers = self.layers.clone().unwrap_or_else(|| {
            let mut name = self.output.file_stem().unwrap_or_default().to_owned();
            name.push("-layers");
            self.output.with_file_name(name)
        });
        let decompose = Decompose {
            checkout: checkout.clone(),
            python: self.python.clone().unwrap_or_else(|| "python".into()),
            quantized: self.quantized,
            args: self.args.clone(),
        };
        Ok(decompose.run(&self.source, &layers)?)
    }

    fn run(&self) -> Result<()> {
        let editor = self.gpt.as_ref().map(GptEditor::from_env).transpose()?;
        let art = ExpressionArt {
            mouth_sheet: read(self.mouth_sheet.as_ref())?,
            closed_eyes: read(self.closed_eyes.as_ref())?,
            editor: editor.as_ref().map(|editor| editor as &dyn ImageEditor),
        };
        let layers = self.layers()?;
        let source = SeeThrough::read(&layers).with_context(|| layers.display().to_string())?;
        let model = build_model(&source, &art)?.to_clm_bytes()?;
        let directory = match self.output.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        std::fs::create_dir_all(directory)?;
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
            "girl.png",
            "-o",
            "out/girl.clm",
            "--see-through",
            "checkout",
            "--see-through-python",
            "venv/python",
            "--see-through-args",
            "--seed 4 --name 'a b'",
            "--quantized",
            "--layers",
            "kept",
            "--gpt",
            "image-model",
            "--mouth-sheet",
            "mouths.png",
            "--closed-eyes",
            "eyes.png",
        ]);
        let wanted = Rig {
            source: "girl.png".into(),
            output: "out/girl.clm".into(),
            see_through: Some("checkout".into()),
            python: Some("venv/python".into()),
            args: ["--seed", "4", "--name", "a b"].map(OsString::from).into(),
            quantized: true,
            layers: Some("kept".into()),
            gpt: Some("image-model".to_owned()),
            mouth_sheet: Some("mouths.png".into()),
            closed_eyes: Some("eyes.png".into()),
        };
        assert_eq!(rig.unwrap(), wanted);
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
        ] {
            let message = parsed(list).unwrap_err().to_string();
            assert!(message.contains(wanted), "{message}");
        }
        let picture = parsed(&["girl.png", "-o", "girl.clm"]).unwrap();
        let message = picture.run().unwrap_err().to_string();
        assert!(message.contains("--see-through"), "{message}");
    }
}
