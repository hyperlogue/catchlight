//! The character job's protocol commands, as an agent sends them, against
//! an editor whose paid image models are the stand-ins of the tests above:
//! nothing here reaches a real service or spends anything.

use std::sync::Condvar;

use catchlight_editor_protocol::{
    CharacterJobInfo, JobFileState, JobOrigin, JobPromptChoice, JobServiceChoice, JobSettings,
    JobTuningValue, JobUnit, JobUnitState,
};

use super::*;
use crate::editor::Attachments;

/// Holds each split request while shut, so a run can be seen going.
#[derive(Debug, Default)]
struct Gate {
    shut: Mutex<bool>,
    opened: Condvar,
    asked: AtomicUsize,
}

impl Gate {
    fn shut(&self) {
        *self.shut.lock().unwrap() = true;
    }

    fn open(&self) {
        *self.shut.lock().unwrap() = false;
        self.opened.notify_all();
    }

    fn pass(&self) {
        self.asked.fetch_add(1, Ordering::SeqCst);
        drop(
            self.opened
                .wait_while(self.shut.lock().unwrap(), |shut| *shut)
                .unwrap(),
        );
    }

    /// Until `count` split requests were made.
    fn asked(&self, count: usize) {
        for _ in 0..3000 {
            if self.asked.load(Ordering::SeqCst) >= count {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("never asked to split {count} times");
    }
}

#[derive(Debug)]
struct GatedSplitter {
    gate: Arc<Gate>,
    inner: Arc<Splitter>,
}

impl LayerSplitter for GatedSplitter {
    fn ask_layers(
        &self,
        pictures: &[&Rgb8],
        prompt: &str,
        size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Reply> {
        self.gate.pass();
        self.inner.ask_layers(pictures, prompt, size)
    }
}

#[derive(Debug, Default)]
pub(super) struct Gated {
    pub(super) services: Services,
    gate: Arc<Gate>,
}

impl ImageServices for Gated {
    fn splitter(&self) -> Result<Hired<dyn LayerSplitter + Send + Sync>, EditorError> {
        Ok(Hired {
            model: "splitting-model".to_owned(),
            client: Box::new(GatedSplitter {
                gate: self.gate.clone(),
                inner: self.services.splitter.clone(),
            }),
        })
    }

    fn editor(
        &self,
        service: ImageService,
    ) -> Result<Hired<dyn ImageEditor + Send + Sync>, EditorError> {
        self.services.editor(service)
    }
}

/// An editor driven as an agent drives it, over the protocol alone.
pub(super) struct Agent {
    pub(super) editor: Arc<Editor>,
    pub(super) services: Arc<Gated>,
    made: AtomicUsize,
    _dir: tempfile::TempDir,
}

impl Agent {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let editor = Arc::new(file_editor(dir.path()));
        editor.allow_runs();
        let services = Arc::new(Gated::default());
        editor.set_image_services(services.clone());
        Self {
            editor,
            services,
            made: AtomicUsize::new(0),
            _dir: dir,
        }
    }

    /// The folder the editor's store serves.
    pub(super) fn root(&self) -> &Path {
        self._dir.path()
    }

    pub(super) fn send_with(
        &self,
        command: Command,
        attached: Vec<(String, Vec<u8>)>,
    ) -> (Answer, Option<crate::Payload>) {
        let attachments: Attachments = attached.into_iter().collect();
        self.editor
            .handle_with(Request::new(1, command), attachments)
    }

    pub(super) fn ok_with(
        &self,
        command: Command,
        attached: Vec<(String, Vec<u8>)>,
    ) -> ResponseBody {
        match self.send_with(command, attached).0 {
            Answer::Ok { body, .. } => body,
            other => panic!("{other:?}"),
        }
    }

    pub(super) fn ok(&self, command: Command) -> ResponseBody {
        self.ok_with(command, Vec::new())
    }

    pub(super) fn refused_with(
        &self,
        command: Command,
        attached: Vec<(String, Vec<u8>)>,
    ) -> (ErrorCode, String) {
        match self.send_with(command, attached).0 {
            Answer::Err { code, message, .. } => (code, message),
            other => panic!("not refused: {other:?}"),
        }
    }

    pub(super) fn refused(&self, command: Command) -> (ErrorCode, String) {
        self.refused_with(command, Vec::new())
    }

    /// A session kept in a project of its own.
    pub(super) fn session(&self, name: &str) -> SessionId {
        let session = self.unsaved(name);
        let made = self.made.fetch_add(1, Ordering::SeqCst);
        self.ok(Command::Save {
            session,
            path: Some(format!("{name}-{made}.clp")),
        });
        session
    }

    pub(super) fn unsaved(&self, name: &str) -> SessionId {
        match self.ok(Command::SessionNew {
            name: Some(name.to_owned()),
            source: None,
        }) {
            ResponseBody::Session { session, .. } => session,
            other => panic!("{other:?}"),
        }
    }

    pub(super) fn job(&self, session: SessionId) -> CharacterJobInfo {
        match self.ok(Command::CharacterJobGet { session }) {
            ResponseBody::CharacterJob { job: Some(job) } => *job,
            other => panic!("{other:?}"),
        }
    }

    pub(super) fn create_from_drawing(&self, session: SessionId) {
        let body = self.ok_with(
            Command::CharacterJobCreate {
                session,
                file_name: Some("girl.png".to_owned()),
            },
            vec![("drawing".to_owned(), drawing(240))],
        );
        assert!(matches!(body, ResponseBody::Empty), "{body:?}");
    }

    pub(super) fn run(&self, session: SessionId, units: &[JobUnit]) -> ResponseBody {
        self.ok(Command::CharacterJobRun {
            session,
            units: units.to_vec(),
            services: Vec::new(),
            if_revision: None,
        })
    }

    /// Until the session's run ends.
    pub(super) fn ended(&self, session: SessionId) -> RunState {
        self.editor.character_jobs().run_of(session).unwrap().wait()
    }

    pub(super) fn settings(
        &self,
        session: SessionId,
        settings: JobSettings,
    ) -> Result<(), (ErrorCode, String)> {
        match self
            .send_with(
                Command::CharacterJobSettingsSet { session, settings },
                Vec::new(),
            )
            .0
        {
            Answer::Ok { .. } => Ok(()),
            Answer::Err { code, message, .. } => Err((code, message)),
            other => panic!("{other:?}"),
        }
    }
}

fn unit(job: &CharacterJobInfo, unit: JobUnit) -> &catchlight_editor_protocol::JobUnitInfo {
    job.units.iter().find(|u| u.unit == unit).unwrap()
}

fn file<'j>(job: &'j CharacterJobInfo, key: &str) -> &'j catchlight_editor_protocol::JobFileInfo {
    job.files.iter().find(|f| f.key == key).unwrap()
}

