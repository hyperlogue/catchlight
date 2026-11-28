//! Opening a file in an older format tells the user what reading it changed.

#[path = "../../../tests/support/v5_spine.rs"]
mod v5;

use catchlight_editor_protocol::{Command, Reply, Request, ResponseBody, SessionSource};
use catchlight_editor_server::{Attachments, Editor};

#[test]
fn opening_a_file_with_a_spine_returns_what_its_removal_changed() {
    let mut attachments = Attachments::none();
    attachments.insert("model", v5::file());
    let (reply, _) = Editor::new().handle_with(
        Request {
            id: 1,
            command: Command::SessionNew {
                name: None,
                source: Some(SessionSource::Clm {}),
            },
        },
        attachments,
    );
    let Reply::Ok {
        body: ResponseBody::Session { warnings, .. },
        ..
    } = reply
    else {
        panic!("{reply:?}")
    };
    assert_eq!(warnings, [v5::WARNING]);
}

#[test]
fn a_new_session_has_nothing_to_warn_about() {
    let (reply, _) = Editor::new().handle_with(
        Request {
            id: 1,
            command: Command::SessionNew {
                name: None,
                source: None,
            },
        },
        Attachments::none(),
    );
    let Reply::Ok {
        body: ResponseBody::Session { warnings, .. },
        ..
    } = reply
    else {
        panic!("{reply:?}")
    };
    assert!(warnings.is_empty());
}
