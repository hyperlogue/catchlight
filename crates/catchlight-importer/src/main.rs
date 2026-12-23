//! Standalone importer entry point; built only with the `cli` feature.
//! Conversion lives in the library; this target owns arguments and file IO.
//! Recognized container magic takes precedence over extensions. Extensions
//! only select the validator when no signature is recognized; they never
//! bypass its validation.
use anyhow::{Context, Result, bail};
use clap::Parser;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Every failure, as in `catchlight-cli`.
const EXIT_ERROR: u8 = 2;

const AFTER_HELP: &str = "\
Existing outputs are refused.

Exit status:
  0  the import succeeded
  2  it failed";

#[derive(Parser)]
#[command(
    name = "catchlight-importer",
    about = "Convert an INX/INP model into a .clm model",
    long_about = "Convert an INX/INP model into a .clm model.\n\nThe format is detected by magic \
                  bytes, then by extension.",
    after_help = AFTER_HELP,
    after_long_help = AFTER_HELP
)]
struct Args {
    /// The INX/INP file.
    input: PathBuf,
    /// Output model (default: the input with a .clm extension).
    #[arg(short = 'o', long = "out")]
    output: Option<PathBuf>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    match detect(&args.input).and_then(|()| import(&args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("catchlight-importer: {error:#}");
            ExitCode::from(EXIT_ERROR)
        }
    }
}

/// Refuses an input that neither its magic nor its extension marks as INX/INP.
fn detect(input: &Path) -> Result<()> {
    let mut magic = Vec::with_capacity(8);
    let reading = || format!("reading {}", input.display());
    std::fs::File::open(input)
        .with_context(reading)?
        .take(8)
        .read_to_end(&mut magic)
        .with_context(reading)?;
    if magic == b"TRNSRTS\0" {
        return Ok(());
    }
    if magic == b"NYANPASU" {
        bail!(
            "{} is already a Catchlight .clm model; no import is needed",
            input.display()
        );
    }
    match input
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("inx" | "inp") => Ok(()),
        _ => bail!(
            "cannot detect the format of {}; expected INX/INP",
            input.display()
        ),
    }
}

fn import(args: &Args) -> Result<()> {
    let reading = || format!("reading {}", args.input.display());
    let file = std::fs::File::open(&args.input).with_context(reading)?;
    let importing = || format!("importing {}", args.input.display());
    // The parser bounds every section against its load budget before reading it.
    let parsed = catchlight_importer::InxModel::parse(std::io::BufReader::new(file))
        .with_context(importing)?;
    let model = catchlight_importer::import_inx_model(&parsed).with_context(importing)?;
    let output = args
        .output
        .clone()
        .unwrap_or_else(|| args.input.with_extension("clm"));
    let bytes = model.to_clm_bytes()?;
    write_new(&output, &bytes)?;
    eprintln!("wrote {} ({} bytes)", output.display(), bytes.len());
    Ok(())
}

/// Refuses an existing `path`. The bytes land under a temporary name first,
/// so a failed write leaves nothing at `path` to block the retry.
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let writing = || format!("writing {}", path.display());
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut builder = tempfile::Builder::new();
    builder.prefix(".catchlight-importer-");
    // tempfile's own default is owner-only; a new output takes the umask's.
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let mut file = builder.tempfile_in(dir).with_context(writing)?;
    file.write_all(bytes).with_context(writing)?;
    file.as_file().sync_all().with_context(writing)?;
    file.persist_noclobber(path)
        .map_err(|e| e.error)
        .with_context(|| format!("creating {}", path.display()))?;
    #[cfg(unix)]
    std::fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .with_context(writing)?;
    Ok(())
}
