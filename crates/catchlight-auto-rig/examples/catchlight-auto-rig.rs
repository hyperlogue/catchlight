//! Build a project from prepared layers without compiling the desktop editor.

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::path::PathBuf;

    use catchlight_auto_rig::face_landmarks::FaceLandmarker;
    use catchlight_auto_rig::{Character, ExpressionArt, Step};
    use catchlight_project::Project;
    use catchlight_project_file::ClpFile;

    let usage = || {
        let steps = Step::ALL.map(|step| format!("  {step:<14}{}", step.description()));
        let steps = steps.join("\n");
        format!(
            "usage: catchlight-auto-rig <layers> -o <project.clp> [--head-graph <png>] [--tune <name=value>]... [--without <step>]...\nsteps:\n{steps}"
        )
    };
    let mut args = std::env::args_os().skip(1);
    let source = PathBuf::from(args.next().ok_or_else(usage)?);
    if source == std::path::Path::new("--help") {
        println!("{}", usage());
        return Ok(());
    }
    let mut output = None;
    let mut graph = None;
    let mut tuning = Vec::new();
    let mut left_out: Vec<Step> = Vec::new();
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(usage)?;
        match flag.to_str() {
            Some("-o") => output = Some(PathBuf::from(value)),
            Some("--head-graph") => graph = Some(PathBuf::from(value)),
            Some("--tune") => tuning.push(value.to_str().ok_or_else(usage)?.parse()?),
            Some("--without") => left_out.push(value.to_str().ok_or_else(usage)?.parse()?),
            _ => return Err(usage().into()),
        }
    }
    let output = output.ok_or_else(usage)?;
    let name = output.file_stem().and_then(|s| s.to_str());
    let name = name.ok_or_else(usage)?;
    let character = Character::read_layer_stack(&source)?.with_tuning(tuning);
    let mut character = left_out.into_iter().fold(character, Character::without);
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
