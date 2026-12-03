use std::ffi::OsString;
use std::io::{IsTerminal as _, Read as _};

use anyhow::{Context, Result, anyhow, bail};
use catchlight_editor_protocol::{ApiKeySource, ResponseBody};
use catchlight_editor_server::{ImageModel, ImageModelChange};

const USAGE: &str = "\
usage: catchlight-editor config [set-key | remove-key | set-model <model>]

Shows or changes the OpenAI settings that draw expression art, in the editor
and with `rig --gpt`. They are kept in your per-user configuration directory,
in a file only you can read. No editor needs to be running.

  set-key            save an OpenAI API key, typed at a hidden prompt or piped
                     in; OPENAI_API_KEY wins over it
  remove-key         forget the saved key
  set-model <model>  draw with this model; \"\" goes back to the default";

#[derive(Debug, PartialEq)]
enum Change {
    Show,
    SetKey,
    RemoveKey,
    SetModel(String),
}

fn parse(args: &[OsString]) -> Result<Change> {
    let words: Option<Vec<&str>> = args.iter().map(|arg| arg.to_str()).collect();
    match words.as_deref() {
        Some([]) => Ok(Change::Show),
        Some(["set-key"]) => Ok(Change::SetKey),
        Some(["remove-key"]) => Ok(Change::RemoveKey),
        Some(["set-model", model]) => Ok(Change::SetModel((*model).to_owned())),
        Some(["set-key", ..]) => bail!("pass the key at the prompt or on stdin\n\n{USAGE}"),
        _ => bail!("unexpected arguments\n\n{USAGE}"),
    }
}

fn read_key() -> Result<String> {
    if std::io::stdin().is_terminal() {
        return rpassword::prompt_password("OpenAI API key: ").context("reading the key");
    }
    let mut key = String::new();
    std::io::stdin()
        .read_to_string(&mut key)
        .context("reading the key")?;
    Ok(key)
}

pub fn command(args: &[OsString]) -> Result<()> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let change = parse(args)?;
    let image_model = ImageModel::for_user()
        .ok_or_else(|| anyhow!("no per-user directory for settings; set HOME"))?;
    let nothing = ImageModelChange::default();
    match change {
        Change::Show => {}
        Change::SetKey => image_model.change(ImageModelChange {
            key: Some(read_key()?),
            ..nothing
        })?,
        Change::RemoveKey => image_model.change(ImageModelChange {
            remove_key: true,
            ..nothing
        })?,
        Change::SetModel(model) => image_model.change(ImageModelChange {
            model: Some(model),
            ..nothing
        })?,
    }
    if let ResponseBody::ImageModel { model, key } = image_model.status()? {
        let key = match key {
            ApiKeySource::Missing => "not set",
            ApiKeySource::Saved => "saved",
            ApiKeySource::Environment => "from OPENAI_API_KEY",
        };
        println!("OpenAI API key: {key}\nimage model: {model}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_never_an_argument() {
        let parsed = |list: &[&str]| parse(&list.iter().map(OsString::from).collect::<Vec<_>>());
        assert_eq!(parsed(&[]).unwrap(), Change::Show);
        assert_eq!(parsed(&["set-key"]).unwrap(), Change::SetKey);
        let model = Change::SetModel("a-model".to_owned());
        assert_eq!(parsed(&["set-model", "a-model"]).unwrap(), model);
        let refused = parsed(&["set-key", "test-Zq7X"]).unwrap_err().to_string();
        assert!(refused.contains("on stdin") && !refused.contains("Zq7X"));
    }
}
