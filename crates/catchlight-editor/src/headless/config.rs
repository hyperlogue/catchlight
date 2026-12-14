use std::ffi::OsString;
use std::io::{IsTerminal as _, Read as _};

use anyhow::{Context, Result, anyhow, bail};
use catchlight_editor_protocol::ApiKeySource;
use catchlight_editor_server::{ImageModel, ImageModelChange, ImageService, ImageServiceStatus};

const USAGE: &str = "\
usage: catchlight-editor config [set-key | remove-key | set-model <model>] [--gemini]

Shows or changes the Editor's image-model settings. The default is OpenAI
for `rig --gpt`. Use --gemini for Google's settings, used by `split` and
`rig --gemini`. Settings are kept in your per-user configuration directory,
in a file only you can read. No editor needs to be running.

  set-key            save an API key, typed at a hidden prompt or piped in;
                     OPENAI_API_KEY or GEMINI_API_KEY wins over it
  remove-key         forget the saved key
  set-model <model>  draw with this model; \"\" goes back to the default
  --gemini           change the Gemini settings instead of OpenAI's";

#[derive(Debug, PartialEq)]
enum Change {
    Show,
    SetKey,
    RemoveKey,
    SetModel(String),
}

fn parse(args: &[OsString]) -> Result<(ImageService, Change)> {
    let gemini = args.iter().any(|arg| arg == "--gemini");
    let service = if gemini {
        ImageService::Gemini
    } else {
        ImageService::OpenAi
    };
    let args = args.iter().filter(|arg| *arg != "--gemini");
    let words: Option<Vec<&str>> = args.map(|arg| arg.to_str()).collect();
    let change = match words.as_deref() {
        Some([]) => Change::Show,
        Some(["set-key"]) => Change::SetKey,
        Some(["remove-key"]) => Change::RemoveKey,
        Some(["set-model", model]) => Change::SetModel((*model).to_owned()),
        Some(["set-key", ..]) => bail!("pass the key at the prompt or on stdin\n\n{USAGE}"),
        _ => bail!("unexpected arguments\n\n{USAGE}"),
    };
    Ok((service, change))
}

fn read_key(service: ImageService) -> Result<String> {
    if std::io::stdin().is_terminal() {
        let prompt = match service {
            ImageService::OpenAi => "OpenAI API key: ",
            ImageService::Gemini => "Gemini API key: ",
        };
        return rpassword::prompt_password(prompt).context("reading the key");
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
    let (service, change) = parse(args)?;
    let image_model = ImageModel::for_user()
        .ok_or_else(|| anyhow!("no per-user directory for settings; set HOME"))?;
    let nothing = ImageModelChange {
        service,
        ..ImageModelChange::default()
    };
    match change {
        Change::Show => {}
        Change::SetKey => image_model.change(ImageModelChange {
            key: Some(read_key(service)?),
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
    for (service, name) in [
        (ImageService::OpenAi, "OpenAI"),
        (ImageService::Gemini, "Gemini"),
    ] {
        let ImageServiceStatus { model, key } = image_model.status_of(service)?;
        let key = match key {
            ApiKeySource::Missing => "not set".to_owned(),
            ApiKeySource::Saved => "saved".to_owned(),
            ApiKeySource::Environment => format!("from {}", service.key_variable()),
        };
        println!("{name} API key: {key}\n{name} image model: {model}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_never_an_argument() {
        let parsed = |list: &[&str]| parse(&list.iter().map(OsString::from).collect::<Vec<_>>());
        let (openai, gemini) = (ImageService::OpenAi, ImageService::Gemini);
        assert_eq!(parsed(&[]).unwrap(), (openai, Change::Show));
        assert_eq!(parsed(&["set-key"]).unwrap(), (openai, Change::SetKey));
        let model = Change::SetModel("a-model".to_owned());
        assert_eq!(parsed(&["set-model", "a-model"]).unwrap(), (openai, model));
        let refused = parsed(&["set-key", "test-Zq7X"]).unwrap_err().to_string();
        assert!(refused.contains("on stdin") && !refused.contains("Zq7X"));
        assert_eq!(
            parsed(&["--gemini", "set-key"]).unwrap(),
            (gemini, Change::SetKey)
        );
        let model = Change::SetModel("a-model".to_owned());
        let parsed_model = parsed(&["set-model", "--gemini", "a-model"]).unwrap();
        assert_eq!(parsed_model, (gemini, model));
        assert_eq!(parsed(&["--gemini"]).unwrap(), (gemini, Change::Show));
        assert!(parsed(&["remove-key", "--openai"]).is_err());
    }
}
