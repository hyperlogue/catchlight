//! Playing runs for the checks: every run at once, each on a thread of its
//! own, while a shared pool looks for seams in the frames picked.

use std::sync::{Mutex, mpsc};

use catchlight_core::Puppet;
use catchlight_player::PartPoints;

use super::seams::{Looking, Seen};
use super::{Played, Subject, lock, motion};

/// One run to play.
pub struct Run<'r> {
    pub played: &'r mut Played,
    /// Look for seams in the frames [`Looking::picking`] picks.
    pub look: bool,
    /// Follow every frame's points, for motion.
    pub follow: bool,
}

/// What one run showed.
pub struct Shown {
    /// The frames looked at for seams, in order.
    pub seen: Seen,
    /// Each frame's points, where followed.
    pub followed: Vec<Vec<PartPoints>>,
}

/// Plays `runs`, in the order given back; no run looks for seams without
/// `looking`.
pub fn play(subject: &Subject, looking: Option<&Looking<'_>>, runs: Vec<Run<'_>>) -> Vec<Shown> {
    let threads = match looking {
        // Leave room for the editor and the threads playing the clips.
        Some(_) => std::thread::available_parallelism()
            .map_or(1, |cores| cores.get() / 2)
            .clamp(1, 16),
        None => 0,
    };
    let (send, receive) = mpsc::sync_channel::<(usize, u32, Puppet)>(threads);
    let receive = Mutex::new(receive);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let next = lock(&receive).recv();
                        let Ok((run, frame, puppet)) = next else {
                            break;
                        };
                        if let Some(looking) = looking {
                            done.push((run, frame, looking.found(&puppet)));
                        }
                    }
                    done
                })
            })
            .collect();
        let players: Vec<_> = runs
            .into_iter()
            .enumerate()
            .map(|(at, run)| {
                let send = send.clone();
                scope.spawn(move || player(subject, looking, at, run, &send))
            })
            .collect();
        drop(send);
        let mut shown: Vec<Shown> = players
            .into_iter()
            .map(|player| Shown {
                seen: Vec::new(),
                followed: player
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            })
            .collect();
        for worker in workers {
            let done = worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            for (run, frame, found) in done {
                shown[run].seen.push((frame, found));
            }
        }
        for run in &mut shown {
            run.seen.sort_unstable_by_key(|(frame, _)| *frame);
        }
        shown
    })
}

/// Plays run `at`, sending the frames to look at; every frame's points
/// where followed.
fn player(
    subject: &Subject,
    looking: Option<&Looking<'_>>,
    at: usize,
    run: Run<'_>,
    send: &mpsc::SyncSender<(usize, u32, Puppet)>,
) -> Vec<Vec<PartPoints>> {
    let model = &subject.model;
    let looking = looking.filter(|_| run.look);
    let mut followed = Vec::new();
    match run.played {
        Played::Poses(poses) => {
            if looking.is_none() {
                return followed;
            }
            let base = Puppet::new(model);
            for (frame, pose) in poses.iter().enumerate() {
                let mut puppet = base.clone();
                pose.pose(model, &mut puppet);
                if send.send((at, frame as u32, puppet)).is_err() {
                    break;
                }
            }
        }
        Played::Clip { seek, held, .. } => {
            let length = seek.clip().length;
            let mut picking = looking.map(|looking| looking.picking(seek.clip(), length - *held));
            for frame in 0..length {
                let puppet = seek.seek(model, frame);
                let candidate = picking
                    .as_ref()
                    .is_some_and(|picking| picking.candidate(frame));
                let points = (run.follow || candidate).then(|| motion::points(subject, puppet));
                let take = candidate
                    && picking
                        .as_mut()
                        .zip(points.as_ref())
                        .is_some_and(|(picking, points)| picking.take(frame, points));
                if take && send.send((at, frame, puppet.clone())).is_err() {
                    break;
                }
                if run.follow {
                    followed.extend(points);
                }
            }
        }
    }
    followed
}