/// The given face as a folder's files, named from the folder's parent.
fn face_folder() -> Vec<(String, Vec<u8>)> {
    given_face()
        .files
        .into_iter()
        .map(|(name, bytes)| {
            let file = match name.strip_prefix("texture:") {
                Some(layer) => format!("{layer}.png"),
                None => "info.json".to_owned(),
            };
            (format!("folder:akari/{file}"), bytes)
        })
        .collect()
}

#[test]
fn a_job_starts_from_a_drawing_and_tells_its_files_units_plan_and_settings() {
    let agent = Agent::new();
    let session = agent.session("girl");
    assert!(matches!(
        agent.ok(Command::CharacterJobGet { session }),
        ResponseBody::CharacterJob { job: None }
    ));
    agent.create_from_drawing(session);
    let (code, why) = agent.refused_with(
        Command::CharacterJobCreate {
            session,
            file_name: None,
        },
        vec![("drawing".to_owned(), drawing(200))],
    );
    assert_eq!(code, ErrorCode::BadRequest);
    assert!(why.contains("has a character job already"), "{why}");

    let job = agent.job(session);
    assert_eq!(job.name, "girl");
    let drawn = file(&job, DRAWING);
    assert_eq!(drawn.state, JobFileState::Given);
    assert_eq!(
        drawn.versions[0].origin,
        JobOrigin::Given {
            file_name: "girl.png".to_owned()
        }
    );
    assert_eq!(file(&job, LAYER_INFO).state, JobFileState::ReadyToGenerate);
    assert!(file(&job, HEAD).optional);
    assert_eq!(job.units.len(), 3);
    assert!(job.units.iter().all(|u| u.unavailable.is_none()));
    assert!(job.units.iter().all(|u| u.state == JobUnitState::Idle));
    let body = unit(&job, JobUnit::Body);
    assert_eq!((body.service, body.usd), (ImageService::Gemini, Some(0.48)));
    assert!(!body.prompt.is_empty() && !body.prompt_edited);

    // Without layers, the whole job is the split and the picture.
    let planned: Vec<JobUnit> = job.whole.units.iter().map(|p| p.unit).collect();
    assert_eq!(planned, [JobUnit::Body, JobUnit::Face, JobUnit::MouthSheet]);
    assert_eq!(job.whole.requests, 3);
    assert!((job.whole.usd - (2.0 * 0.48 + 0.08)).abs() < 1e-9);
    assert_eq!(job.whole.seconds, 135 + 70 + 45);
    assert_eq!(
        job.rig.unavailable.as_deref(),
        Some("Rigging needs layers.")
    );
    assert_eq!(job.rig.tuning.len(), tuning_keys().len());
    assert!(job.rig.tuning.iter().all(|t| t.value.is_none()));
    assert!(job.rig.options.blush && !job.rig.hand_edited);
    assert!(job.providers.is_empty(), "this editor keeps no image model");
    assert_eq!((job.spent.requests, job.responses.len()), (0, 0));
    assert!(job.run.is_none());

    // Loose pictures start no job.
    let other = agent.session("boy");
    let (_, why) = agent.refused_with(
        Command::CharacterJobCreate {
            session: other,
            file_name: None,
        },
        vec![("mouth_sheet".to_owned(), drawing(10))],
    );
    assert!(why.contains("starts no job"), "{why}");
    agent.ok(Command::CharacterJobCreate {
        session: other,
        file_name: None,
    });
    let empty = agent.job(other);
    assert_eq!(file(&empty, DRAWING).state, JobFileState::AwaitingFile);
    assert_eq!(
        empty.whole.unavailable.as_deref(),
        Some("There is no drawing to split yet.")
    );
}

