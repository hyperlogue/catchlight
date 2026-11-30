use std::ffi::OsString;
use std::path::{Path, PathBuf, absolute};
use std::process::Command;

use crate::error::{Result, RigError};

#[derive(Debug, Clone)]
pub struct Decompose {
    pub checkout: PathBuf,
    pub python: PathBuf,
    pub quantized: bool,
    pub args: Vec<OsString>,
}

const fn refused<T>(message: String) -> Result<T> {
    Err(RigError::Source(message))
}

#[must_use]
pub fn is_picture(path: &Path) -> bool {
    let kinds = ["png", "jpg", "jpeg", "webp"];
    path.extension()
        .is_some_and(|ext| kinds.iter().any(|kind| ext.eq_ignore_ascii_case(kind)))
}

impl Decompose {
    pub fn run(&self, picture: &Path, layers: &Path) -> Result<PathBuf> {
        let script = if self.quantized {
            "inference/scripts/inference_psd_quantized.py"
        } else {
            "inference/scripts/inference_psd.py"
        };
        if !self.checkout.join(script).is_file() {
            let checkout = self.checkout.display();
            return refused(format!("{checkout}: expected a See-through checkout"));
        }
        let Some(stem) = picture.file_stem().filter(|_| picture.is_file()) else {
            return refused(format!("{}: no such picture", picture.display()));
        };
        std::fs::create_dir_all(layers)?;
        let layers = absolute(layers)?;
        let named = self.python.components().count() == 1;
        let python = if named {
            self.python.clone()
        } else {
            absolute(&self.python)?
        };
        let status = Command::new(&python)
            .arg(script)
            .arg("--srcp")
            .arg(absolute(picture)?)
            .arg("--save_dir")
            .arg(&layers)
            .args(&self.args)
            .current_dir(&self.checkout)
            .status();
        let status = match status {
            Ok(status) => status,
            Err(error) => {
                return refused(format!("{}: {error}", python.display()));
            }
        };
        if !status.success() {
            return refused(format!("See-through stopped with {status}"));
        }
        let result = layers.join(stem);
        if !result.join("optimized/info.json").is_file() {
            let result = result.display();
            return refused(format!("See-through wrote no layers to {result}"));
        }
        Ok(result)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;

    const SCRIPT: &str = "\
[ \"$1\" = --srcp ] && [ \"$3\" = --save_dir ] && [ \"$5 $6\" = '--seed 4' ] || exit 3
out=\"$4/$(basename \"$2\" .png)/optimized\"
mkdir -p \"$out\"
[ -s \"$2\" ] && echo '{}' > \"$out/info.json\"
exit 0
";

    #[test]
    fn a_checkout_splits_a_picture() {
        let name = format!("catchlight-rig-decompose-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let scripts = root.join("checkout/inference/scripts");
        fs::create_dir_all(&scripts).unwrap();
        let picture = root.join("girl.png");
        let mut decompose = Decompose {
            checkout: root.join("checkout"),
            python: "sh".into(),
            quantized: true,
            args: ["--seed", "4"].map(OsString::from).into(),
        };
        let run = |decompose: &Decompose| decompose.run(&picture, &root.join("layers"));
        let refusal = |decompose: &Decompose| run(decompose).unwrap_err().to_string();

        assert!(refusal(&decompose).contains("See-through checkout"));
        fs::write(scripts.join("inference_psd_quantized.py"), SCRIPT).unwrap();
        assert!(refusal(&decompose).contains("no such picture"));
        fs::write(&picture, "").unwrap();
        assert!(refusal(&decompose).contains("wrote no layers"));
        fs::write(&picture, "a drawing").unwrap();
        assert_eq!(run(&decompose).unwrap(), root.join("layers/girl"));
        decompose.args.clear();
        assert!(refusal(&decompose).contains("stopped with"));
        fs::remove_dir_all(&root).unwrap();
    }
}
