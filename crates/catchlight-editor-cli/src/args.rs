//! Value parsers for flags and the input files commands read.

use std::io::Read;

use anyhow::{Context, Result, anyhow, bail};
use catchlight_editor_protocol::{
    Camera, ExportTextures, LiveInput, ModelAt, NodeKindArg, ParamId, ParamPose, PreviewBackground,
    SlotId, SlotPair,
};

pub const MAX_COMMAND_BYTES: usize = 1024 * 1024;

/// Parses as the wire does, so serde's error names the alternatives.
pub fn wire_enum<T: serde::de::DeserializeOwned>(s: &str) -> std::result::Result<T, String> {
    serde_json::from_value(serde_json::Value::String(s.to_owned())).map_err(|e| e.to_string())
}

/// `v3` a saved version, `r12` a revision, or `live`.
pub fn parse_model_at(s: &str) -> std::result::Result<ModelAt, String> {
    let number = |digits: &str| digits.parse::<u64>().ok();
    match s.split_at_checked(1) {
        _ if s == "live" => Ok(ModelAt::Live),
        Some(("v", n)) if let Some(version) = number(n) => Ok(ModelAt::Version { version }),
        Some(("r", n)) if let Some(revision) = number(n) => Ok(ModelAt::Revision { revision }),
        _ => Err(format!(
            "{s:?} is none of vN (a version), rN (a revision) or live"
        )),
    }
}

// Not a doc comment: clap would show it in place of the command's own help.
#[derive(clap::Args)]
pub struct WebpArg {
    #[arg(
        long,
        value_name = "QUALITY|lossless",
        num_args = 0..=1,
        require_equals = true,
        value_parser = parse_webp,
        help = "Store PNG and TGA textures as WebP, for a smaller file: lossless for \
                characters, lossy for a scene's background and foreground. A quality \
                of 1 to 100 makes every texture lossy, `lossless` none. Without it \
                they stay as the model holds them",
    )]
    webp: Option<Option<ExportTextures>>,
}

impl WebpArg {
    pub const fn textures(&self) -> ExportTextures {
        match self.webp {
            None => ExportTextures::Original,
            Some(None) => ExportTextures::WebpAuto,
            Some(Some(textures)) => textures,
        }
    }
}

fn parse_webp(s: &str) -> std::result::Result<ExportTextures, String> {
    if s == "lossless" {
        return Ok(ExportTextures::WebpLossless);
    }
    match s.parse() {
        Ok(quality @ 1..=100) => Ok(ExportTextures::Webp { quality }),
        _ => Err("must be a quality of 1 to 100, or lossless".into()),
    }
}

pub fn parse_kind(s: &str) -> Result<NodeKindArg> {
    Ok(match s.to_ascii_lowercase().as_str() {
        "group" => NodeKindArg::Group,
        "part" => NodeKindArg::Part,
        "composite" => NodeKindArg::Composite,
        "motion_response" => NodeKindArg::MotionResponse,
        "meshgroup" | "mesh_group" => NodeKindArg::MeshGroup,
        other => {
            bail!("unknown node kind {other:?} (group|part|composite|meshgroup|motion_response)")
        }
    })
}

pub fn parse_floats<const N: usize>(s: &str) -> Result<[f32; N]> {
    let parts: Vec<f32> = s
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<std::result::Result<_, _>>()
        .map_err(|e| anyhow!("bad number list {s:?}: {e}"))?;
    parts
        .try_into()
        .map_err(|_| anyhow!("expected {N} comma-separated numbers, got {s:?}"))
}

pub fn parse_vec2(s: &str) -> Result<[f32; 2]> {
    parse_floats::<2>(s)
}

pub fn read_json(path: &str) -> Result<String> {
    if path == "-" {
        read_command_json(std::io::stdin().lock())
    } else {
        let file = std::fs::File::open(path).with_context(|| format!("reading {path}"))?;
        read_command_json(file).with_context(|| format!("reading {path}"))
    }
}