#[test]
fn a_run_answers_at_once_and_its_progress_and_spending_are_read_back() {
    let agent = Agent::new();
    let session = agent.session("girl");
    agent.create_from_drawing(session);
    let heard = Arc::new(AtomicUsize::new(0));
    let counted = heard.clone();
    let _subscribed = agent.editor.subscribe(Box::new(move |event| {
        if matches!(event, Event::CharacterJobChanged { .. }) {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    }));

    agent.services.gate.shut();
    let ResponseBody::CharacterJobRun { run, plan } = agent.run(session, &[JobUnit::Face]) else {
        panic!("not a run");
    };
    assert!(run.going && run.run > 0);
    let planned: Vec<_> = plan.units.iter().map(|p| (p.unit, p.paid)).collect();
    assert_eq!(planned, [(JobUnit::Body, true), (JobUnit::Face, true)]);
    agent.services.gate.asked(1);
    let job = agent.job(session);
    let going = job.run.clone().unwrap();
    assert!(going.going && going.seconds_left.is_some());
    assert!(
        matches!(
            unit(&job, JobUnit::Body).state,
            JobUnitState::Running { expected: 135, .. }
        ),
        "{job:?}"
    );
    assert_eq!(unit(&job, JobUnit::Face).state, JobUnitState::Waiting);

    // One run at a time, in this session or another.
    let other = agent.session("boy");
    agent.create_from_drawing(other);
    let (_, why) = agent.refused(Command::CharacterJobRun {
        session: other,
        units: vec![JobUnit::Body],
        services: Vec::new(),
        if_revision: None,
    });
    assert_eq!(
        why,
        "girl is generating; one character generates at a time."
    );
    let (_, why) = agent.refused(Command::CharacterJobSettingsSet {
        session,
        settings: JobSettings {
            prompts: vec![JobPromptChoice {
                unit: JobUnit::Body,
                prompt: Some("Split it.".to_owned()),
            }],
            ..JobSettings::default()
        },
    });
    assert_eq!(why, PROMPT_WHILE_GENERATING);

    // A stop lets the body finish and starts nothing more.
    agent.ok(Command::CharacterJobCancel { session });
    assert!(agent.job(session).run.unwrap().stopping);
    agent.services.gate.open();
    let ended = agent.ended(session);
    assert!(!ended.going && ended.error.is_none());
    let job = agent.job(session);
    assert!(matches!(
        unit(&job, JobUnit::Body).state,
        JobUnitState::Done { .. }
    ));
    assert_eq!(unit(&job, JobUnit::Face).state, JobUnitState::Stopped);
    assert_eq!(job.spent.requests, 1);
    assert!((job.spent.usd - 0.48).abs() < 1e-9);
    assert!(heard.load(Ordering::SeqCst) >= 3, "each step is told");
    let (code, _) = agent.refused(Command::CharacterJobCancel { session });
    assert_eq!(code, ErrorCode::BadRequest, "nothing goes to stop");

    // The whole job: the face on the kept body, then the picture.
    let job = agent.job(session);
    let planned: Vec<_> = job.whole.units.iter().map(|p| p.unit).collect();
    assert_eq!(planned, [JobUnit::Face, JobUnit::MouthSheet]);
    agent.run(session, &[]);
    let ended = agent.ended(session);
    assert!(
        ended
            .units
            .iter()
            .all(|(_, _, state)| matches!(state, UnitState::Done { .. }))
    );
    let job = agent.job(session);
    for key in [LAYER_INFO, MOUTH_SHEET] {
        assert_eq!(file(&job, key).state, JobFileState::Generated, "{key}");
    }
    assert_eq!(job.spent.requests, 3);
    assert!((job.spent.usd - (2.0 * 0.48 + 0.08)).abs() < 1e-9);
    assert_eq!(
        job.whole.unavailable.as_deref(),
        Some(info::NOTHING_MISSING)
    );
    let (code, why) = agent.refused(Command::CharacterJobRun {
        session,
        units: Vec::new(),
        services: Vec::new(),
        if_revision: None,
    });
    assert_eq!(
        (code, why.as_str()),
        (ErrorCode::BadRequest, info::NOTHING_MISSING)
    );
}

#[test]
fn a_run_is_refused_for_a_moved_revision_a_model_kept_nowhere_and_a_split_service() {
    let agent = Agent::new();
    let session = agent.session("girl");
    agent.create_from_drawing(session);
    let shown = agent.job(session).revision;
    agent
        .settings(
            session,
            JobSettings {
                blush: Some(false),
                ..JobSettings::default()
            },
        )
        .unwrap();
    let (code, _) = agent.refused(Command::CharacterJobRun {
        session,
        units: vec![JobUnit::Body],
        services: Vec::new(),
        if_revision: Some(shown),
    });
    assert_eq!(code, ErrorCode::RevisionConflict);
    let (_, why) = agent.refused(Command::CharacterJobRun {
        session,
        units: vec![JobUnit::Body],
        services: vec![JobServiceChoice {
            unit: JobUnit::Body,
            service: Some(ImageService::OpenAi),
        }],
        if_revision: None,
    });
    assert_eq!(why, "the layers are always split by Gemini");

    let unsaved = agent.unsaved("loose");
    agent.create_from_drawing(unsaved);
    let (_, why) = agent.refused(Command::CharacterJobRun {
        session: unsaved,
        units: vec![JobUnit::Body],
        services: Vec::new(),
        if_revision: None,
    });
    assert_eq!(why, SAVE_FIRST);
    assert_eq!(agent.services.services.splits(), 0, "nothing was asked for");
}

#[test]
fn settings_are_checked_as_the_panel_checks_them_and_kept_all_or_none() {
    let agent = Agent::new();
    let session = agent.session("girl");
    agent.create_from_drawing(session);
    let key = tuning_keys().into_iter().next().unwrap();
    let refused = agent.settings(
        session,
        JobSettings {
            blush: Some(false),
            tuning: vec![JobTuningValue {
                key: "no_such_key".to_owned(),
                value: Some(1.0),
            }],
            ..JobSettings::default()
        },
    );
    assert_eq!(refused.unwrap_err().0, ErrorCode::BadRequest);
    assert!(agent.job(session).rig.options.blush, "nothing was kept");
    let refused = agent.settings(
        session,
        JobSettings {
            services: vec![JobServiceChoice {
                unit: JobUnit::Face,
                service: Some(ImageService::OpenAi),
            }],
            ..JobSettings::default()
        },
    );
    assert_eq!(
        refused.unwrap_err().1,
        "the layers are always split by Gemini"
    );

    let changed = key.default + 0.01;
    agent
        .settings(
            session,
            JobSettings {
                hair_shadow: Some(false),
                tuning: vec![JobTuningValue {
                    key: key.key.to_owned(),
                    value: Some(changed),
                }],
                services: vec![JobServiceChoice {
                    unit: JobUnit::MouthSheet,
                    service: Some(ImageService::OpenAi),
                }],
                prompts: vec![JobPromptChoice {
                    unit: JobUnit::MouthSheet,
                    prompt: Some("Nine small mouths.".to_owned()),
                }],
                units: Some(vec![JobUnit::Face, JobUnit::MouthSheet]),
                ..JobSettings::default()
            },
        )
        .unwrap();
    let job = agent.job(session);
    assert!(!job.rig.options.hair_shadow && job.rig.options.blush);
    let tuned = job.rig.tuning.iter().find(|t| t.key == key.key).unwrap();
    assert_eq!(tuned.value, Some(changed));
    let mouths = unit(&job, JobUnit::MouthSheet);
    assert_eq!(mouths.service, ImageService::OpenAi);
    assert_eq!(mouths.usd, None, "OpenAI's price is not known");
    assert!(mouths.prompt_edited && mouths.included);
    assert_eq!(mouths.prompt, "Nine small mouths.");
    assert!(!unit(&job, JobUnit::Body).included);
    let planned: Vec<_> = job
        .whole
        .units
        .iter()
        .map(|p| (p.unit, p.service))
        .collect();
    assert_eq!(
        planned,
        [
            (JobUnit::Body, ImageService::Gemini),
            (JobUnit::Face, ImageService::Gemini),
            (JobUnit::MouthSheet, ImageService::OpenAi)
        ],
        "the face brings the body"
    );
    assert_eq!(job.whole.unpriced, 1);

    // The rig's own value is no override; a reset takes every one back.
    agent
        .settings(
            session,
            JobSettings {
                tuning: vec![JobTuningValue {
                    key: key.key.to_owned(),
                    value: Some(key.default),
                }],
                prompts: vec![JobPromptChoice {
                    unit: JobUnit::MouthSheet,
                    prompt: None,
                }],
                units: Some(Unit::ALL.map(JobUnit::from).to_vec()),
                ..JobSettings::default()
            },
        )
        .unwrap();
    let job = agent.job(session);
    assert!(job.rig.tuning.iter().all(|t| t.value.is_none()));
    assert!(!unit(&job, JobUnit::MouthSheet).prompt_edited);
    assert!(job.units.iter().all(|u| u.included));
    assert!(
        agent.jobs_record(session).units.is_none(),
        "every unit is the default"
    );
}

impl Agent {
    fn jobs_record(&self, session: SessionId) -> Record {
        self.editor.character_jobs().open(session).unwrap().record
    }
}

#[test]
fn files_are_given_chosen_and_read_back_and_layers_come_as_a_folder() {
    let agent = Agent::new();
    let session = agent.session("akari");
    agent.ok_with(
        Command::CharacterJobCreate {
            session,
            file_name: None,
        },
        face_folder(),
    );
    let job = agent.job(session);
    assert_eq!(job.name, "akari");
    assert_eq!(job.layer_sets.len(), 1);
    assert_eq!(job.layer_sets[0].size, [300, 260]);
    assert_eq!(
        job.layer_sets[0].origin,
        JobOrigin::Given {
            file_name: "akari".to_owned()
        }
    );
    assert_eq!(file(&job, "layers/mouth").state, JobFileState::Given);

    // A picture given twice, then the first chosen again.
    let give = |bytes: Vec<u8>, name: &str| match agent.ok_with(
        Command::CharacterJobFileGive {
            session,
            key: MOUTH_SHEET.to_owned(),
            file_name: Some(name.to_owned()),
        },
        vec![("file".to_owned(), bytes)],
    ) {
        ResponseBody::CharacterJobFile { version, .. } => version,
        other => panic!("{other:?}"),
    };
    let first = give(drawing(90), "one.png");
    let second = give(drawing(120), "two.png");
    assert_ne!(first, second);
    agent.ok(Command::CharacterJobFileSelect {
        session,
        key: MOUTH_SHEET.to_owned(),
        version: first,
    });
    let job = agent.job(session);
    assert_eq!(file(&job, MOUTH_SHEET).current, Some(first));
    let (reply, payload) = agent.send_with(
        Command::CharacterJobFileGet {
            session,
            key: MOUTH_SHEET.to_owned(),
            version: None,
        },
        Vec::new(),
    );
    assert!(matches!(reply, Answer::Ok { .. }));
    let payload = payload.unwrap();
    assert_eq!(payload.content_type, "image/png");
    assert_eq!(payload.bytes, drawing(90));
    let (_, why) = agent.refused_with(
        Command::CharacterJobFileGive {
            session,
            key: MOUTH_SHEET.to_owned(),
            file_name: None,
        },
        Vec::new(),
    );
    assert!(why.contains("as `file`"), "{why}");

    // A layer comes on its canvas; the layers put together.
    let (_, layer) = agent.send_with(
        Command::CharacterJobFileGet {
            session,
            key: "layers/mouth".to_owned(),
            version: None,
        },
        Vec::new(),
    );
    let layer = images::decode_rgba(&layer.unwrap().bytes).unwrap();
    assert_eq!(layer.shape(), (260, 300));
    let (_, composed) = agent.send_with(
        Command::CharacterJobFileGet {
            session,
            key: LAYERS.to_owned(),
            version: None,
        },
        Vec::new(),
    );
    let composed = images::decode_rgba(&composed.unwrap().bytes).unwrap();
    assert_eq!(composed.shape(), (260, 300));

    // Other layers by name make a second set; the first is chosen again.
    let set = match agent.ok_with(
        Command::CharacterJobFileGive {
            session,
            key: LAYERS.to_owned(),
            file_name: Some("akari-again".to_owned()),
        },
        given_face().files,
    ) {
        ResponseBody::CharacterJobFile { version, .. } => version,
        other => panic!("{other:?}"),
    };
    let job = agent.job(session);
    assert_eq!(job.layer_sets.len(), 2);
    assert!(job.layer_sets.iter().any(|s| s.set == set && s.current));
    let older = job.layer_sets[0].set;
    agent.ok(Command::CharacterJobFileSelect {
        session,
        key: LAYERS.to_owned(),
        version: older,
    });
    assert!(agent.job(session).layer_sets[0].current);
    let (_, why) = agent.refused_with(
        Command::CharacterJobFileGive {
            session,
            key: LAYERS.to_owned(),
            file_name: None,
        },
        [face_folder(), vec![("info".to_owned(), b"{}".to_vec())]].concat(),
    );
    assert!(why.contains("not both"), "{why}");
}

#[test]
fn a_picture_of_closed_eyes_beside_see_throughs_layers_is_left_out() {
    let agent = Agent::new();
    let session = agent.session("akari");
    let mut folder = face_folder();
    folder.push(("folder:akari/closed-eyes.png".to_owned(), drawing(90)));
    agent.ok_with(
        Command::CharacterJobCreate {
            session,
            file_name: None,
        },
        folder,
    );
    let job = agent.job(session);
    let keys: Vec<&str> = job.files.iter().map(|file| file.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "drawing",
            "layers/info",
            "layers/face",
            "layers/eyewhite",
            "layers/irides",
            "layers/eyelash",
            "layers/mouth",
            "head",
            "mouth_sheet"
        ]
    );
}

