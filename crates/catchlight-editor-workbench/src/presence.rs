//! Publishing this client's selection and pose as the session's presence,
//! and showing what the agents attending the session publish.

use std::time::{Duration, Instant};

use catchlight_editor_protocol::{ParamPose, Presence, ReviewIdentity};

use crate::Replica;

/// A pose goes out at most once per interval, as the web editor's does; a
/// selection goes out at once.
pub const POSE_INTERVAL: Duration = Duration::from_millis(150);

#[derive(Debug, Default)]
pub struct Outgoing {
    due: Option<Instant>,
    /// What was last sent or adopted, as JSON, so an unchanged record is not
    /// sent again.
    sent: Option<String>,
}

impl Outgoing {
    pub fn pose_changed(&mut self, now: Instant) {
        if self.due.is_none() {
            self.due = Some(now + POSE_INTERVAL);
        }
    }

    pub const fn selection_changed(&mut self, now: Instant) {
        self.due = Some(now);
    }

    pub const fn due(&self) -> Option<Instant> {
        self.due
    }

    pub fn take_due(&mut self, now: Instant) -> bool {
        let due = self.due.is_some_and(|due| due <= now);
        if due {
            self.due = None;
        }
        due
    }

    /// Whether `presence` differs from what was last sent, noting it as sent.
    pub fn changed(&mut self, presence: &Presence) -> bool {
        let key = serde_json::to_string(presence).ok();
        if key.is_some() && key == self.sent {
            return false;
        }
        self.sent = key;
        true
    }
}

/// What each agent attending a session last published, and the one whose
/// pose and camera this client shows, if any.
#[derive(Debug, Default)]
pub struct Attending {
    /// One per agent, in the order they were first heard.
    latest: Vec<Presence>,
    following: Option<String>,
}

impl Attending {
    /// Notes an agent's presence; a person's is no agent's. Whether this
    /// client follows that agent.
    fn heard(&mut self, presence: &Presence) -> bool {
        let Some(agent) = &presence.agent else {
            return false;
        };
        match self.latest.iter_mut().find(|p| same(p, &agent.id)) {
            Some(held) => *held = presence.clone(),
            None => self.latest.push(presence.clone()),
        }
        self.following.as_deref() == Some(agent.id.as_str())
    }

    fn of(&self, agent: &str) -> Option<&Presence> {
        self.latest.iter().find(|p| same(p, agent))
    }
}

fn same(presence: &Presence, agent: &str) -> bool {
    presence.agent.as_ref().is_some_and(|a| a.id == agent)
}

impl Replica {
    /// The agents that have published a presence on this session, each with
    /// what it last showed.
    pub fn agents(&self) -> impl Iterator<Item = (&ReviewIdentity, &Presence)> {
        self.attending
            .latest
            .iter()
            .filter_map(|p| p.agent.as_ref().map(|agent| (agent, p)))
    }

    /// The agent whose pose and camera the view shows, as each presence it
    /// publishes arrives. Off until the person turns it on.
    #[must_use]
    pub fn following(&self) -> Option<&ReviewIdentity> {
        let id = self.attending.following.as_deref()?;
        self.attending.of(id)?.agent.as_ref()
    }

    /// Follows the agent of `id` from what it last published, or with
    /// `None` stops. `false`, nothing changed, for an agent never heard.
    pub fn follow_agent(&mut self, id: Option<&str>) -> bool {
        let Some(id) = id else {
            self.unfollow();
            return true;
        };
        let Some(presence) = self.attending.of(id).cloned() else {
            return false;
        };
        self.attending.following = Some(id.to_owned());
        self.show(&presence);
        true
    }

    /// The person moved the pose or the camera themselves.
    pub(crate) fn unfollow(&mut self) {
        if self.attending.following.take().is_some() {
            self.changed();
        }
    }

    pub(crate) fn hear_presence(&mut self, presence: &Presence) {
        if self.attending.heard(presence) {
            self.show(presence);
        } else if presence.agent.is_some() {
            self.changed();
        }
    }

    /// Takes up a followed agent's pose, every param it leaves out at its
    /// default, and its camera unless mesh mode holds the camera. Not
    /// published back.
    fn show(&mut self, presence: &Presence) {
        self.drop_nudge();
        let camera = presence.camera.filter(|_| self.mesh().is_none());
        self.with_scene(|scene| {
            let view = scene.view_mut();
            for param in view.params() {
                let value = presence
                    .pose
                    .iter()
                    .find(|ParamPose { param: id, .. }| *id == param.id)
                    .map_or(param.default, |p| p.value);
                view.set_param(&param.id, value);
            }
            if let Some(camera) = camera {
                scene.set_camera(camera);
            }
        });
        self.recheck_recording();
    }
}