fn read_command_json(reader: impl Read) -> Result<String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_COMMAND_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_COMMAND_BYTES {
        bail!(
            "JSON input exceeds the 1 MiB command limit; split independent edits into explicit batches"
        );
    }
    Ok(String::from_utf8(bytes)?)
}

pub fn parse_cell(s: &str) -> Result<[u32; 2]> {
    let bad = || anyhow!("cell must look like x,y, got {s:?}");
    let (x, y) = s.split_once(',').ok_or_else(bad)?;
    Ok([
        x.trim().parse().map_err(|_| bad())?,
        y.trim().parse().map_err(|_| bad())?,
    ])
}

pub fn parse_size(s: &str) -> Result<[u32; 2]> {
    let bad = || anyhow!("size must look like 512x512, got {s:?}");
    let (w, h) = s.split_once(['x', 'X']).ok_or_else(bad)?;
    Ok([
        w.trim().parse().map_err(|_| bad())?,
        h.trim().parse().map_err(|_| bad())?,
    ])
}

/// The server's working directory is not this process's.
pub fn absolute(path: &str) -> Result<String> {
    Ok(std::path::absolute(path)?.display().to_string())
}

pub fn parse_param(s: &str) -> Result<ParamPose> {
    let (id, value) = s
        .split_once('=')
        .ok_or_else(|| anyhow!("pose must look like <param id>=<value>, got {s:?}"))?;
    Ok(ParamPose {
        param: ParamId::new(id.trim())?,
        value: value
            .trim()
            .parse::<f32>()
            .map_err(|e| anyhow!("bad param value {value:?}: {e}"))?,
    })
}

/// `name=value`, as `catchlight-cli render --control` takes one.
pub fn parse_input(s: &str) -> Result<LiveInput> {
    let (name, value) = s
        .rsplit_once('=')
        .ok_or_else(|| anyhow!("must look like <name>=<value>, got {s:?}"))?;
    Ok(LiveInput {
        name: name.trim().to_owned(),
        value: value
            .trim()
            .parse::<f32>()
            .map_err(|e| anyhow!("bad value {value:?}: {e}"))?,
    })
}

/// `centre x,centre y,height`, in world units.
pub fn parse_camera(s: &str) -> Result<Camera> {
    let [x, y, height] = parse_floats::<3>(s).map_err(|_| {
        anyhow!("a camera must look like <centre x>,<centre y>,<height>, got {s:?}")
    })?;
    Ok(Camera {
        center: [x, y],
        height,
    })
}

/// `white`, `transparent`, or an sRGB colour as `#rrggbb` or `#rrggbbaa`.
pub fn parse_background(s: &str) -> Result<PreviewBackground> {
    match s.trim().to_ascii_lowercase().as_str() {
        "white" => {
            return Ok(PreviewBackground {
                srgb: [1.0; 3],
                alpha: 1.0,
            });
        }
        "transparent" => {
            return Ok(PreviewBackground {
                srgb: [0.0; 3],
                alpha: 0.0,
            });
        }
        _ => {}
    }
    let bad = || anyhow!("a background is white, transparent, #rrggbb or #rrggbbaa, not {s:?}");
    let hex = s.trim().strip_prefix('#').ok_or_else(bad)?;
    if !matches!(hex.len(), 6 | 8) || !hex.is_ascii() {
        return Err(bad());
    }
    let mut channels = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).map(|c| f32::from(c) / 255.0))
        .collect::<std::result::Result<Vec<f32>, _>>()
        .map_err(|_| bad())?;
    let alpha = if channels.len() == 4 {
        channels.pop().unwrap_or(1.0)
    } else {
        1.0
    };
    Ok(PreviewBackground {
        srgb: [channels[0], channels[1], channels[2]],
        alpha,
    })
}

pub fn parse_pair(s: &str) -> Result<SlotPair> {
    let bad = || anyhow!("a pair must look like <a slot>:<b slot>:<weight>, got {s:?}");
    let [a, b, weight] = s.split(':').collect::<Vec<_>>()[..] else {
        return Err(bad());
    };
    Ok(SlotPair {
        a: SlotId::new(a.trim())?,
        b: SlotId::new(b.trim())?,
        weight: weight
            .trim()
            .parse::<f32>()
            .map_err(|e| anyhow!("bad weight {weight:?}: {e}"))?,
    })
}

