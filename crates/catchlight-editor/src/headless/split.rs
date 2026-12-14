use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use catchlight_auto_rig::expressions::{decode, on_white, small_enough};
use catchlight_auto_rig::grid::Rgba8;
use catchlight_auto_rig::ops::pil;
use catchlight_editor_server::ImageModel;
use catchlight_editor_server::split;

const USAGE: &str = "\
usage: catchlight-editor split <drawing> -o <folder> [options]

Splits a character drawing into a layer directory with a Gemini image
model (Nano Banana): two paid requests, the body and then the face from the
body's head layer. The folder it writes is a source for
`catchlight-editor rig`. The layers each request returned are kept in the
folder's body and face, as layer_0.png to layer_9.png. The key is set with
`catchlight-editor config set-key --gemini`. No editor needs to be running.

  -o, --output <folder>      the layer folder to write
  --gemini-model <model>     use this model instead of the saved one
  --body <folder>            use these body layers; not requested again
  --face <folder>            use these face layers; not requested again
  --enlarge <times>          enlarge the canvas up to this many times, so the
                             face keeps the detail it was drawn at; 1 keeps
                             the body request's size (default 2)";

#[derive(Debug, PartialEq)]
struct Split {
    drawing: PathBuf,
    output: PathBuf,
    model: Option<String>,
    body: Option<PathBuf>,
    face: Option<PathBuf>,
    enlarge: f64,
}

fn parse(args: &[OsString]) -> Result<Split> {
    let (mut drawing, mut output) = (None, None);
    let (mut model, mut body, mut face) = (None, None, None);
    let mut enlarge = split::ENLARGE;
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
            "--gemini-model" => model = Some(text(value()?)?),
            "--body" => body = Some(PathBuf::from(value()?)),
            "--face" => face = Some(PathBuf::from(value()?)),
            "--enlarge" => {
                let times = text(value()?)?.parse().ok();
                let times = times.filter(|times: &f64| (1.0..=8.0).contains(times));
                enlarge = times.ok_or_else(|| anyhow!("--enlarge takes 1 to 8\n\n{USAGE}"))?;
            }
            _ if flag.starts_with('-') => bail!("unknown flag {flag}\n\n{USAGE}"),
            _ if drawing.is_none() => drawing = Some(PathBuf::from(arg)),
            _ => bail!("unexpected argument {}\n\n{USAGE}", arg.to_string_lossy()),
        }
    }
    Ok(Split {
        drawing: drawing.ok_or_else(|| anyhow!("split needs a drawing\n\n{USAGE}"))?,
        output: output.ok_or_else(|| anyhow!("split needs -o <folder>\n\n{USAGE}"))?,
        model,
        body,
        face,
        enlarge,
    })
}

fn layer(folder: &Path, index: usize) -> PathBuf {
    folder.join(format!("layer_{index}.png"))
}

fn read(folder: &Path) -> Result<Vec<Rgba8>> {
    (0..split::LAYERS)
        .map(|index| {
            let path = layer(folder, index);
            let bytes = std::fs::read(&path).with_context(|| path.display().to_string())?;
            let layer = decode(&bytes, "layer", small_enough, pil::decode_rgba);
            layer.with_context(|| path.display().to_string())
        })
        .collect()
}

impl Split {
    /// The layers in `given`, or those `request` returns, which are kept in
    /// the output's `name` folder.
    fn layers(
        &self,
        name: &str,
        given: Option<&PathBuf>,
        request: impl FnOnce() -> Result<Vec<Rgba8>>,
    ) -> Result<Vec<Rgba8>> {
        if let Some(folder) = given {
            return read(folder);
        }
        let layers = request().with_context(|| format!("the {name} request"))?;
        let folder = self.output.join(name);
        std::fs::create_dir_all(&folder).with_context(|| folder.display().to_string())?;
        for (index, pixels) in layers.iter().enumerate() {
            let path = layer(&folder, index);
            std::fs::write(&path, pil::encode_png(pixels)?)
                .with_context(|| path.display().to_string())?;
        }
        eprintln!("{name} layers: {}", folder.display());
        Ok(layers)
    }

    fn run(&self) -> Result<()> {
        let bytes =
            std::fs::read(&self.drawing).with_context(|| self.drawing.display().to_string())?;
        let drawing = decode(&bytes, "drawing", small_enough, on_white)?;
        let splitter = || {
            let image_model = ImageModel::for_user()
                .ok_or_else(|| anyhow!("no per-user directory for settings; set HOME"))?;
            Ok::<_, anyhow::Error>(image_model.splitter(self.model.as_deref())?)
        };
        let body = self.layers("body", self.body.as_ref(), || {
            Ok(split::body(&*splitter()?, &drawing)?)
        })?;
        let face = self.layers("face", self.face.as_ref(), || {
            Ok(split::face(&*splitter()?, &drawing, &body)?)
        })?;
        let source = split::assemble(&drawing, &body, &face, self.enlarge)?;
        source
            .write_stack(&self.output)
            .with_context(|| format!("writing {}", self.output.display()))
    }
}

pub fn command(args: &[OsString]) -> Result<()> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let split = parse(args)?;
    split.run()?;
    println!("{}", split.output.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(list: &[&str]) -> Result<Split> {
        parse(&list.iter().map(OsString::from).collect::<Vec<_>>())
    }

    #[test]
    fn every_option_is_read() {
        let split = parsed(&[
            "girl.png",
            "-o",
            "girl",
            "--gemini-model",
            "m",
            "--body",
            "girl/body",
            "--face",
            "kept/face",
            "--enlarge",
            "3.5",
        ]);
        let wanted = Split {
            drawing: "girl.png".into(),
            output: "girl".into(),
            model: Some("m".to_owned()),
            body: Some("girl/body".into()),
            face: Some("kept/face".into()),
            enlarge: 3.5,
        };
        assert_eq!(split.unwrap(), wanted);
        let plain = parsed(&["girl.png", "-o", "girl"]).unwrap();
        assert_eq!((plain.enlarge, plain.body), (split::ENLARGE, None));
    }

    #[test]
    fn unclear_arguments_are_refused() {
        for (list, wanted) in [
            (&["-o", "girl"] as &[_], "needs a drawing"),
            (&["girl.png"], "needs -o"),
            (&["girl.png", "-o"], "needs a value"),
            (&["girl.png", "other.png"], "unexpected argument"),
            (&["girl.png", "--fast"], "unknown flag"),
            (&["girl.png", "--enlarge", "0.5"], "takes 1 to 8"),
            (&["girl.png", "--enlarge", "big"], "takes 1 to 8"),
        ] {
            let message = parsed(list).unwrap_err().to_string();
            assert!(message.contains(wanted), "{message}");
        }
    }

    #[test]
    fn layers_given_are_read_and_a_missing_one_is_named() {
        let folder = std::env::temp_dir().join(format!("catchlight-split-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        for index in 0..split::LAYERS - 1 {
            let pixels = Rgba8::new(2, 3, [index as u8, 0, 0, 255]);
            std::fs::write(layer(&folder, index), pil::encode_png(&pixels).unwrap()).unwrap();
        }
        let missing = format!("{:#}", read(&folder).unwrap_err());
        assert!(missing.contains("layer_9.png"), "{missing}");
        let last = Rgba8::new(2, 3, [9, 0, 0, 255]);
        std::fs::write(layer(&folder, 9), pil::encode_png(&last).unwrap()).unwrap();
        let layers = read(&folder).unwrap();
        assert_eq!((layers.len(), layers[9][(0, 0)]), (10, [9, 0, 0, 255]));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
