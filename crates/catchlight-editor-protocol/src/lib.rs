//! Wire types for the catchlight editor.
//!
//! Ids travel as the strings the model file stores, never per-session
//! handles, so [`Command::RenameId`] and texture drops break addons that
//! named the old Id. An add names its new Id under the reply's word (`node`,
//! `param`, …), never `id`: [`Request`] flattens its command beside its own
//! correlation `id`.

pub use catchlight_core::id::{ExtensionKey, NodeId, ParamId, SlotId, TexId};
pub use catchlight_core::{MotionResponse, ResponseInput, ResponseSource};
use serde::{Deserialize, Serialize};

mod brief;
mod character_job;
mod check;
mod command;
mod connection;
mod edit;
mod extension;
mod reply;
mod review;
mod usage;
mod vocab;

pub use brief::*;
pub use character_job::*;
pub use check::*;
pub use command::*;
pub use connection::*;
pub use edit::*;
pub use extension::*;
pub use reply::*;
pub use review::*;
pub use usage::*;
pub use vocab::*;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[serde(transparent)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SessionId(pub u64);

/// A review thread's identity within its session; never reused.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[serde(transparent)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ThreadId(pub u64);

#[derive(Serialize, Deserialize, Debug, Clone)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Request {
    pub id: u64,
    /// Who sends an edit and why, kept with it in the session's history and
    /// told with the change, and who set a character job's settings; see
    /// [`Command::takes_stamp`]. Every other command ignores it.
    #[serde(default, skip_serializing_if = "EditStamp::is_empty")]
    pub stamp: EditStamp,
    #[serde(flatten)]
    pub command: Command,
}

impl Request {
    /// A request that says nothing of who sends it.
    #[must_use]
    pub const fn new(id: u64, command: Command) -> Self {
        Self {
            id,
            stamp: EditStamp::NONE,
            command,
        }
    }

    #[must_use]
    pub fn stamped(mut self, stamp: EditStamp) -> Self {
        self.stamp = stamp;
        self
    }
}

/// Who made an edit, as its client declared, and why. Not verified, as a
/// comment's author is not; an edit whose client declared nobody has no
/// author.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct EditStamp {
    /// The person, or an agent by the identity its review comments carry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<ReviewAuthor>,
    /// One line on why, such as "fit hair sway".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl EditStamp {
    pub const NONE: Self = Self {
        author: None,
        note: None,
    };

    /// An edit the person made in the Editor's own UI.
    pub const PERSON: Self = Self {
        author: Some(ReviewAuthor::Human {
            id: None,
            name: None,
        }),
        note: None,
    };

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.author.is_none() && self.note.is_none()
    }
}

