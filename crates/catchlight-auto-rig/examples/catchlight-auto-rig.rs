//! Build a project from prepared layers without compiling the desktop editor.

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::path::PathBuf;

    use catchlight_auto_rig::face_landmarks::FaceLandmarker;
    use catchlight_auto_rig::{Character, ExpressionArt};
    use catchlight_project::Project;
    use catchlight_project_file::ClpFile;

    const USAGE: &str = "usage: catchlight-auto-rig <layers> -o <project.clp> [--head-graph <png>] [--hair-depth <dir>] [--tune <name=value>]...";
    let mut args = std::env::args_os().skip(1);
    let source = PathBuf::from(args.next().ok_or(USAGE)?);
    if source == std::path::Path::new("--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let mut output = None;
    let mut graph = None;
    let mut depth = None;
    let mut tuning = Vec::new();
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(USAGE)?;
        match flag.to_str() {
            Some("-o") => output = Some(PathBuf::from(value)),
            Some("--head-graph") => graph = Some(PathBuf::from(value)),
            Some("--hair-depth") => depth = Some(PathBuf::from(value)),
            Some("--tune") => tuning.push(value.to_str().ok_or(USAGE)?.parse()?),
            _ => return Err(USAGE.into()),
        }
    }
    let output = output.ok_or(USAGE)?;
    let name = output.file_stem().and_then(|s| s.to_str()).ok_or(USAGE)?;
    let mut character = Character::read_layer_stack(&source, true)?.with_tuning(tuning);
    if let Some(dir) = depth {
        let mut found = false;
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("png"))
            {
                let layer = path.file_stem().and_then(|s| s.to_str()).ok_or(USAGE)?;
                character = character.with_hair_depth(layer, &std::fs::read(&path)?)?;
                found = true;
            }
        }
        if !found {
            return Err("expected at least one PNG in --hair-depth directory".into());
        }
    }
    if let Some(graph) = graph {
        let weights = std::env::var_os("CATCHLIGHT_HRNETV2")
            .ok_or("set CATCHLIGHT_HRNETV2 to the landmark weights for --head-graph")?;
        let landmarker = FaceLandmarker::from_safetensors(&std::fs::read(weights)?)?;
        let fit = character.fit_head(&std::fs::read(graph)?, &landmarker)?;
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
    let contents = character.build_project(name, &ExpressionArt::default())?;
    Project::create(&ClpFile::create(&output)?, &contents)?;
    Ok(())
}
