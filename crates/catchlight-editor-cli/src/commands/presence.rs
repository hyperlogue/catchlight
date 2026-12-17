//! `presence`: shared pose, camera and selection.

use catchlight_editor_protocol::{Camera, Command, NodeId, ParamPose, Presence};
use clap::Subcommand;

use crate::args::{parse_camera, parse_param, read_json};
use crate::cli::resolve_session;
use crate::review;
use crate::route::Route;

#[derive(Subcommand)]
pub enum PresenceCmd {
    /// Publish a pose, camera and selection as yours. The person's Editor
    /// shows them while it follows you.
    Set {
        /// A JSON array of `{"param", "value"}`, from a file or `-` for
        /// stdin; `--param` adds to it.
        #[arg(long)]
        pose: Option<String>,
        /// `--param <id>=<value>` (repeatable).
        #[arg(long = "param", allow_hyphen_values = true, value_parser = parse_param)]
        params: Vec<ParamPose>,
        /// What to frame, in world units: the centre and the height shown.
        #[arg(long, allow_hyphen_values = true, value_parser = parse_camera,
              value_name = "cx,cy,height")]
        camera: Option<Camera>,
        #[arg(long)]
        select: Option<NodeId>,
        /// The name the person sees. Defaults to your harness (claude, codex,
        /// antigravity), else "agent".
        #[arg(long, env = "CATCHLIGHT_AGENT")]
        name: Option<String>,
    },
    /// Read the current shared presence.
    Get,
}

pub fn route(action: &PresenceCmd) -> Route<'_> {
    match action {
        PresenceCmd::Set {
            pose,
            params,
            camera,
            select,
            name,
        } => Route::plain(move |cli| {
            let mut posed: Vec<ParamPose> = match pose {
                Some(file) => serde_json::from_str(&read_json(file)?)?,
                None => Vec::new(),
            };
            posed.extend(params.iter().cloned());
            Ok(Command::PresenceSet {
                session: resolve_session(cli)?,
                presence: Presence {
                    pose: posed,
                    camera: *camera,
                    selection: select.clone(),
                    agent: Some(review::agent(name.as_deref())),
                },
            })
        }),
        PresenceCmd::Get => Route::on_session(|session| Command::PresenceGet { session }),
    }
}

#[cfg(test)]
mod tests {
    use catchlight_editor_protocol::Command;
    use clap::Parser;

    use crate::build_command;
    use crate::cli::Cli;

    #[test]
    fn a_presence_carries_its_pose_camera_and_agent() {
        let path = std::env::temp_dir().join(format!("presence-{}.json", std::process::id()));
        std::fs::write(&path, r#"[{"param": "head.x", "value": -0.5}]"#).unwrap();
        let cli = Cli::try_parse_from([
            "cli",
            "--session",
            "1",
            "presence",
            "set",
            "--pose",
            path.to_str().unwrap(),
            "--param",
            "head.y=0.25",
            "--camera",
            "-10,120,800",
            "--name",
            "rigger",
        ])
        .unwrap();
        let Command::PresenceSet { presence, .. } = build_command(&cli).unwrap() else {
            panic!("not a presence");
        };
        std::fs::remove_file(&path).unwrap();
        let pose: Vec<_> = presence
            .pose
            .iter()
            .map(|p| (p.param.as_str(), p.value))
            .collect();
        assert_eq!(pose, [("head.x", -0.5), ("head.y", 0.25)]);
        let camera = presence.camera.unwrap();
        assert_eq!((camera.center, camera.height), ([-10.0, 120.0], 800.0));
        assert_eq!(presence.agent.unwrap().name, "rigger");

        let Err(err) = Cli::try_parse_from([
            "cli",
            "--session",
            "1",
            "presence",
            "set",
            "--camera",
            "0,1",
        ]) else {
            panic!("a camera needs a height");
        };
        assert!(err.to_string().contains("<height>"), "{err}");
    }
}