/// The correlation id alone, so a request whose body did not parse is still
/// answered against it.
#[derive(Deserialize, Debug, Clone, Copy)]
pub struct RequestId {
    pub id: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str) -> NodeId {
        NodeId::new(id).expect("valid id")
    }

    fn param(id: &str) -> ParamId {
        ParamId::new(id).expect("valid id")
    }

    #[test]
    fn request_tagging_roundtrips() {
        let req = Request::new(
            7,
            Command::NodeAdd {
                session: SessionId(1),
                parent: node("root"),
                kind: NodeKindArg::Part,
                name: Some("Body".into()),
                node: None,
            },
        );
        let line = serde_json::to_string(&req).unwrap();
        assert!(line.contains("\"cmd\":\"node_add\""));
        assert!(line.contains("\"id\":7"));
        assert!(line.contains("\"parent\":\"root\""), "{line}");
        let back: Request = serde_json::from_str(&line).unwrap();
        assert!(matches!(
            back.command,
            Command::NodeAdd {
                kind: NodeKindArg::Part,
                ..
            }
        ));
    }

    #[test]
    fn ids_travel_as_the_plain_strings_a_model_file_stores() {
        let req = Request::new(
            1,
            Command::BindingCellsSet {
                session: SessionId(2),
                if_rev: 0,
                params: BindingParams::two(param("head.x"), param("head.y")),
                edit: BindingCellsSetArgs {
                    node: node("root/part-3f9a2c1e"),
                    target: BindingTarget::Tx,
                    cells: vec![BindingCellWrite {
                        cell: [1, 2],
                        value: BindingCellValue::Scalar(0.5),
                    }],
                },
            },
        );
        let line = serde_json::to_string(&req).unwrap();
        assert!(line.contains("\"param\":\"head.x\""), "{line}");
        assert!(line.contains("\"param_y\":\"head.y\""), "{line}");
        assert!(line.contains("\"node\":\"root/part-3f9a2c1e\""), "{line}");
        let back: Request = serde_json::from_str(&line).unwrap();
        match back.command {
            Command::BindingCellsSet {
                params,
                edit: BindingCellsSetArgs { cells, .. },
                ..
            } => {
                assert_eq!(params.param.as_str(), "head.x");
                assert_eq!(params.param_y.unwrap().as_str(), "head.y");
                assert_eq!(cells[0].cell, [1, 2]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_add_names_what_it_makes_rather_than_shadowing_the_requests_id() {
        let line = serde_json::to_string(&Request::new(
            7,
            Command::NodeAdd {
                session: SessionId(1),
                parent: node("root"),
                kind: NodeKindArg::Part,
                name: None,
                node: Some(node("hair")),
            },
        ))
        .unwrap();
        assert!(line.contains("\"id\":7"), "{line}");
        assert!(line.contains("\"node\":\"hair\""), "{line}");

        let back: Request = serde_json::from_str(&line).unwrap();
        assert_eq!(back.id, 7);
        match back.command {
            Command::NodeAdd { node, .. } => assert_eq!(node.unwrap().as_str(), "hair"),
            other => panic!("{other:?}"),
        }

        let line = serde_json::to_string(&Request::new(
            8,
            Command::ParamAdd {
                session: SessionId(1),
                name: "Pull".into(),
                min: 0.0,
                max: 1.0,
                default: 0.0,
                param: None,
            },
        ))
        .unwrap();
        assert!(!line.contains("\"param\""), "{line}");
    }

    #[test]
    fn a_stamp_rides_beside_the_command_and_leaves_a_command_s_own_author_alone() {
        let stamped = Request::new(
            4,
            Command::ParamDelete {
                session: SessionId(1),
                param: param("hair.sway"),
            },
        )
        .stamped(EditStamp {
            author: Some(ReviewAuthor::Agent {
                id: "claude:1".into(),
                name: "claude".into(),
            }),
            note: Some("fit hair sway".into()),
        });
        let line = serde_json::to_string(&stamped).unwrap();
        assert!(line.contains("\"stamp\":{\"author\":"), "{line}");
        let back: Request = serde_json::from_str(&line).unwrap();
        assert_eq!(back.stamp, stamped.stamp);

        let bare = serde_json::to_string(&Request::new(5, Command::SessionList)).unwrap();
        assert!(!bare.contains("stamp"), "{bare}");

        let clip = serde_json::json!({
            "id": 6, "cmd": "review_clip_put", "session": 1, "title": "nod",
            "timestep": 0.1, "length": 2, "note": "the hair",
            "author": {"role": "agent", "id": "a", "name": "a"},
            "stamp": {"note": "unrelated"},
        });
        let back: Request = serde_json::from_value(clip).unwrap();
        assert_eq!(back.stamp.note.as_deref(), Some("unrelated"));
        assert!(matches!(
            back.command,
            Command::ReviewClipPut { note: Some(note), .. } if note == "the hair"
        ));
        assert!(
            serde_json::from_str::<Request>(r#"{"id":1,"cmd":"session_list","stamp":{"nte":""}}"#)
                .is_err(),
            "a misspelt stamp field is refused"
        );
    }

    #[test]
    fn a_session_source_takes_only_its_own_fields_and_only_a_source_carries_bytes() {
        for value in [
            serde_json::json!({"format":"clm", "textures":[]}),
            serde_json::json!({"format":"manifest", "textures":[]}),
            serde_json::json!({"format":"json", "path":"model.json"}),
        ] {
            assert!(serde_json::from_value::<SessionSource>(value).is_err());
        }
        let new = |source| Command::SessionNew { name: None, source };
        assert!(new(None).carries_bytes().is_none());
        assert!(new(Some(SessionSource::Clm {})).carries_bytes().is_some());
    }
}
