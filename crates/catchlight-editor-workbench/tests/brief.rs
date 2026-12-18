#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The brief outside manual mode: a new character starts from its art, a
//! few words, its use and a budget; the review room shows the brief and the
//! person raises its budget there; "How it was made" reads the character
//! job's settings with who set each; the connect card shows the taste note.
//! Nothing here asks a paid image model: no run starts.

mod common;

use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

use catchlight_editor_protocol::{
    BriefArt, BriefInfo, CharacterUse, Command, EditStamp, JobSettings, JobTuningValue, Reply,
    Request, ResponseBody, ReviewAuthor, SessionId,
};
use catchlight_editor_server::{Editor, GrantedStorage, ImageModel, Taste};
use catchlight_editor_workbench::chrome::WindowAction;
use catchlight_editor_workbench::panels::brief::{self, BriefView, HowView};
use catchlight_editor_workbench::panels::character_job::Dropped;
use catchlight_editor_workbench::{Answer, PromptKind, Workbench};

use common::Bench;

fn drawing() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(200, 300, image::Rgba([240, 240, 240, 255]));
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

struct Room {
    bench: Bench,
    dir: tempfile::TempDir,
}

impl Room {
    /// The review room, outside manual mode, keeping its projects, keys and
    /// taste note in a temporary folder.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(GrantedStorage::new(dir.path()).unwrap());
        let host = Editor::with_storage(storage.clone())
            .with_image_model(Some(ImageModel::in_dir(dir.path().join("settings"))))
            .with_taste(Some(Taste::in_dir(dir.path().join("settings"))));
        let mut bench = Bench::over(Arc::new(host), storage);
        bench.workbench.set_manual_mode(false).unwrap();
        Self { bench, dir }
    }

    const fn wb(&mut self) -> &mut Workbench {
        &mut self.bench.workbench
    }

    fn view(&self) -> BriefView {
        self.bench.workbench.brief_view().unwrap()
    }

    fn drawing_file(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, drawing()).unwrap();
        path
    }

    /// Answers where the new character's project goes: `<name>.clp` in the
    /// room's folder.
    fn place(&mut self, name: &str) -> PathBuf {
        let asked = self
            .bench
            .workbench
            .prompts()
            .find(|prompt| matches!(prompt.kind, PromptKind::CharacterLocation { .. }))
            .unwrap_or_else(|| panic!("no project location was asked"))
            .id;
        let path = self.dir.path().join(format!("{name}.clp"));
        self.wb()
            .answer(asked, Answer::Location(path.clone()))
            .unwrap();
        self.bench.settle();
        path
    }

    fn brief(&self, session: SessionId) -> Option<BriefInfo> {
        match common::body(self.bench.agent(Command::BriefGet { session })) {
            ResponseBody::Brief { brief } => brief,
            other => panic!("not a brief: {other:?}"),
        }
    }

    /// A character started from `girl.png` with words, streaming and
    /// `budget`, shown in its tab.
    fn started(&mut self, budget: &str) -> SessionId {
        let girl = self.drawing_file("girl.png");
        self.wb().open_new_brief();
        self.wb().set_brief_art(vec![girl]).unwrap();
        self.wb().set_brief_words("shy, lively hair");
        self.wb().choose_brief_use(CharacterUse::Streaming);
        self.wb().set_brief_budget(budget);
        assert_eq!(self.wb().submit_brief().unwrap(), None, "asks where first");
        self.place("girl");
        self.bench.workbench.active().unwrap()
    }

    fn how(&mut self) -> HowView {
        self.bench.settle();
        self.bench.workbench.how_view().unwrap()
    }
}

