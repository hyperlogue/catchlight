//! A job as the protocol tells it: its files and units, what a run of the
//! whole job asks for, how its latest run goes, its rig settings and what
//! it has spent.

use std::time::{SystemTime, UNIX_EPOCH};

use catchlight_editor_protocol::{
    CharacterJobInfo, ImageService, JobFileInfo, JobFileState, JobFileVersionInfo, JobLayerSetInfo,
    JobOrigin, JobPlanInfo, JobPlannedUnit, JobProviderInfo, JobResponseInfo, JobRigInfo,
    JobSettingBy, JobSpentInfo, JobTuningInfo, JobUnitInfo, JobUnitState, SessionId,
};

use super::estimate::{expected, usd};
use super::{
    CharacterJob, CharacterJobs, Cost, FileState, RunPlan, Unit, VersionOrigin, tuning_keys,
};
use crate::EditorError;

/// Milliseconds since the Unix epoch.
pub(super) fn millis(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

fn origin(origin: &VersionOrigin) -> JobOrigin {
    match origin {
        VersionOrigin::Generated {
            service,
            model,
            responses,
        } => JobOrigin::Generated {
            service: *service,
            model: model.clone(),
            responses: responses.clone(),
        },
        VersionOrigin::Given { file_name } => JobOrigin::Given {
            file_name: file_name.clone(),
        },
    }
}

const fn file_state(state: FileState) -> JobFileState {
    match state {
        FileState::AwaitingFile => JobFileState::AwaitingFile,
        FileState::ReadyToGenerate => JobFileState::ReadyToGenerate,
        FileState::Generated => JobFileState::Generated,
        FileState::Given => JobFileState::Given,
    }
}

/// Why a run of the whole job asks for nothing.
pub const NOTHING_MISSING: &str = "Nothing is missing: every unit the whole job runs has its \
                                   files. Name the units to run them again.";

/// `plan` as the protocol tells it.
#[must_use]
pub fn plan_info(plan: &RunPlan) -> JobPlanInfo {
    let (usd, unpriced) = plan.usd();
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    JobPlanInfo {
        units: plan
            .units
            .iter()
            .map(|planned| JobPlannedUnit {
                unit: planned.unit.into(),
                service: planned.service,
                paid: planned.cost == Cost::Paid,
            })
            .collect(),
        requests: count(plan.paid()),
        usd,
        unpriced: count(unpriced),
        seconds: plan.seconds(),
        unavailable: None,
    }
}

/// What `plan` asks for and roughly costs, in words: "3 paid requests,
/// about $0.39". Runs are native.
#[cfg(not(target_arch = "wasm32"))]
#[must_use]
pub fn estimate(plan: &JobPlanInfo) -> String {
    let price = match plan.unpriced {
        0 => format!("about ${:.2}", plan.usd),
        n => format!("about ${:.2} and {n} of unknown price", plan.usd),
    };
    format!("{}, {price}", crate::brief::requests_text(plan.requests))
}

impl CharacterJobs<'_> {
    /// The service a picture is drawn by unless the job chose one: Gemini,
    /// which splits anyway, so one key does everything, unless only `OpenAI`
    /// has a key.
    #[must_use]
    #[cfg_attr(
        target_arch = "wasm32",
        expect(clippy::missing_const_for_fn, reason = "reads keys elsewhere")
    )]
    pub fn default_service(&self) -> ImageService {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let keyed = |service| {
                self.editor
                    .image_model()
                    .and_then(|model| model.status_of(service).ok())
                    .is_some_and(|status| {
                        matches!(
                            status.key,
                            catchlight_editor_protocol::ApiKeySource::Saved
                                | catchlight_editor_protocol::ApiKeySource::Environment
                        )
                    })
            };
            if keyed(ImageService::OpenAi) && !keyed(ImageService::Gemini) {
                return ImageService::OpenAi;
            }
        }
        ImageService::Gemini
    }

    /// The service `unit` asks: Gemini for the split; for a picture,
    /// `chosen` for this run, else the job's choice, else `default`.
    #[must_use]
    pub fn service_of(
        job: &CharacterJob,
        unit: Unit,
        chosen: Option<ImageService>,
        default: ImageService,
    ) -> ImageService {
        match unit.picture() {
            None => ImageService::Gemini,
            Some(_) => chosen
                .or_else(|| job.chosen_service(unit))
                .unwrap_or(default),
        }
    }

    /// What a run of `units` and those they bring asks for, each picture
    /// with the service `chosen` gives it; of the whole job when `units` is
    /// empty. Why not when it cannot run, as `available` says.
    pub fn plan_for(
        job: &CharacterJob,
        units: &[Unit],
        chosen: impl Fn(Unit) -> ImageService,
        available: &[(Unit, Result<(), String>)],
    ) -> Result<RunPlan, String> {
        let units = if units.is_empty() {
            job.whole(available)
        } else {
            units.to_vec()
        };
        if units.is_empty() {
            let blocked = Unit::ALL
                .into_iter()
                .filter(|&unit| job.included(unit) && job.missing(unit))
                .find_map(|unit| available.iter().find(|(u, _)| *u == unit)?.1.clone().err());
            return Err(blocked.unwrap_or_else(|| NOTHING_MISSING.to_owned()));
        }
        for unit in job.closure(&units) {
            let can = available.iter().find(|(u, _)| *u == unit);
            if let Some((_, Err(why))) = can {
                return Err(why.clone());
            }
        }
        let asked: Vec<(Unit, ImageService)> =
            units.iter().map(|&unit| (unit, chosen(unit))).collect();
        job.plan(&asked)
    }

    /// The session's job as the protocol tells it; `None` when its model
    /// has none. The first read of a set of layers builds the character to
    /// tell which pictures it can be drawn from.
    pub fn info(&self, session: SessionId) -> Result<Option<CharacterJobInfo>, EditorError> {
        if !self.has(session)? {
            return Ok(None);
        }
        let job = self.open(session)?;
        let available = self.units(&job);
        let default = self.default_service();
        let service = |unit| Self::service_of(&job, unit, None, default);
        let responses = job.responses();
        let run = self.run_info(session);
        let units = Unit::ALL
            .into_iter()
            .map(|unit| {
                let service = service(unit);
                let state = run
                    .as_ref()
                    .and_then(|run| run.units.iter().find(|u| u.unit == unit.into()))
                    .map_or(JobUnitState::Idle, |u| u.state.clone());
                JobUnitInfo {
                    unit: unit.into(),
                    service,
                    included: job.included(unit),
                    unavailable: available
                        .iter()
                        .find(|(u, _)| *u == unit)
                        .and_then(|(_, can)| can.clone().err()),
                    files: job.files_of(unit),
                    state,
                    usd: usd(unit, service),
                    seconds: expected(unit).as_secs(),
                    prompt_edited: job.prompt_edited(unit),
                    prompt: job.prompt(unit).to_owned(),
                    unusable: responses
                        .iter()
                        .rfind(|response| response.unit == unit)
                        .and_then(|response| response.unusable.clone()),
                }
            })
            .collect();
        let whole = match Self::plan_for(&job, &[], service, &available) {
            Ok(plan) => plan_info(&plan),
            Err(why) => JobPlanInfo {
                units: Vec::new(),
                requests: 0,
                usd: 0.0,
                unpriced: 0,
                seconds: 0,
                unavailable: Some(why),
            },
        };
        let mut spent = JobSpentInfo {
            requests: 0,
            usd: 0.0,
            unpriced: 0,
        };
        for response in &responses {
            spent.requests += 1;
            match usd(response.unit, response.service) {
                Some(price) => spent.usd += price,
                None => spent.unpriced += 1,
            }
        }
        let settings = job.rig_settings();
        let tuning = tuning_keys()
            .into_iter()
            .map(|key| JobTuningInfo {
                key: key.key.to_owned(),
                value: settings
                    .tuning
                    .iter()
                    .find(|(k, _)| k == key.key)
                    .map(|(_, value)| *value),
                default: key.default,
                min: (key.range.0 > f64::MIN).then_some(key.range.0),
                max: (key.range.1 < f64::MAX).then_some(key.range.1),
                doc: key.doc.to_owned(),
            })
            .collect();
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Ok(Some(CharacterJobInfo {
            name: job.name().to_owned(),
            revision: job.revision(),
            files: job
                .files()
                .into_iter()
                .map(|file| JobFileInfo {
                    outdated: file.outdated(),
                    key: file.key,
                    state: file_state(file.state),
                    optional: file.optional,
                    current: file.current,
                    versions: file
                        .versions
                        .iter()
                        .map(|version| JobFileVersionInfo {
                            version: version.id,
                            time: millis(version.at),
                            origin: origin(&version.origin),
                            outdated: version.outdated,
                        })
                        .collect(),
                })
                .collect(),
            layer_sets: job
                .layer_sets()
                .into_iter()
                .map(|set| JobLayerSetInfo {
                    set: set.id,
                    time: millis(set.at),
                    origin: origin(&set.origin),
                    outdated: set.outdated,
                    current: set.current,
                    size: [set.size.0, set.size.1].map(count),
                })
                .collect(),
            units,
            whole,
            run,
            rig: JobRigInfo {
                options: settings.options,
                tuning,
                unavailable: job.can_rig().err(),
                rigged: job.rigged().map(millis),
                outdated: job.model_outdated(),
                hand_edited: self.hand_edited(session).unwrap_or(false),
            },
            providers: self.providers(),
            spent,
            budget: self
                .editor
                .with_session(session, |s| crate::brief::budget(&s.files))?,
            set_by: job
                .set_by()
                .iter()
                .map(|(setting, by)| JobSettingBy {
                    setting: setting.clone(),
                    by: by.clone(),
                })
                .collect(),
            responses: responses
                .iter()
                .map(|response| JobResponseInfo {
                    response: response.id,
                    time: millis(response.at),
                    unit: response.unit.into(),
                    service: response.service,
                    model: response.model.clone(),
                    images: count(response.images),
                    unusable: response.unusable.clone(),
                    prompt_edited: response.prompt.is_some(),
                })
                .collect(),
        }))
    }

    #[cfg_attr(
        target_arch = "wasm32",
        expect(clippy::missing_const_for_fn, reason = "reads keys elsewhere")
    )]
    fn providers(&self) -> Vec<JobProviderInfo> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(model) = self.editor.image_model() {
            return [ImageService::Gemini, ImageService::OpenAi]
                .into_iter()
                .filter_map(|service| {
                    let status = model.status_of(service).ok()?;
                    Some(JobProviderInfo {
                        service,
                        model: status.model,
                        key: status.key,
                    })
                })
                .collect();
        }
        Vec::new()
    }
}
