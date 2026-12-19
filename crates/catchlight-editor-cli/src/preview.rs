//! `preview`: one picture of the model, the model beside the drawing or
//! another version (whole, or cut into tiles close up), or a sheet of
//! poses.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use catchlight_editor_protocol::{
    Beside, Command, PoseInput, PoseInputKind, PreviewInfo, PreviewOptions, PreviewPose,
    PreviewTile, Reply, Request, ResponseBody,
};
use serde_json::{Map, Value, json};

use crate::args::absolute;
use crate::cli::{Cli, resolve_session};
use crate::commands::model::RenderArgs;
use crate::print::print_reply;
use crate::route::Route;
use crate::transport::Transport;

/// What `preview` draws besides one pose alone.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct SheetArgs {
    /// Draw three labelled panels: `drawing` (the character job's, placed
    /// as `check rest` places it) or `version:N`; the model, `live` or the
    /// `--version`; and where they differ, painted as the `check rest`
    /// sheet paints it.
    #[arg(long, value_parser = parse_beside, value_name = "drawing|version:N")]
    beside: Option<Beside>,
    /// Frame on what a humanoid zone draws in the pose: `head`, `face`,
    /// `full_body` or a model's own zone. Not with `--camera`.
    #[arg(long, value_name = "ZONE", conflicts_with = "camera")]
    focus: Option<String>,
    /// Multiply the pixels per world unit, and the picture's size with them.
    #[arg(long, value_name = "K")]
    scale: Option<f32>,
    /// With `--beside`: cut the framed area into `COLSxROWS` tiles and write
    /// one beside picture per tile, `<out stem>-r1c1.png` and on, each at a
    /// scale where one drawing pixel is at least one output pixel; the
    /// tiles are printed with the most differing first.
    #[arg(long, value_parser = parse_tiles, value_name = "COLSxROWS", requires = "beside")]
    tiles: Option<[u32; 2]>,
    /// A cell of a labelled pose sheet (repeatable), set over the other
    /// pose flags: `kind:name=value[,kind:name=value…]`, kinds `param`,
    /// `control`, `expression` and `viseme`. The cell's label is the SPEC.
    #[arg(long = "pose", value_parser = parse_pose, value_name = "SPEC",
          allow_hyphen_values = true, conflicts_with = "beside")]
    poses: Vec<PreviewPose>,
    /// Cells per row of a pose sheet; about square without it.
    #[arg(long, value_name = "N", requires = "poses")]
    columns: Option<u32>,
}

fn parse_beside(s: &str) -> Result<Beside> {
    if s == "drawing" {
        return Ok(Beside::Drawing);
    }
    let version = s
        .strip_prefix("version:")
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| anyhow!("beside is `drawing` or `version:N`, got {s:?}"))?;
    Ok(Beside::Version { version })
}

fn parse_tiles(s: &str) -> Result<[u32; 2]> {
    let bad = || anyhow!("tiles look like 3x3, columns by rows, got {s:?}");
    let (c, r) = s.split_once(['x', 'X']).ok_or_else(bad)?;
    let tiles = [
        c.trim().parse().map_err(|_| bad())?,
        r.trim().parse().map_err(|_| bad())?,
    ];
    if tiles.contains(&0) {
        return Err(bad());
    }
    Ok(tiles)
}