#[test]
fn outside_manual_mode_a_new_character_starts_from_its_brief() {
    let mut room = Room::new();
    let menus = room.bench.workbench.menus();
    let new = menus
        .file
        .iter()
        .flatten()
        .find(|c| c.action == WindowAction::NewFromDrawing)
        .unwrap();
    assert_eq!(new.label, "New Character…");
    room.wb()
        .window_action(WindowAction::NewFromDrawing)
        .unwrap();
    assert!(
        room.bench.workbench.job_panel_view().is_none(),
        "no job form"
    );
    let view = room.view();
    assert_eq!(view.title, "New character");
    assert!(view.art.drop.is_some() && view.art.given.is_none());
    assert_eq!(view.submit.reason.as_deref(), Some(brief::NO_ART));
    assert!(view.how.is_none());

    let not_art = room.dir.path().join("notes.txt");
    std::fs::write(&not_art, "hi").unwrap();
    assert!(room.wb().set_brief_art(vec![not_art]).is_err());
    assert_eq!(room.view().error.as_deref(), Some(brief::NOT_ART));

    let girl = room.drawing_file("girl.png");
    assert_eq!(room.wb().drop_files(vec![girl]).unwrap(), Dropped::Brief);
    let view = room.view();
    assert_eq!(
        (view.art.given.as_deref(), view.art.kind),
        (Some("girl.png"), Some("Drawing"))
    );
    assert!(view.error.is_none());
    assert_eq!(view.submit.reason.as_deref(), Some(brief::NO_BUDGET));
    assert!(
        view.budget
            .hint
            .contains("takes 5 from a drawing, 3 from layers")
    );
    room.wb().set_brief_budget("a few");
    assert_eq!(
        room.view().submit.reason.as_deref(),
        Some(brief::NOT_A_BUDGET)
    );
    room.wb().set_brief_budget("0");
    room.wb().set_brief_words("  shy, lively hair ");
    room.wb().choose_brief_use(CharacterUse::Streaming);
    let view = room.view();
    assert!(view.submit.enabled, "{:?}", view.submit.reason);
    assert!(view.uses.iter().any(|u| u.chosen && u.label == "Streaming"));

    // Cancelled, the question leaves the brief as it was.
    assert_eq!(room.wb().submit_brief().unwrap(), None);
    let asked = room.bench.workbench.prompts().next().unwrap().id;
    room.wb().answer(asked, Answer::Cancel).unwrap();
    assert_eq!(room.view().art.given.as_deref(), Some("girl.png"));

    room.wb().submit_brief().unwrap();
    let project = room.place("girl");
    assert!(project.exists());
    assert!(
        room.bench.workbench.brief_view().is_none(),
        "its part is done"
    );
    let session = room.bench.workbench.active().unwrap();
    let kept = room.brief(session).unwrap();
    assert_eq!(
        kept.art,
        Some(BriefArt {
            key: "drawing".to_owned(),
            version: 1
        })
    );
    assert_eq!(kept.art_name.as_deref(), Some("girl.png"));
    assert_eq!(kept.words, "shy, lively hair");
    assert_eq!(
        (kept.purpose, kept.budget),
        (Some(CharacterUse::Streaming), 0)
    );

    let line = room
        .bench
        .workbench
        .review_panel(session)
        .unwrap()
        .brief
        .unwrap();
    assert_eq!(line.words, "shy, lively hair");
    assert_eq!(line.purpose.as_deref(), Some("For streaming"));
    assert_eq!(line.art.as_deref(), Some("From girl.png"));
    assert_eq!(line.budget, "Budget 0 paid image requests · 0 left");
    assert!(line.spent_out);
    assert_eq!(
        (line.edit, line.how),
        ("Edit brief", Some("How it was made"))
    );
}

#[test]
fn in_manual_mode_a_new_character_is_the_character_job_form() {
    let mut room = Room::new();
    room.wb().set_manual_mode(true).unwrap();
    room.wb()
        .window_action(WindowAction::NewFromDrawing)
        .unwrap();
    assert!(room.bench.workbench.brief_view().is_none());
    assert!(room.bench.workbench.job_panel_view().is_some());

    room.wb().close_character_jobs();
    let layers = room.dir.path().join("girl-layers");
    std::fs::create_dir_all(&layers).unwrap();
    room.wb().set_manual_mode(false).unwrap();
    assert_eq!(
        room.wb().drop_files(vec![layers]).unwrap(),
        Dropped::Brief,
        "outside it, layers start a brief"
    );
    let view = room.view();
    assert_eq!(
        (view.art.given.as_deref(), view.art.kind),
        (Some("girl-layers"), Some("Layers"))
    );
}

#[test]
fn the_person_raises_a_kept_brief_s_budget_from_the_review_room() {
    let mut room = Room::new();
    let session = room.started("0");
    room.wb().open_brief(session);
    let view = room.view();
    assert_eq!(
        (view.title, view.subtitle.as_deref()),
        ("Brief", Some("girl"))
    );
    assert!(view.art.drop.is_none(), "a kept brief's art is only read");
    assert_eq!(view.art.given.as_deref(), Some("girl.png"));
    assert_eq!(view.words.text, "shy, lively hair");
    assert_eq!(view.budget.text, "0");
    assert_eq!(view.budget.spent.as_deref(), Some("0 spent, 0 left"));
    assert!(view.budget.spent_out);
    assert_eq!(view.submit.label, "Save brief");
    assert_eq!(view.submit.reason.as_deref(), Some(brief::UNCHANGED));
    assert_eq!(view.how, Some("How it was made"));
    let other = room.drawing_file("other.png");
    assert!(room.wb().set_brief_art(vec![other]).is_err());

    room.wb().set_brief_budget("5");
    room.wb().submit_brief().unwrap().unwrap();
    room.bench.settle();
    assert!(room.bench.workbench.brief_view().is_none());
    let kept = room.brief(session).unwrap();
    assert_eq!((kept.budget, kept.words.as_str()), (5, "shy, lively hair"));
    let line = room
        .bench
        .workbench
        .review_panel(session)
        .unwrap()
        .brief
        .unwrap();
    assert_eq!(line.budget, "Budget 5 paid image requests · 5 left");
    assert!(!line.spent_out);
}

