//! The one shutdown signal of the bot's own tasks. A task that can outlive its caller (a loop for
//! the life of the process, a job, a sweep) is started with [`spawn`], or with [`spawn_loop`] when
//! it takes work and sends it on (logs, feed events, reposts): such a loop must finish the round it
//! started. Short work that must end is handed to `events::spawn_waited`.
//! At shutdown `main` calls [`end_all`] before the last log flush and the pool close:
//! - the loops of [`spawn_loop`] stop at their next wait ([`Pause::wait`]), within [`GRACE`];
//! - then every task still running ends at its next await, as after a crash: jobs were given back.
//!
//! Without it, the loops went on after the pool closed and each one logged a warning a second
//! ("a connection on a closed pool"), about 50 in 8 seconds.

use std::future::Future;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::watch;

/// How long the loops of [`spawn_loop`] get to end their round. Docker stops the bot 10 s after
/// the signal; the job give-back comes first and the held logs after.
const GRACE: Duration = Duration::from_secs(4);

/// The stop signals and the count of the tasks that still run under them.
pub struct Stop {
    /// Loops stop at their next wait.
    soft: watch::Sender<bool>,
    /// Every task ends at its next await.
    hard: watch::Sender<bool>,
    /// One receiver per running loop of `spawn_loop` / per running task: the counts.
    loops: watch::Sender<()>,
    tasks: watch::Sender<()>,
}

impl Default for Stop {
    fn default() -> Self {
        Self {
            soft: watch::channel(false).0,
            hard: watch::channel(false).0,
            loops: watch::channel(()).0,
            tasks: watch::channel(()).0,
        }
    }
}

/// A loop's view of the soft stop.
pub struct Pause(watch::Receiver<bool>);

impl Pause {
    /// Waits for `f` (a tick, a sleep, a signal), or returns `None` when the stop comes first:
    /// the loop then ends.
    pub async fn wait<T>(&mut self, f: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            biased;
            _ = self.0.wait_for(|s| *s) => None,
            v = f => Some(v),
        }
    }

    /// The stop has come: a loop that goes on without a wait ends here.
    pub fn stopped(&self) -> bool {
        *self.0.borrow()
    }
}

impl Stop {
    fn run<F>(&self, f: F, as_loop: bool) -> tokio::task::JoinHandle<()>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let mut hard = self.hard.subscribe();
        let task = self.tasks.subscribe();
        let a_loop = as_loop.then(|| self.loops.subscribe());
        tokio::spawn(async move {
            let _counted = (task, a_loop);
            tokio::select! {
                biased;
                _ = hard.wait_for(|s| *s) => {}
                _ = f => {}
            }
        })
    }

    /// Runs `f` until it ends or the hard stop comes. A task started after it does not run.
    pub fn spawn<F>(&self, f: F) -> tokio::task::JoinHandle<()>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.run(f, false)
    }

    /// Runs the loop `make(pause)`, which ends at its next [`Pause::wait`] after the soft stop.
    pub fn spawn_loop<F, Fut>(&self, make: F) -> tokio::task::JoinHandle<()>
    where
        F: FnOnce(Pause) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.run(make(Pause(self.soft.subscribe())), true)
    }

    /// The soft stop, up to `grace` for the loops, then the hard stop. Returns how many tasks
    /// still run after a short last wait.
    pub async fn end_all(&self, grace: Duration) -> usize {
        self.soft.send_replace(true);
        let _ = tokio::time::timeout(grace, self.loops.closed()).await;
        self.hard.send_replace(true);
        let _ = tokio::time::timeout(Duration::from_millis(500), self.tasks.closed()).await;
        self.tasks.receiver_count()
    }
}

static STOP: LazyLock<Stop> = LazyLock::new(Stop::default);

/// Starts a task under the stop (see the module text).
pub fn spawn<F>(f: F) -> tokio::task::JoinHandle<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    STOP.spawn(f)
}

/// Starts a loop that finishes its round at the stop (see the module text).
pub fn spawn_loop<F, Fut>(make: F) -> tokio::task::JoinHandle<()>
where
    F: FnOnce(Pause) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    STOP.spawn_loop(make)
}

/// At shutdown, before the last log flush and the pool close: ends every task of [`spawn`] and
/// [`spawn_loop`].
pub async fn end_all() {
    let left = STOP.end_all(GRACE).await;
    if left > 0 {
        tracing::warn!(left, "tasks still ran at shutdown");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// No bot code starts a task with a plain `tokio::spawn`: nobody would wait for it, and the
    /// pool would close under it. Use `stop::spawn`, or `events::spawn_waited` for work that must
    /// end.
    #[test]
    fn tasks_start_under_the_stop() {
        // The two that count their tasks, and each event's own task (`events::handle` counts it).
        const WANTED: [(&str, &str); 2] = [
            ("events.rs", "tokio::spawn(async move {"),
            ("main.rs", "tokio::spawn(events::handle("),
        ];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut dirs = vec![src.clone()];
        let mut found = vec![];
        while let Some(dir) = dirs.pop() {
            for e in std::fs::read_dir(dir).unwrap() {
                let path = e.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let name = path
                    .strip_prefix(&src)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned();
                let test_file = ["tests.rs", "test_support.rs"]
                    .iter()
                    .any(|t| name.ends_with(t));
                if name == "stop.rs" || test_file || !name.ends_with(".rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                // The test module at the end of a file is left out.
                let code = text
                    .match_indices("\n#[cfg(test)]\nmod ")
                    .find(|(i, _)| {
                        let item = text[*i..].lines().nth(2).unwrap_or_default();
                        item.ends_with('{')
                    })
                    .map_or(text.as_str(), |(i, _)| &text[..i]);
                for (i, l) in code.lines().enumerate() {
                    let l = l.trim_start();
                    let wanted = WANTED.iter().any(|w| w.0 == name && l.starts_with(w.1));
                    if l.contains("tokio::spawn(") && !l.starts_with("//") && !wanted {
                        found.push(format!("{name}:{}", i + 1));
                    }
                }
            }
        }
        assert!(found.is_empty(), "plain tokio::spawn at {found:?}");
    }

    #[tokio::test]
    async fn every_task_ends_and_a_loop_finishes_its_round() {
        let stop = Stop::default();
        let (runs, rounds) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        for _ in 0..3 {
            let runs = runs.clone();
            stop.spawn(async move {
                loop {
                    runs.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            });
        }
        // A loop whose round (taken work, then a slow send) is under way at the stop.
        let r = rounds.clone();
        let started = Arc::new(tokio::sync::Notify::new());
        let s = started.clone();
        stop.spawn_loop(|mut pause| async move {
            while pause
                .wait(tokio::time::sleep(Duration::from_millis(5)))
                .await
                .is_some()
            {
                s.notify_one();
                tokio::time::sleep(Duration::from_millis(40)).await;
                r.fetch_add(1, Ordering::SeqCst);
            }
        });
        // A task that ends by itself counts as ended.
        stop.spawn(async {});
        started.notified().await;
        let before = rounds.load(Ordering::SeqCst);
        assert_eq!(stop.end_all(Duration::from_secs(2)).await, 0);
        assert_eq!(
            rounds.load(Ordering::SeqCst),
            before + 1,
            "the round under way was not finished"
        );
        let after = runs.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(
            runs.load(Ordering::SeqCst),
            after,
            "a task ran after the stop"
        );
        // Started after the stop: never runs.
        let late = runs.clone();
        stop.spawn(async move {
            late.fetch_add(100, Ordering::SeqCst);
        })
        .await
        .unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), after);
    }
}