pub fn read_offsets(path: &str) -> Result<Vec<[f32; 2]>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {path}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use catchlight_editor_protocol::{Command, NodeId};
    use clap::Parser;

    use crate::commands::many::Amount;

    #[test]
    fn command_json_stops_reading_at_the_input_limit() {
        let mut source = std::io::repeat(b' ').take(u64::MAX);
        let error = read_command_json(&mut source).unwrap_err();
        assert!(error.to_string().contains("1 MiB command limit"));
        assert_eq!(source.limit(), u64::MAX - MAX_COMMAND_BYTES as u64 - 1);
        let exact = std::io::repeat(b' ').take(MAX_COMMAND_BYTES as u64);
        assert_eq!(read_command_json(exact).unwrap().len(), MAX_COMMAND_BYTES);
        assert!(read_command_json(&[0xff][..]).is_err());
    }

    #[test]
    fn an_export_compresses_textures_only_when_asked() {
        let command = |args: &[&str]| {
            let args = ["cli", "--session", "1", "export-clm", "out.clm"]
                .iter()
                .chain(args);
            let cli = Cli::try_parse_from(args).map_err(|e| e.to_string())?;
            match crate::build_command(&cli).unwrap() {
                Command::ExportClm {
                    textures, version, ..
                } => Ok((textures, version)),
                other => panic!("{other:?}"),
            }
        };
        for (args, want) in [
            (&[][..], (ExportTextures::Original, None)),
            (&["--webp"][..], (ExportTextures::WebpAuto, None)),
            (
                &["--webp=75"][..],
                (ExportTextures::Webp { quality: 75 }, None),
            ),
            (
                &["--webp=lossless", "--version", "3"][..],
                (ExportTextures::WebpLossless, Some(3)),
            ),
        ] {
            assert_eq!(command(args), Ok(want), "{args:?}");
        }
        for bad in ["--webp=0", "--webp=101", "--webp=best"] {
            let error: String = command(&[bad]).unwrap_err();
            assert!(error.contains("1 to 100"), "{error}");
        }
        assert!(command(&["--webp", "75"]).is_err(), "the value takes an =");
    }

    #[test]
    fn a_missing_input_file_is_named_in_the_error() {
        let missing = "no-such-dir/edits.json";
        for error in [
            read_json(missing).unwrap_err(),
            read_offsets(missing).unwrap_err(),
        ] {
            assert!(format!("{error:#}").contains(missing), "{error:#}");
        }
    }

    #[test]
    fn a_malformed_value_is_refused_while_parsing_the_arguments() {
        for (args, want) in [
            (
                &["preview", "--out", "p.png", "--param", "head.x"][..],
                "head.x",
            ),
            (&["preview", "--out", "p.png", "--size", "512"], "512x512"),
            (&["preview", "--out", "p.png", "--camera", "0;1"], "0;1"),
            (
                &["preview", "--out", "p.png", "--control", "head_yaw"],
                "head_yaw",
            ),
            (
                &["preview", "--out", "p.png", "--background", "#12"],
                "#rrggbbaa",
            ),
            (&["node", "set", "hat", "--translate", "1,2"], "3"),
            (
                &["node", "add", "--parent", "root", "--kind", "blob"],
                "blob",
            ),
            (
                &["weld", "set", "--a", "a", "--b", "b", "--pair", "s1:s2"],
                "s1:s2",
            ),
            (
                &[
                    "binding", "unset", "--param", "p", "--node", "n", "--target", "tx", "--cell",
                    "1,x",
                ],
                "1,x",
            ),
        ] {
            let mut argv = vec!["cli", "--session", "1"];
            argv.extend(args);
            let Err(err) = Cli::try_parse_from(&argv) else {
                panic!("{args:?} parses");
            };
            assert!(err.to_string().contains(want), "{args:?}: {err}");
        }
        let cli = Cli::try_parse_from([
            "cli",
            "--session",
            "1",
            "preview",
            "--out",
            "p.png",
            "--param",
            "head.x=-0.5",
            "--size",
            "64x32",
            "--camera",
            "-5, 120,100",
            "--control",
            "head_yaw=-1",
            "--expression",
            "happy=0.5",
            "--viseme",
            "aa=1",
            "--keep",
            "face,hair",
            "--background",
            "#ff800080",
        ])
        .unwrap();
        match crate::preview::command_of(&cli) {
            Command::Preview { options, .. } => {
                assert_eq!(options.pose[0].value, -0.5);
                assert_eq!(options.size, Some([64, 32]));
                let camera = options.camera.unwrap();
                assert_eq!((camera.center, camera.height), ([-5.0, 120.0], 100.0));
                let named = |inputs: &[LiveInput]| {
                    inputs
                        .iter()
                        .map(|i| (i.name.clone(), i.value))
                        .collect::<Vec<_>>()
                };
                assert_eq!(named(&options.controls), [("head_yaw".into(), -1.0)]);
                assert_eq!(named(&options.expressions), [("happy".into(), 0.5)]);
                assert_eq!(named(&options.visemes), [("aa".into(), 1.0)]);
                let keep: Vec<&str> = options.keep.iter().flatten().map(NodeId::as_str).collect();
                assert_eq!(keep, ["face", "hair"]);
                let background = options.background.unwrap();
                assert_eq!(background.srgb, [1.0, 128.0 / 255.0, 0.0]);
                assert_eq!(background.alpha, 128.0 / 255.0);
            }
            other => panic!("{other:?}"),
        }
        for (named, srgb, alpha) in [("white", [1.0; 3], 1.0), ("transparent", [0.0; 3], 0.0)] {
            let background = parse_background(named).unwrap();
            assert_eq!((background.srgb, background.alpha), (srgb, alpha));
        }
    }

    /// Each option that takes comma-separated numbers, given a negative
    /// first value without `=`: the arguments, the option's id and the
    /// numbers it holds.
    const NEGATIVE_FIRST: &[(&[&str], &str, &[f32])] = &[
        (
            &["node", "set", "hat", "--translate", "-1,2,3"],
            "translate",
            &[-1.0, 2.0, 3.0],
        ),
        (
            &["node", "set", "hat", "--rotate", "-0.5,0,1"],
            "rotate",
            &[-0.5, 0.0, 1.0],
        ),
        (
            &["node", "set", "hat", "--scale", "-1,1"],
            "scale",
            &[-1.0, 1.0],
        ),
        (
            &["node", "set", "hat", "--tint", "-0.25,0.5,1"],
            "tint",
            &[-0.25, 0.5, 1.0],
        ),
        (
            &["node", "set", "hat", "--screen-tint", "-0.25,0.5,1"],
            "screen_tint",
            &[-0.25, 0.5, 1.0],
        ),
        (
            &[
                "deform",
                "set",
                "--param",
                "p",
                "--node",
                "n",
                "--cell",
                "0,0",
                "--translate",
                "-1,2",
            ],
            "translate",
            &[-1.0, 2.0],
        ),
        (
            &[
                "deform", "set", "--param", "p", "--node", "n", "--cell", "0,0", "--scale", "-1,1",
            ],
            "scale",
            &[-1.0, 1.0],
        ),
        (
            &[
                "deform", "scale", "--param", "p", "--node", "n", "--by", "-1,0.5",
            ],
            "by",
            &[-1.0, 0.5],
        ),
        (
            &["presence", "set", "--camera", "-10,120,800"],
            "camera",
            &[-10.0, 120.0, 800.0],
        ),
        (
            &["review", "nudge", "show", "1", "--camera", "-10,120,800"],
            "camera",
            &[-10.0, 120.0, 800.0],
        ),
        (
            &["preview", "--out", "p.png", "--camera", "-5,120,100"],
            "camera",
            &[-5.0, 120.0, 100.0],
        ),
        (
            &[
                "tuning",
                "preview",
                "u.json",
                "--out",
                "p.png",
                "--camera",
                "-5,120,100",
            ],
            "camera",
            &[-5.0, 120.0, 100.0],
        ),
        (
            &["review", "reply", "1", "-m", "x", "--spot", "-1,2"],
            "spot",
            &[-1.0, 2.0],
        ),
        (
            &[
                "review", "reply", "1", "-m", "x", "--camera", "0,1,2", "--pixel", "-1,2",
            ],
            "pixel",
            &[-1.0, 2.0],
        ),
        (
            &[
                "review",
                "reply",
                "1",
                "-m",
                "x",
                "--camera",
                "0,1,2",
                "--pixel-box",
                "-1,-2,3,4",
            ],
            "pixel_box",
            &[-1.0, -2.0, 3.0, 4.0],
        ),
        (
            &[
                "review", "open", "--model", "-m", "x", "--camera", "0,1,2", "--pixel", "-1,2",
            ],
            "pixel",
            &[-1.0, 2.0],
        ),
        (
            &[
                "review",
                "open",
                "--model",
                "-m",
                "x",
                "--camera",
                "0,1,2",
                "--pixel-box",
                "-1,-2,3,4",
            ],
            "pixel_box",
            &[-1.0, -2.0, 3.0, 4.0],
        ),
        (
            &["review", "reply", "1", "-m", "x", "--box", "-1,-2,3,4"],
            "area",
            &[-1.0, -2.0, 3.0, 4.0],
        ),
        (
            &["review", "reply", "1", "-m", "x", "--camera", "-5,120,100"],
            "camera",
            &[-5.0, 120.0, 100.0],
        ),
        (
            &["review", "open", "--model", "-m", "x", "--spot", "-1,2"],
            "spot",
            &[-1.0, 2.0],
        ),
        (
            &["review", "open", "--model", "-m", "x", "--box", "-1,-2,3,4"],
            "area",
            &[-1.0, -2.0, 3.0, 4.0],
        ),
        (
            &[
                "review",
                "open",
                "--model",
                "-m",
                "x",
                "--camera",
                "-5,120,100",
            ],
            "camera",
            &[-5.0, 120.0, 100.0],
        ),
        (
            &[
                "clip",
                "render",
                "--clip",
                "1",
                "--out",
                "f.png",
                "--camera-height",
                "100",
                "--camera-center",
                "-5,830",
            ],
            "camera_center",
            &[-5.0, 830.0],
        ),
        (
            &[
                "clip", "render", "--clip", "1", "--out", "f.png", "--times", "-0.5,1",
            ],
            "times",
            &[-0.5, 1.0],
        ),
        (
            &[
                "humanoid", "map", "head_yaw", "head.x", "--stops", "-30,0,30",
            ],
            "stops",
            &[-30.0, 0.0, 30.0],
        ),
        (
            &[
                "humanoid", "map", "head_yaw", "head.x", "--travel", "-22,22",
            ],
            "travel",
            &[-22.0, 22.0],
        ),
        (
            &[
                "check",
                "rest",
                "--image",
                "d.png",
                "--rect",
                "-512,-512,1024,1024",
            ],
            "rect",
            &[-512.0, -512.0, 1024.0, 1024.0],
        ),
        (
            &[
                "check",
                "all",
                "--image",
                "d.png",
                "--rect",
                "-512,-512,1024,1024",
            ],
            "rect",
            &[-512.0, -512.0, 1024.0, 1024.0],
        ),
    ];

    fn leaf(mut matches: &clap::ArgMatches) -> (Vec<&str>, &clap::ArgMatches) {
        let mut path = Vec::new();
        while let Some((name, sub)) = matches.subcommand() {
            path.push(name);
            matches = sub;
        }
        (path, matches)
    }

    fn numbers(matches: &clap::ArgMatches, id: &str) -> Vec<f32> {
        if let Ok(Some(v)) = matches.try_get_one::<[f32; 2]>(id) {
            return v.to_vec();
        }
        if let Ok(Some(v)) = matches.try_get_one::<[f32; 3]>(id) {
            return v.to_vec();
        }
        if let Ok(Some(v)) = matches.try_get_one::<[f32; 4]>(id) {
            return v.to_vec();
        }
        if let Ok(Some(v)) = matches.try_get_one::<[Amount; 2]>(id) {
            return v.iter().map(|a| a.of(0.0)).collect();
        }
        if let Ok(Some(v)) = matches.try_get_one::<[Amount; 3]>(id) {
            return v.iter().map(|a| a.of(0.0)).collect();
        }
        if let Ok(Some(c)) = matches.try_get_one::<Camera>(id) {
            return vec![c.center[0], c.center[1], c.height];
        }
        if let Ok(Some(v)) = matches.try_get_many::<f32>(id) {
            return v.copied().collect();
        }
        panic!("--{id} holds no numbers");
    }

    #[test]
    fn a_comma_number_option_takes_a_negative_first_value_without_an_equals_sign() {
        use clap::{CommandFactory, FromArgMatches};
        for (args, id, want) in NEGATIVE_FIRST {
            let mut argv = vec!["cli", "--session", "1"];
            argv.extend(*args);
            let matches = Cli::command()
                .try_get_matches_from(&argv)
                .unwrap_or_else(|e| panic!("{args:?}: {e}"));
            Cli::from_arg_matches(&matches).unwrap_or_else(|e| panic!("{args:?}: {e}"));
            assert_eq!(numbers(leaf(&matches).1, id), *want, "{args:?}");
        }
    }

    /// Clap takes `--flag -5,830` for two flags unless the option allows a
    /// leading hyphen; a comma in the value name marks the options that must.
    #[test]
    fn every_comma_number_option_allows_a_leading_hyphen_and_is_tested() {
        use clap::CommandFactory;
        use std::any::TypeId;
        fn walk(command: &clap::Command, path: &mut Vec<String>, found: &mut Vec<String>) {
            let comma_numbers = [
                TypeId::of::<[f32; 2]>(),
                TypeId::of::<[f32; 3]>(),
                TypeId::of::<[f32; 4]>(),
                TypeId::of::<Camera>(),
                TypeId::of::<[Amount; 2]>(),
                TypeId::of::<[Amount; 3]>(),
            ];
            for arg in command.get_arguments() {
                let name = format!("{} --{}", path.join(" "), arg.get_id());
                let typed = arg.get_value_parser().type_id();
                let numbers = comma_numbers.iter().any(|t| typed == *t)
                    || (typed == TypeId::of::<f32>() && arg.get_value_delimiter() == Some(','));
                let comma_named = arg
                    .get_value_names()
                    .is_some_and(|names| names.iter().any(|n| n.contains(',')));
                assert!(
                    !numbers || comma_named,
                    "{name} takes comma-separated numbers: name its value like X,Y"
                );
                assert!(
                    !comma_named || arg.is_allow_hyphen_values_set(),
                    "{name} needs allow_hyphen_values for a negative first value"
                );
                if numbers {
                    found.push(name);
                }
            }
            for sub in command.get_subcommands() {
                path.push(sub.get_name().to_owned());
                walk(sub, path, found);
                path.pop();
            }
        }
        let mut command = Cli::command();
        command.build();
        let mut found = Vec::new();
        walk(&command, &mut Vec::new(), &mut found);
        let mut tested: Vec<String> = NEGATIVE_FIRST
            .iter()
            .map(|(args, id, _)| {
                let mut argv = vec!["cli", "--session", "1"];
                argv.extend(*args);
                let matches = Cli::command().get_matches_from(argv);
                format!("{} --{id}", leaf(&matches).0.join(" "))
            })
            .collect();
        found.sort();
        tested.sort();
        assert_eq!(found, tested, "every comma-number option needs a row above");
    }

    #[test]
    fn a_pose_names_a_param_by_id() {
        let pose = parse_param("head.x=0.25").unwrap();
        assert_eq!(pose.param.as_str(), "head.x");
        assert!((pose.value - 0.25).abs() < 1e-6);
        assert!(parse_param("head.x").is_err(), "a pose needs a value");
        assert!(parse_param("head x=1").is_err(), "a pose needs a valid id");
    }
}
