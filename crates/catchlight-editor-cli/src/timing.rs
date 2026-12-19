//! Long commands say how long the last one took on this model before they
//! start, then a line for each stage the editor begins while they run.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use catchlight_editor_protocol::{Command, Reply, Request, ResponseBody, SessionId};
use serde_json::Map;

use crate::cli::Cli;
use crate::transport;

const POLL: Duration = Duration::from_millis(250);

fn path() -> Option<PathBuf> {
    Some(crate::current::state_path().parent()?.join("timings.json"))
}

/// Seconds, by model and task.
type Kept = BTreeMap<String, f32>;

fn read() -> Kept {
    path()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// A failure to keep it only leaves the next run without a figure.
fn keep(key: &str, seconds: f32) {
    let mut kept = read();
    kept.insert(key.to_owned(), seconds);
    if let (Some(path), Ok(bytes)) = (path(), serde_json::to_vec(&kept)) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, bytes);
    }
}

/// The model a session holds, by the file it is kept in, else its title.
fn model_of(stream: &mut transport::Transport, session: SessionId) -> Option<String> {
    let reply = stream
        .call(Request::new(1, Command::SessionList), Map::new())
        .ok()?;
    let Reply::Ok {
        body: ResponseBody::Sessions { sessions, .. },
        ..
    } = reply
    else {
        return None;
    };
    let found = sessions.into_iter().find(|s| s.session == session)?;
    Some(found.file.unwrap_or(found.title))
}

/// The line said before `task` starts.
pub fn last_line(task: &str, last: Option<f32>) -> String {
    match last {
        Some(seconds) => format!("the last {task} on this model took {seconds:.0} s"),
        None => format!("no {task} on this model has been timed yet"),
    }
}

/// Said on stderr under `--json`, which keeps stdout for the reply.
fn say(json: bool, line: &str) {
    if json {
        eprintln!("{line}");
    } else {
        println!("{line}");
        let _ = std::io::stdout().flush();
    }
}

pub struct Timed {
    key: Option<String>,
    session: SessionId,
    task: &'static str,
    json: bool,
    start: Instant,
    stop: Arc<AtomicBool>,
    /// The stages said so far.
    told: Arc<AtomicUsize>,
    poller: Option<JoinHandle<()>>,
}

/// The task the editor runs, or ran last, on `session`.
fn progress(
    link: &mut transport::Transport,
    session: SessionId,
) -> Option<catchlight_editor_protocol::TaskProgress> {
    let asked = Request::new(1, Command::ProgressGet { session });
    match link.call(asked, Map::new()) {
        Ok(Reply::Ok {
            body: ResponseBody::Progress { task },
            ..
        }) => task,
        _ => None,
    }
}

/// Says each stage of `running` past the `told` first.
fn tell(
    json: bool,
    start: Instant,
    running: &catchlight_editor_protocol::TaskProgress,
    told: &AtomicUsize,
) {
    let from = told.load(Ordering::Relaxed);
    for stage in running.stages.iter().skip(from) {
        let at = start.elapsed().as_secs_f32();
        say(json, &format!("  {at:5.1} s  {}", stage.stage));
    }
    told.fetch_max(running.stages.len(), Ordering::Relaxed);
}

/// Says how long the last `task` took on the session's model, and follows
/// its stages from another connection until [`Timed::end`].
pub fn begin(
    cli: &Cli,
    stream: &mut transport::Transport,
    session: SessionId,
    task: &'static str,
) -> Timed {
    let key = model_of(stream, session).map(|model| format!("{task}\u{0}{model}"));
    let last = key.as_ref().and_then(|key| read().get(key).copied());
    say(cli.json, &last_line(task, last));
    let stop = Arc::new(AtomicBool::new(false));
    let target = transport::Target {
        server: cli.server.clone(),
        token: cli.token.clone(),
        socket: cli.socket.clone(),
    };
    let (json, halt) = (cli.json, Arc::clone(&stop));
    let told = Arc::new(AtomicUsize::new(0));
    let telling = Arc::clone(&told);
    let start = Instant::now();
    let poller = std::thread::spawn(move || {
        let Ok((mut link, _)) = transport::resolve(&target) else {
            return;
        };
        while !halt.load(Ordering::Relaxed) {
            std::thread::sleep(POLL);
            // One that has ended is an earlier run's until this one's ends.
            if let Some(running) = progress(&mut link, session)
                && running.task == task
                && !running.done
                && !halt.load(Ordering::Relaxed)
            {
                tell(json, start, &running, &telling);
            }
        }
    });
    Timed {
        key,
        session,
        task,
        json: cli.json,
        start,
        stop,
        told,
        poller: Some(poller),
    }
}

impl Timed {
    /// Stops following and says the stages begun since the last look; when
    /// the command did its work, keeps how long it took and says so.
    pub fn end(mut self, stream: &mut transport::Transport, done: bool) -> Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(poller) = self.poller.take() {
            let _ = poller.join();
        }
        if let Some(ran) = progress(stream, self.session).filter(|t| t.task == self.task) {
            tell(self.json, self.start, &ran, &self.told);
        }
        let seconds = self.start.elapsed().as_secs_f32();
        if done {
            if let Some(key) = &self.key {
                keep(key, seconds);
            }
            say(self.json, &format!("took {seconds:.1} s"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_line_says_the_last_time_or_that_there_is_none() {
        assert_eq!(
            last_line("rig", Some(24.6)),
            "the last rig on this model took 25 s"
        );
        assert_eq!(
            last_line("check all", None),
            "no check all on this model has been timed yet"
        );
    }
}