fn parse_pose(s: &str) -> Result<PreviewPose> {
    let inputs = s
        .split(',')
        .map(|one| {
            let bad = || {
                anyhow!(
                    "a pose is kind:name=value[,…] with kind param, control, expression or \
                     viseme, got {one:?}"
                )
            };
            let (kind, rest) = one.trim().split_once(':').ok_or_else(bad)?;
            let (name, value) = rest.split_once('=').ok_or_else(bad)?;
            let kind = match kind {
                "param" => PoseInputKind::Param,
                "control" => PoseInputKind::Control,
                "expression" => PoseInputKind::Expression,
                "viseme" => PoseInputKind::Viseme,
                _ => return Err(bad()),
            };
            let value: f32 = value.trim().parse().map_err(|_| bad())?;
            if name.trim().is_empty() || !value.is_finite() {
                return Err(bad());
            }
            Ok(PoseInput {
                kind,
                name: name.trim().to_owned(),
                value,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(PreviewPose { inputs })
}

impl SheetArgs {
    fn options(&self, version: Option<u64>, render: &RenderArgs) -> PreviewOptions {
        PreviewOptions {
            version,
            focus: self.focus.clone(),
            scale: self.scale,
            beside: self.beside,
            poses: self.poses.clone(),
            columns: self.columns,
            ..render.options()
        }
    }
}

/// The command a `preview` without tiles sends.
#[cfg(test)]
pub fn command_of(cli: &Cli) -> Command {
    match &cli.cmd {
        crate::cli::Cmd::Preview {
            version,
            render,
            sheet,
            ..
        } => Command::Preview {
            session: catchlight_editor_protocol::SessionId(cli.session.unwrap_or(1)),
            options: sheet.options(*version, render),
        },
        _ => panic!("not a preview"),
    }
}

/// `<stem>-r{row}c{column}.<ext>` beside `out`.
fn tile_path(out: &Path, row: u32, column: u32) -> PathBuf {
    let stem = out
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("preview");
    let ext = out.extension().and_then(|s| s.to_str()).unwrap_or("png");
    out.with_file_name(format!("{stem}-r{row}c{column}.{ext}"))
}

fn send(stream: &mut Transport, command: Command, out: &str) -> Result<Reply> {
    let mut siblings = Map::new();
    siblings.insert("out".into(), Value::String(out.to_owned()));
    stream.call(Request::new(1, command), siblings)
}

/// What a preview drew, for a person or an agent to read at a glance.
pub fn describe(info: &PreviewInfo, out: &str) -> String {
    let mut text = String::new();
    let labels: Vec<&str> = info.panels.iter().map(|p| p.label.as_str()).collect();
    match &info.differs {
        Some(differs) => {
            let _ = writeln!(
                text,
                "wrote {out} ({}x{}): {}; {:.1} % differs ({} of {} px)",
                info.width,
                info.height,
                labels.join(" | "),
                differs.differs,
                differs.differing_pixels,
                differs.character_pixels
            );
        }
        None if !info.panels.is_empty() => {
            let _ = writeln!(
                text,
                "wrote {out} ({}x{}), {} cell(s):",
                info.width,
                info.height,
                info.panels.len()
            );
            for panel in &info.panels {
                let _ = writeln!(text, "  {}  at x {} y {}", panel.label, panel.x, panel.y);
            }
        }
        None => {
            let _ = writeln!(text, "wrote {out} ({}x{})", info.width, info.height);
        }
    }
    if let Some(camera) = info.camera {
        let _ = writeln!(
            text,
            "  camera {:.1},{:.1},{:.1}",
            camera.center[0], camera.center[1], camera.height
        );
    }
    for part in &info.outside {
        let _ = writeln!(
            text,
            "nothing of {part} is in this frame; without --camera the frame fits it"
        );
    }
    text
}

pub fn route<'a>(
    out: &'a str,
    version: Option<u64>,
    render: &'a RenderArgs,
    sheet: &'a SheetArgs,
) -> Route<'a> {
    Route::typed(move |cli, stream, _| {
        let session = resolve_session(cli)?;
        let options = sheet.options(version, render);
        let out = absolute(out)?;
        let Some([columns, rows]) = sheet.tiles else {
            let reply = send(stream, Command::Preview { session, options }, &out)?;
            match &reply {
                Reply::Ok {
                    body: ResponseBody::Preview { preview },
                    ..
                } if !cli.json => print!("{}", describe(preview, &out)),
                _ => print_reply(cli, &reply),
            }
            return Ok(i32::from(matches!(reply, Reply::Err { .. })));
        };
        tiles(
            cli,
            stream,
            session,
            &options,
            [columns, rows],
            Path::new(&out),
        )
    })
}

fn tiles(
    cli: &Cli,
    stream: &mut Transport,
    session: catchlight_editor_protocol::SessionId,
    options: &PreviewOptions,
    [columns, rows]: [u32; 2],
    out: &Path,
) -> Result<i32> {
    let mut written = Vec::new();
    for row in 0..rows {
        for column in 0..columns {
            let path = tile_path(out, row + 1, column + 1);
            let path = path
                .to_str()
                .ok_or_else(|| anyhow!("{} is no UTF-8 path", path.display()))?
                .to_owned();
            let command = Command::Preview {
                session,
                options: PreviewOptions {
                    tile: Some(PreviewTile {
                        grid: [columns, rows],
                        at: [column, row],
                    }),
                    ..options.clone()
                },
            };
            match send(stream, command, &path)? {
                Reply::Ok {
                    body: ResponseBody::Preview { preview },
                    ..
                } => written.push((format!("r{}c{}", row + 1, column + 1), path, preview)),
                reply @ Reply::Err { .. } => {
                    print_reply(cli, &reply);
                    return Ok(1);
                }
                other => bail!("a preview answered {other:?}"),
            }
        }
    }
    let differing = |info: &PreviewInfo| info.differs.map_or(0, |d| d.differing_pixels);
    written.sort_by(|a, b| differing(&b.2).cmp(&differing(&a.2)).then(a.0.cmp(&b.0)));
    if cli.json {
        let tiles: Vec<Value> = written
            .iter()
            .map(|(tile, path, info)| json!({"tile": tile, "out": path, "preview": info}))
            .collect();
        println!("{}", json!({"reply": "ok", "body": {"tiles": tiles}}));
        return Ok(0);
    }
    println!("{columns}x{rows} tiles, the most differing first:");
    for (tile, path, info) in &written {
        let (share, of, all) = info.differs.map_or((0.0, 0, 0), |d| {
            (d.differs, d.differing_pixels, d.character_pixels)
        });
        println!(
            "  {tile}  {share:5.1} % differs ({of} of {all} px)  {}x{}  {path}",
            info.width, info.height
        );
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::cli::Cmd;

    fn options(
        args: &[&str],
    ) -> std::result::Result<(PreviewOptions, Option<[u32; 2]>), clap::Error> {
        let mut full = vec!["cli", "--session", "1", "preview", "--out", "p.png"];
        full.extend_from_slice(args);
        match Cli::try_parse_from(full)?.cmd {
            Cmd::Preview {
                version,
                render,
                sheet,
                ..
            } => Ok((sheet.options(version, &render), sheet.tiles)),
            _ => panic!("parsed as something else"),
        }
    }

    #[test]
    fn beside_takes_the_drawing_or_a_version_and_tiles_need_it() {
        let (o, tiles) =
            options(&["--beside", "drawing", "--tiles", "3x2", "--focus", "head"]).unwrap();
        assert_eq!(o.beside, Some(Beside::Drawing));
        assert_eq!(tiles, Some([3, 2]));
        assert_eq!(o.focus.as_deref(), Some("head"));
        let (o, _) = options(&["--beside", "version:4", "--scale", "2"]).unwrap();
        assert_eq!(o.beside, Some(Beside::Version { version: 4 }));
        assert_eq!(o.scale, Some(2.0));
        for bad in [
            &["--tiles", "3x3"][..],
            &["--beside", "version:x"],
            &["--beside", "sketch"],
            &["--beside", "drawing", "--tiles", "0x3"],
            &["--beside", "drawing", "--tiles", "3"],
            &["--focus", "head", "--camera", "0,0,100"],
            &["--columns", "3"],
        ] {
            assert!(options(bad).is_err(), "{bad:?} parsed");
        }
    }

    #[test]
    fn a_pose_is_kinds_names_and_values_its_label_as_typed() {
        let (o, _) = options(&[
            "--pose",
            "viseme:aa=1",
            "--pose",
            "control:head_yaw=-0.5,expression:smile=0.8",
            "--columns",
            "2",
        ])
        .unwrap();
        assert_eq!(o.poses.len(), 2);
        assert_eq!(o.poses[0].label(), "viseme:aa=1");
        assert_eq!(
            o.poses[1].label(),
            "control:head_yaw=-0.5,expression:smile=0.8"
        );
        assert_eq!(o.columns, Some(2));
        for bad in ["viseme:aa", "mouth:aa=1", "viseme:=1", "param:x=wide"] {
            assert!(options(&["--pose", bad]).is_err(), "{bad} parsed");
        }
        assert!(options(&["--pose", "viseme:aa=1", "--beside", "drawing"]).is_err());
    }

    #[test]
    fn each_tile_is_written_beside_the_out_path() {
        assert_eq!(
            tile_path(Path::new("/tmp/x/face.png"), 2, 3),
            PathBuf::from("/tmp/x/face-r2c3.png")
        );
    }
}
