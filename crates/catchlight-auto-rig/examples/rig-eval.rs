//! Evaluates `catchlight-auto-rig` across a local corpus of layered characters:
//! timings, finite pose geometry, painted triangle folds, optional byte-for-byte
//! determinism checks, and optional per-step ablation.

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    match real::run() {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::FAILURE,
        Err(err) => {
            eprintln!("error: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod real {
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use catchlight_auto_rig::{Character, ExpressionArt, Step, images};
    use catchlight_core::geometry::EvaluatedGeometry;
    use catchlight_core::{Model, ModelNodeKind, NodeId, ParamId, Puppet};
    use glam::Vec2;
    use rayon::prelude::*;

    struct Options {
        corpus: PathBuf,
        determinism: bool,
        ablate: bool,
        filter: Option<String>,
    }

    struct FoldSummary {
        part: String,
        pose: String,
        triangles: usize,
        area_pct: f64,
    }

    struct Entry {
        name: String,
        path: PathBuf,
    }

    struct Outcome {
        name: String,
        elapsed_ms: u128,
        clm_bytes: usize,
        deterministic: Option<bool>,
        folds: Vec<FoldSummary>,
        failure: Option<String>,
    }

    const YAW_PITCH_GRID: &[(f32, f32)] = &[
        (-30.0, -30.0),
        (-30.0, 0.0),
        (-30.0, 30.0),
        (0.0, -30.0),
        (0.0, 30.0),
        (30.0, -30.0),
        (30.0, 0.0),
        (30.0, 30.0),
    ];

    const EXTRA_POSES: &[(&str, &[(&str, f32)])] = &[
        ("rest", &[]),
        ("roll-l", &[("head_roll", -30.0)]),
        ("roll-r", &[("head_roll", 30.0)]),
        (
            "blink-0",
            &[("eye_left_open", 0.0), ("eye_right_open", 0.0)],
        ),
        (
            "blink-12",
            &[("eye_left_open", 0.12), ("eye_right_open", 0.12)],
        ),
        (
            "blink-20",
            &[("eye_left_open", 0.2), ("eye_right_open", 0.2)],
        ),
        (
            "blink-50",
            &[("eye_left_open", 0.5), ("eye_right_open", 0.5)],
        ),
        (
            "shut-smiling",
            &[
                ("eye_left_open", 0.0),
                ("eye_right_open", 0.0),
                ("eye_left_smile", 1.0),
                ("eye_right_smile", 1.0),
            ],
        ),
        (
            "shut-sad",
            &[
                ("eye_left_open", 0.0),
                ("eye_right_open", 0.0),
                ("eye_left_smile", -1.0),
                ("eye_right_smile", -1.0),
            ],
        ),
        ("gaze-l", &[("gaze_x", -1.0)]),
        ("gaze-r", &[("gaze_x", 1.0)]),
        ("mouth-open", &[("mouth_open", 1.0)]),
        (
            "shrug",
            &[("shoulder_left_lift", 1.0), ("shoulder_right_lift", 1.0)],
        ),
        (
            "slump",
            &[("shoulder_left_lift", -1.0), ("shoulder_right_lift", -1.0)],
        ),
        (
            "arms-in",
            &[("elbow_left_bend", 1.0), ("elbow_right_bend", 1.0)],
        ),
        (
            "arms-out",
            &[("elbow_left_bend", -1.0), ("elbow_right_bend", -1.0)],
        ),
    ];

    const fn usage() -> &'static str {
        "usage: rig-eval <corpus-dir> [--determinism] [--ablate] [--filter <substring>]"
    }

    fn parse_args() -> Result<Options, String> {
        let mut args = std::env::args().skip(1);
        let first = args.next().ok_or_else(|| usage().to_owned())?;
        if first == "--help" || first == "-h" {
            println!("{}", usage());
            std::process::exit(0);
        }
        let mut options = Options {
            corpus: PathBuf::from(first),
            determinism: false,
            ablate: false,
            filter: None,
        };
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--determinism" => options.determinism = true,
                "--ablate" => options.ablate = true,
                "--filter" => {
                    let value = args.next().ok_or_else(|| usage().to_owned())?;
                    options.filter = Some(value);
                }
                _ => return Err(format!("unknown flag {arg:?}\n{}", usage())),
            }
        }
        Ok(options)
    }

    fn discover(corpus: &Path, filter: Option<&str>) -> Result<Vec<Entry>, String> {
        if corpus.join("layers.json").is_file() {
            let name = corpus
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("character")
                .to_owned();
            return Ok(vec![Entry {
                name,
                path: corpus.to_path_buf(),
            }]);
        }
        let read_dir = std::fs::read_dir(corpus)
            .map_err(|err| format!("reading corpus {}: {err}", corpus.display()))?;
        let mut entries = Vec::new();
        for item in read_dir {
            let item = item.map_err(|err| format!("reading corpus entry: {err}"))?;
            let path = item.path();
            if !path.is_dir() {
                continue;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            if let Some(needle) = filter
                && !name.contains(needle)
            {
                continue;
            }
            let direct = path.join("layers.json");
            let nested = path.join("layers").join("layers.json");
            if direct.is_file() {
                entries.push(Entry { name, path });
            } else if nested.is_file() {
                entries.push(Entry {
                    name,
                    path: path.join("layers"),
                });
            }
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        if entries.is_empty() {
            return Err(format!(
                "no character folders with layers.json found under {}",
                corpus.display()
            ));
        }
        Ok(entries)
    }

    fn evaluate_pose(model: &Model, params: &[(&str, f32)]) -> Puppet {
        let mut puppet = Puppet::new(model);
        puppet.set_motion_responses_enabled(false);
        for &(name, value) in params {
            if let Ok(id) = ParamId::new(name)
                && model.param_ids().contains(&id)
            {
                puppet.set_param_value(&id, value);
            }
        }
        puppet.tick(model, 0.0);
        puppet
    }

    fn tri_area(a: Vec2, b: Vec2, c: Vec2) -> f32 {
        0.5 * ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x))
    }

    fn check_finite(model: &Model, pose_name: &str, puppet: &Puppet) -> Result<(), String> {
        let geom = EvaluatedGeometry::new(model, puppet)
            .map_err(|err| format!("pose {pose_name}: {err}"))?;
        for id in model.node_ids() {
            let Some(node) = model.node(id) else {
                continue;
            };
            if !matches!(
                node.kind,
                ModelNodeKind::Part(_) | ModelNodeKind::MeshGroup(_)
            ) {
                continue;
            }
            let mesh = geom
                .mesh(id)
                .map_err(|err| format!("pose {pose_name} node {id}: {err}"))?;
            mesh.world_bounds()
                .map_err(|err| format!("pose {pose_name} node {id}: {err}"))?;
            for vertex in mesh.vertices() {
                if !vertex.world.is_finite() {
                    return Err(format!(
                        "pose {pose_name} node {id}: non-finite vertex {}",
                        vertex.index
                    ));
                }
            }
        }
        Ok(())
    }

    fn measure_folds(model: &Model) -> Result<Vec<FoldSummary>, String> {
        let rest_puppet = evaluate_pose(model, &[]);
        check_finite(model, "rest", &rest_puppet)?;
        let rest_geom = EvaluatedGeometry::new(model, &rest_puppet)
            .map_err(|err| format!("rest geometry: {err}"))?;

        let face_id = NodeId::new("face").map_err(|err| format!("face node id: {err}"))?;
        let face_bounds = rest_geom
            .mesh(&face_id)
            .and_then(|m| m.world_bounds())
            .map_err(|err| format!("face bounds: {err}"))?
            .ok_or_else(|| "face mesh has no triangles".to_owned())?;
        let unit = f64::from((face_bounds.max.x - face_bounds.min.x) * 0.5).max(1.0);
        let unit_sq = unit * unit;
        let head_floor = face_bounds.min.y - 0.2 * unit as f32;

        // Pre-evaluate extra poses for finite geometry.
        for &(pose_name, params) in EXTRA_POSES {
            let puppet = evaluate_pose(model, params);
            check_finite(model, pose_name, &puppet)?;
        }

        // Pre-evaluate yaw/pitch grid for finite geometry and fold detection.
        let mut grid_puppets = Vec::with_capacity(YAW_PITCH_GRID.len());
        for &(yaw, pitch) in YAW_PITCH_GRID {
            let pose_name = format!("y{yaw:+.0} p{pitch:+.0}");
            let puppet = evaluate_pose(model, &[("head_yaw", yaw), ("head_pitch", pitch)]);
            check_finite(model, &pose_name, &puppet)?;
            grid_puppets.push((pose_name, puppet));
        }

        let mut summaries = Vec::new();
        for id in model.node_ids() {
            let Some(node) = model.node(id) else {
                continue;
            };
            let ModelNodeKind::Part(part) = &node.kind else {
                continue;
            };
            let Some(albedo_id) = part.albedo() else {
                continue;
            };
            let Some(texture) = model.texture(albedo_id) else {
                continue;
            };
            let Ok(rest_mesh) = rest_geom.mesh(id) else {
                continue;
            };
            if rest_mesh.triangle_count() == 0 {
                continue;
            }
            let Ok(Some(bounds)) = rest_mesh.world_bounds() else {
                continue;
            };
            if bounds.max.y < head_floor {
                continue;
            }
            let Ok(image) = images::read(&texture.data, id.as_str()) else {
                continue;
            };
            let (h, w) = image.shape();
            if h == 0 || w == 0 {
                continue;
            }

            let rest_pos: Vec<Vec2> = rest_mesh.vertices().map(|v| v.world.truncate()).collect();
            let uvs = rest_mesh.uvs();
            let sample_alpha = |uv: Vec2| -> u8 {
                let x = ((uv.x * w as f32) as isize).clamp(0, (w - 1) as isize) as usize;
                let y = ((uv.y * h as f32) as isize).clamp(0, (h - 1) as isize) as usize;
                image[(y, x)][3]
            };

            let painted_tris: Vec<([usize; 3], f32)> = rest_mesh
                .triangles()
                .filter_map(|(_, [i0, i1, i2])| {
                    let tri = [i0 as usize, i1 as usize, i2 as usize];
                    let area = tri_area(rest_pos[tri[0]], rest_pos[tri[1]], rest_pos[tri[2]]);
                    if area.abs() <= 1e-3 {
                        return None;
                    }
                    let u = [uvs[tri[0]], uvs[tri[1]], uvs[tri[2]]];
                    let samples = [
                        (u[0] + u[1] + u[2]) / 3.0,
                        (u[0] * 4.0 + u[1] + u[2]) / 6.0,
                        (u[0] + u[1] * 4.0 + u[2]) / 6.0,
                        (u[0] + u[1] + u[2] * 4.0) / 6.0,
                    ];
                    samples
                        .into_iter()
                        .any(|uv| sample_alpha(uv) > 40)
                        .then_some((tri, area))
                })
                .collect();

            if painted_tris.is_empty() {
                continue;
            }

            let mut worst: Option<FoldSummary> = None;
            for (pose_name, puppet) in &grid_puppets {
                let Ok(geom) = EvaluatedGeometry::new(model, puppet) else {
                    continue;
                };
                let Ok(mesh) = geom.mesh(id) else {
                    continue;
                };
                let posed: Vec<Vec2> = mesh.vertices().map(|v| v.world.truncate()).collect();
                let mut count = 0usize;
                let mut folded_area = 0.0f64;
                for &(tri, rest_area) in &painted_tris {
                    let posed_area = tri_area(posed[tri[0]], posed[tri[1]], posed[tri[2]]);
                    if rest_area * posed_area <= 0.0 {
                        count += 1;
                        folded_area += f64::from(posed_area.abs());
                    }
                }
                if count > 0 {
                    let area_pct = 100.0 * folded_area / unit_sq;
                    let replace = worst.as_ref().is_none_or(|prev| area_pct > prev.area_pct);
                    if replace {
                        worst = Some(FoldSummary {
                            part: id.as_str().to_owned(),
                            pose: pose_name.clone(),
                            triangles: count,
                            area_pct,
                        });
                    }
                }
            }
            if let Some(summary) = worst {
                summaries.push(summary);
            }
        }
        summaries.sort_by(|a, b| b.area_pct.total_cmp(&a.area_pct));
        Ok(summaries)
    }

    fn build_clm(path: &Path) -> Result<(Model, Vec<u8>), String> {
        let character = Character::read_layer_stack(path).map_err(|err| err.to_string())?;
        let guides = character
            .guides(&ExpressionArt::default())
            .map_err(|err| err.to_string())?;
        let model = character
            .build_with_guides(&guides)
            .map_err(|err| err.to_string())?;
        let bytes = model.to_clm_bytes().map_err(|err| err.to_string())?;
        Ok((model, bytes))
    }

    fn eval_entry(entry: &Entry, determinism: bool) -> (Outcome, Option<Vec<u8>>) {
        let start = Instant::now();
        let (model, bytes) = match build_clm(&entry.path) {
            Ok(pair) => pair,
            Err(err) => {
                return (
                    Outcome {
                        name: entry.name.clone(),
                        elapsed_ms: start.elapsed().as_millis(),
                        clm_bytes: 0,
                        deterministic: None,
                        folds: Vec::new(),
                        failure: Some(err),
                    },
                    None,
                );
            }
        };
        let elapsed_ms = start.elapsed().as_millis();

        let folds = match measure_folds(&model) {
            Ok(folds) => folds,
            Err(err) => {
                return (
                    Outcome {
                        name: entry.name.clone(),
                        elapsed_ms,
                        clm_bytes: bytes.len(),
                        deterministic: None,
                        folds: Vec::new(),
                        failure: Some(err),
                    },
                    Some(bytes),
                );
            }
        };

        let deterministic = if determinism {
            match build_clm(&entry.path) {
                Ok((_, second)) => Some(bytes == second),
                Err(err) => {
                    return (
                        Outcome {
                            name: entry.name.clone(),
                            elapsed_ms,
                            clm_bytes: bytes.len(),
                            deterministic: Some(false),
                            folds,
                            failure: Some(format!("determinism rerun failed: {err}")),
                        },
                        Some(bytes),
                    );
                }
            }
        } else {
            None
        };

        let failure = if deterministic == Some(false) {
            Some("non-deterministic .clm bytes across identical builds".to_owned())
        } else {
            None
        };

        let clm_bytes = bytes.len();
        (
            Outcome {
                name: entry.name.clone(),
                elapsed_ms,
                clm_bytes,
                deterministic,
                folds,
                failure,
            },
            Some(bytes),
        )
    }

    fn run_ablation(entries: &[Entry], baselines: &[Option<Vec<u8>>]) {
        println!("\nStep ablation (playback .clm bytes; Tuning applies to Project builds only):");
        for step in Step::ALL {
            if step == Step::Tuning {
                continue;
            }
            let counts: Vec<(bool, Option<String>)> = entries
                .par_iter()
                .zip(baselines.par_iter())
                .map(|(entry, baseline)| {
                    let Some(baseline) = baseline else {
                        return (false, None);
                    };
                    let res = Character::read_layer_stack(&entry.path).and_then(|c| {
                        let c = c.without(step);
                        let guides = c.guides(&ExpressionArt::default())?;
                        let model = c.build_with_guides(&guides)?;
                        Ok(model.to_clm_bytes())
                    });
                    match res {
                        Ok(Ok(bytes)) => (bytes != *baseline, None),
                        Ok(Err(err)) => (false, Some(format!("{}: {err}", entry.name))),
                        Err(err) => (false, Some(format!("{}: {err}", entry.name))),
                    }
                })
                .collect();

            let changed = counts.iter().filter(|(diff, _)| *diff).count();
            let errors: Vec<&str> = counts
                .iter()
                .filter_map(|(_, err)| err.as_deref())
                .collect();
            let total = baselines.iter().filter(|b| b.is_some()).count();
            let tag = if changed == 0 { "  [0 IMPACT]" } else { "" };
            println!("  {:<14} changed {changed:>2}/{total:<2}{tag}", step.name());
            for err in errors {
                println!("    error: {err}");
            }
        }
    }

    pub fn run() -> Result<bool, String> {
        let options = parse_args()?;
        let entries = discover(&options.corpus, options.filter.as_deref())?;
        let started = Instant::now();

        let results: Vec<(Outcome, Option<Vec<u8>>)> = entries
            .par_iter()
            .map(|entry| eval_entry(entry, options.determinism))
            .collect();

        let mut passed = true;
        let mut baselines = Vec::with_capacity(results.len());
        for (outcome, bytes) in results {
            baselines.push(bytes);
            if let Some(failure) = &outcome.failure {
                passed = false;
                println!(
                    "{:<18} FAIL  ({} ms): {failure}",
                    outcome.name, outcome.elapsed_ms
                );
                continue;
            }
            let det = match outcome.deterministic {
                Some(true) => " det:ok",
                Some(false) => " det:FAIL",
                None => "",
            };
            let folds = if outcome.folds.is_empty() {
                "no folds".to_owned()
            } else {
                outcome
                    .folds
                    .iter()
                    .take(4)
                    .map(|f| {
                        format!(
                            "{} {:.2}% ({} tris @ {})",
                            f.part, f.area_pct, f.triangles, f.pose
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let kb = outcome.clm_bytes as f64 / 1024.0;
            println!(
                "{:<18} {:>5} ms  {:>7.1} KB{det}  {folds}",
                outcome.name, outcome.elapsed_ms, kb
            );
        }

        println!(
            "\nEvaluated {} character(s) in {:.2}s",
            entries.len(),
            started.elapsed().as_secs_f64()
        );

        if options.ablate {
            run_ablation(&entries, &baselines);
        }

        Ok(passed)
    }
}