#[test]
fn a_layer_folder_is_kept_as_its_layers_and_rigged_as_the_folder_is() {
    let agent = Agent::new();
    let folder = tempfile::tempdir().unwrap();
    let attached = lans_layer_folder(folder.path());
    let stack = folder.path().join("lan");
    let given = |name: &str| std::fs::read(stack.join(name)).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&given("layers.json")).unwrap();
    let names: Vec<&str> = manifest["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|layer| layer["name"].as_str().unwrap())
        .collect();
    let session = agent.session("lan");
    agent.ok_with(
        Command::CharacterJobCreate {
            session,
            file_name: None,
        },
        attached,
    );

    let job = agent.job(session);
    assert_eq!(job.layer_sets.len(), 1);
    assert_eq!(job.layer_sets[0].size, [256, 970]);
    assert_eq!(
        job.layer_sets[0].origin,
        JobOrigin::Given {
            file_name: "lan".to_owned()
        }
    );
    let layers: Vec<&str> = job
        .files
        .iter()
        .filter(|file| file.key != LAYER_INFO)
        .filter_map(|file| file.key.strip_prefix(LAYERS))
        .collect();
    assert_eq!(layers, names, "each layer by its name, in paint order");
    assert_eq!(file(&job, DRAWING).state, JobFileState::Given);
    assert_eq!(unit(&job, JobUnit::MouthSheet).unavailable, None);
    let set = agent.jobs_record(session).current_set().unwrap().id;
    let small = agent
        .editor
        .character_jobs()
        .layer_set_picture(session, set, 128)
        .unwrap();
    assert_eq!(images::shape(&small).unwrap(), (128, 34));
    let (_, info) = agent.send_with(
        Command::CharacterJobFileGet {
            session,
            key: LAYER_INFO.to_owned(),
            version: None,
        },
        Vec::new(),
    );
    let info: serde_json::Value = serde_json::from_slice(&info.unwrap().bytes).unwrap();
    for layer in manifest["layers"].as_array().unwrap() {
        let name = layer["name"].as_str().unwrap();
        let blended =
            layer["opacity"] == 0.0 || layer["blend"].as_str().is_some_and(|b| b != "Normal");
        let hidden = info["parts"][name]["hidden"].as_bool().unwrap_or(false);
        assert_eq!(hidden, blended, "only a plain layer is composed: {name}");
    }

    // The rig reads the folder as `catchlight-editor rig` does: its
    // manifest, files and drawing, each layer's file under the layer's key.
    let source = |agent: &Agent| {
        let files = agent
            .editor
            .with_session(session, |s| Ok(s.files.snapshot()))
            .unwrap();
        match source::source(&files, &agent.jobs_record(session)).unwrap() {
            source::Source::Stack {
                manifest,
                textures,
                drawing,
            } => {
                let manifest: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
                (manifest, textures, drawing)
            }
            source::Source::SeeThrough(_) => panic!("not a layer folder"),
        }
    };
    let (rebuilt, textures, drawing) = source(&agent);
    assert_eq!(drawing, given("drawing.png"));
    let mut expected = manifest.clone();
    for layer in expected["layers"].as_array_mut().unwrap() {
        let key = format!("{LAYERS}{}", layer["name"].as_str().unwrap());
        assert_eq!(
            textures[&key],
            given(layer["file"].as_str().unwrap()),
            "{key}"
        );
        layer["file"] = key.into();
        for kept in [
            "drawn",
            "hair_depth",
            "hair_sway",
            "body_parts",
            "cloth_sway",
        ] {
            if let Some(key) = layer[kept].as_str() {
                assert_eq!(textures[key], given(key), "{key}");
            }
        }
    }
    assert_eq!(rebuilt, expected);
    assert_eq!(textures["strands.png"], given("strands.png"));

    agent.ok_with(
        Command::CharacterJobFileGive {
            session,
            key: MOUTH_SHEET.to_owned(),
            file_name: Some("mouth-sheet.png".to_owned()),
        },
        vec![("file".to_owned(), lans_mouth_sheet())],
    );
    let unshaded = JobSettings {
        hair_shadow: Some(false),
        ..JobSettings::default()
    };
    agent.settings(session, unshaded).unwrap();
    let rigged = agent.ok(Command::CharacterJobRig {
        session,
        replace_hand_edits: false,
    });
    assert!(
        matches!(rigged, ResponseBody::CharacterJobRigged { .. }),
        "{rigged:?}"
    );
    let parts = agent
        .editor
        .with_model(session, |model| {
            model
                .node_ids()
                .map(|id| id.as_str().to_owned())
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert!(parts.iter().any(|id| id == "torso"), "{parts:?}");
    assert!(
        !parts.iter().any(|id| id.starts_with("hair-shadow")),
        "{parts:?}"
    );

    // A layer moved on the canvas is placed where it now is; the others
    // keep their places.
    let mouth = manifest["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["name"] == "mouth")
        .unwrap();
    let picture = images::decode_rgba(&given(mouth["file"].as_str().unwrap())).unwrap();
    let [left, top] = [0, 1].map(|i| mouth["place"][i].as_f64().unwrap().round() as usize + 10);
    let moved = Rgba8::from_fn(970, 256, |y, x| {
        let (ly, lx) = (y.wrapping_sub(top), x.wrapping_sub(left));
        if ly < picture.h() && lx < picture.w() {
            picture[(ly, lx)]
        } else {
            [0; 4]
        }
    });
    agent.ok_with(
        Command::CharacterJobFileGive {
            session,
            key: "layers/mouth".to_owned(),
            file_name: Some("mouth.png".to_owned()),
        },
        vec![("file".to_owned(), images::encode_png(&moved).unwrap())],
    );
    let (rebuilt, ..) = source(&agent);
    for (layer, given) in rebuilt["layers"]
        .as_array()
        .unwrap()
        .iter()
        .zip(manifest["layers"].as_array().unwrap())
    {
        let place: Vec<f64> = (0..4)
            .map(|i| layer["place"][i].as_f64().unwrap())
            .collect();
        let was: Vec<f64> = (0..4)
            .map(|i| given["place"][i].as_f64().unwrap())
            .collect();
        if layer["name"] == "mouth" {
            assert!(
                place[0] >= left as f64 && place[1] >= top as f64,
                "{place:?} from {was:?}"
            );
        } else {
            assert_eq!(place, was, "{}", layer["name"]);
        }
    }
}

#[test]
fn a_rig_by_command_is_one_undoable_edit_and_lists_hand_edits_it_cannot_carry() {
    let agent = Agent::new();
    let session = agent.session("akari");
    agent.ok_with(
        Command::CharacterJobCreate {
            session,
            file_name: None,
        },
        given_face().files,
    );
    agent.ok_with(
        Command::CharacterJobFileGive {
            session,
            key: MOUTH_SHEET.to_owned(),
            file_name: Some("mouth-sheet.png".to_owned()),
        },
        vec![("file".to_owned(), lans_mouth_sheet())],
    );
    let empty = agent.editor.revision(session).unwrap();
    let (reply, _) = agent.send_with(
        Command::CharacterJobRig {
            session,
            replace_hand_edits: false,
        },
        Vec::new(),
    );
    let Answer::Ok {
        body: ResponseBody::CharacterJobRigged { name, saved, .. },
        rev,
        ..
    } = reply
    else {
        panic!("{reply:?}");
    };
    assert_eq!(
        (name.as_str(), saved),
        ("akari", None),
        "an empty model is not saved"
    );
    assert!(rev.is_some_and(|rev| rev > empty));
    let rigged = agent.job(session);
    assert!(rigged.rig.rigged.is_some() && !rigged.rig.hand_edited);

    // One undo takes the rig back.
    agent.ok(Command::Undo {
        session,
        if_rev: rev.unwrap(),
    });
    let undone = agent
        .editor
        .with_model(session, |model| model.authored_eq(&Model::new()).unwrap())
        .unwrap();
    assert!(undone, "the model is empty again");
    agent.ok(Command::Redo {
        session,
        if_rev: agent.editor.revision(session).unwrap(),
    });

    // A hand edit waits for the agent to say it may go.
    let root = match agent.ok(Command::NodeTree { session }) {
        ResponseBody::Tree { root } => root.id,
        other => panic!("{other:?}"),
    };
    agent.ok(Command::NodeAdd {
        session,
        parent: root,
        kind: NodeKindArg::Group,
        name: Some("by hand".to_owned()),
        node: None,
    });
    assert!(agent.job(session).rig.hand_edited);
    let ResponseBody::CharacterJobRigged {
        saved,
        kept,
        not_kept,
        ..
    } = agent.ok(Command::CharacterJobRig {
        session,
        replace_hand_edits: false,
    })
    else {
        panic!("not rigged");
    };
    let saved = saved.expect("the model as it was");
    assert_eq!(saved.label.as_deref(), Some(BEFORE_RERIG));
    assert!(saved.automatic);
    assert!(not_kept.is_empty(), "{not_kept:?}");
    assert!(
        kept.iter().any(|e| e.kind == HandEditKind::NodeAdded),
        "a node added by hand is added again: {kept:?}"
    );
    let ResponseBody::CharacterJobRigged { kept, not_kept, .. } =
        agent.ok(Command::CharacterJobRig {
            session,
            replace_hand_edits: true,
        })
    else {
        panic!("not rigged");
    };
    assert!(kept.is_empty() && not_kept.is_empty(), "clean");
}
