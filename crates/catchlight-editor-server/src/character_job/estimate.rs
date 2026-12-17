//! What a unit roughly costs and how long it takes.

use std::time::Duration;

use catchlight_editor_protocol::ImageService;

use super::{Cost, RunPlan, Unit};

/// Rough prices of Gemini's requests in US dollars, measured in December
/// 2026: one of the split's two requests, and one picture.
pub const SPLIT_REQUEST_PRICE: f64 = 0.48;
pub const PICTURE_PRICE: f64 = 0.08;

/// One request of `unit` to `service`, where its price is known: only
/// Gemini's is.
#[must_use]
pub const fn usd(unit: Unit, service: ImageService) -> Option<f64> {
    match (service, unit.picture()) {
        (ImageService::Gemini, None) => Some(SPLIT_REQUEST_PRICE),
        (ImageService::Gemini, Some(_)) => Some(PICTURE_PRICE),
        (ImageService::OpenAi, _) => None,
    }
}

/// How long the unit usually takes. Pictures are drawn in parallel.
#[must_use]
pub const fn expected(unit: Unit) -> Duration {
    Duration::from_secs(match unit {
        Unit::Body => 135,
        Unit::Face => 70,
        Unit::MouthSheet | Unit::ClosedEyes | Unit::HeadGraph => 45,
    })
}

/// Where a unit of a run is, for the time left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Waiting,
    /// Running for this long.
    Running(Duration),
    Ended,
}

/// Seconds left, pictures counted once as they run together; never less
/// than the slowest unfinished request usually takes, which a request
/// running late still may.
#[must_use]
pub fn seconds_left(units: impl IntoIterator<Item = (Unit, Progress)>) -> u64 {
    let mut remaining = 0;
    let mut pictures = 0;
    let mut slowest = 0;
    for (unit, progress) in units {
        let expected = expected(unit);
        let left = match progress {
            Progress::Waiting => expected.as_secs(),
            Progress::Running(running) => expected.saturating_sub(running).as_secs(),
            Progress::Ended => 0,
        };
        if progress != Progress::Ended {
            slowest = slowest.max(expected.as_secs());
        }
        if unit.picture().is_some() {
            pictures = pictures.max(left);
        } else {
            remaining += left;
        }
    }
    (remaining + pictures).max(slowest)
}

impl RunPlan {
    /// The rough price in US dollars of the paid requests whose price is
    /// known, and how many are not.
    #[must_use]
    pub fn usd(&self) -> (f64, usize) {
        let paid = self.units.iter().filter(|p| p.cost == Cost::Paid);
        paid.fold((0.0, 0), |(total, unpriced), planned| {
            match usd(planned.unit, planned.service) {
                Some(price) => (total + price, unpriced),
                None => (total, unpriced + 1),
            }
        })
    }

    /// About how long it takes: the split's paid requests one after the
    /// other, then the pictures together.
    #[must_use]
    pub fn seconds(&self) -> u64 {
        let split: u64 = self
            .units
            .iter()
            .filter(|p| p.unit.picture().is_none() && p.cost == Cost::Paid)
            .map(|p| expected(p.unit).as_secs())
            .sum();
        let pictures = self.units.iter().any(|p| p.unit.picture().is_some());
        split
            + if pictures {
                expected(Unit::MouthSheet).as_secs()
            } else {
                0
            }
    }
}