#[test]
fn how_it_was_made_reads_the_job_and_says_who_set_each_setting() {
    let mut room = Room::new();
    let session = room.started("3");
    let tuning = match common::body(room.bench.agent(Command::CharacterJobGet { session })) {
        ResponseBody::CharacterJob { job: Some(job) } => job.rig.tuning[0].clone(),
        other => panic!("no job: {other:?}"),
    };
    let off = tuning.max.map_or(tuning.default + 0.5, |max| {
        if max > tuning.default {
            tuning.default + (max - tuning.default) / 2.0
        } else {
            tuning.default - 0.5
        }
    });
    let by_claude = EditStamp {
        author: Some(ReviewAuthor::Agent {
            id: "claude:1".to_owned(),
            name: "Claude".to_owned(),
        }),
        note: None,
    };
    let command = Command::CharacterJobSettingsSet {
        session,
        settings: JobSettings {
            blush: Some(false),
            tuning: vec![JobTuningValue {
                key: tuning.key.clone(),
                value: Some(off),
            }],
            ..JobSettings::default()
        },
    };
    let host = room.bench.host.clone();
    let reply =
        std::thread::spawn(move || host.handle(Request::new(1, command).stamped(by_claude)))
            .join()
            .unwrap();
    assert!(matches!(reply, Reply::Ok { .. }), "{reply:?}");

    room.wb().open_how_it_was_made(session);
    let how = room.how();
    assert!(!how.loading && how.error.is_none() && how.empty.is_none());
    assert_eq!(how.subtitle.as_deref(), Some("girl"));
    assert!(how.change.is_none(), "outside manual mode it is read only");
    let titles: Vec<&str> = how.units.iter().map(|u| u.title).collect();
    assert_eq!(
        titles,
        [
            "Body layers",
            "Face layers",
            "Mouth shapes",
            "Closed eyes",
            "Head turns"
        ]
    );
    assert!(
        how.units
            .iter()
            .all(|u| u.asked == "Not asked yet" && !u.prompt.is_empty())
    );
    assert!(how.units[0].service.starts_with("Gemini"));
    let body = &how.units[0];
    assert!(body.prompt.ends_with('…') && !body.prompt.contains('\n'));
    assert_eq!(body.prompt_toggle, Some("Show the whole prompt"));
    room.wb().toggle_whole_prompt(body.unit);
    let whole = room.how();
    assert!(whole.units[0].prompt_whole && whole.units[0].prompt.len() > body.prompt.len());
    assert_eq!(whole.units[0].prompt_toggle, Some("Show less"));
    let blush = how.rig.iter().find(|row| row.label == "Blush").unwrap();
    assert_eq!(blush.value, "Off");
    assert_eq!(
        (blush.by.as_deref(), blush.agent),
        (Some("Set by Claude"), true)
    );
    let hair = how
        .rig
        .iter()
        .find(|row| row.label == "Hair shadow")
        .unwrap();
    assert_eq!((hair.value.as_str(), hair.by.as_ref()), ("On", None));
    let total = how
        .tunings_toggle
        .as_deref()
        .unwrap()
        .trim_start_matches("Show all ")
        .to_owned();
    assert_eq!(
        how.tunings_heading,
        format!("Tunings · 1 of {total} changed")
    );
    assert_eq!(how.tunings.len(), 1);
    assert_eq!(how.tunings[0].label, tuning.key);
    assert!(how.tunings[0].agent);
    assert_eq!(how.spent, "No paid image requests yet");
    assert_eq!(how.budget, "Budget 3 paid image requests · 3 left");

    room.wb().show_all_tunings(true);
    let all = room.how();
    assert_eq!(all.tunings.len().to_string(), total);
    assert_eq!(all.tunings_toggle.as_deref(), Some("Show the changed ones"));

    // The budget raised in the brief shows here once it is kept.
    room.wb().open_brief(session);
    room.wb().set_brief_budget("4");
    room.wb().submit_brief().unwrap();
    assert_eq!(room.how().budget, "Budget 4 paid image requests · 4 left");

    room.wb().set_manual_mode(true).unwrap();
    let how = room.how();
    assert_eq!(how.change, Some("Change in the character job…"));
    room.wb().change_how_it_was_made();
    room.bench.settle();
    assert!(room.bench.workbench.how_view().is_none());
    assert!(room.bench.workbench.job_panel_view().is_some());
}

#[test]
fn a_model_without_a_job_or_brief_shows_neither() {
    let mut room = Room::new();
    room.wb().new_tab().unwrap();
    room.bench.settle();
    let session = room.bench.workbench.active().unwrap();
    assert!(
        room.bench
            .workbench
            .review_panel(session)
            .unwrap()
            .brief
            .is_none()
    );
    room.wb().open_how_it_was_made(session);
    assert!(room.how().empty.is_some());
}

#[test]
fn the_connect_card_shows_the_person_s_taste_note() {
    let mut room = Room::new();
    room.wb().open_connect();
    let card = room.bench.workbench.connect_card().unwrap();
    let taste = card.taste.unwrap();
    assert!(taste.text.is_empty());
    assert!(taste.empty.contains("No taste note yet"));
    room.wb().close_connect();

    room.bench.agent(Command::TasteAdd {
        line: "subtle hair".to_owned(),
    });
    room.wb().open_connect();
    let card = room.bench.workbench.connect_card().unwrap();
    assert_eq!(card.taste.unwrap().text, "subtle hair");
}
