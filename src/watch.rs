//! Watching the files a deck uses, for `--watch`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use notify::event::ModifyKind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

/// How long the files must be quiet after a change before the deck reloads.
/// A save can be a short burst of events (write, rename).
const SAVE_SETTLE: Duration = Duration::from_millis(15);

/// The longest a steady stream of changes can hold back a reload.
const SAVE_SETTLE_MAX: Duration = Duration::from_millis(200);

/// Watches the files a deck uses on a background thread and wakes the UI
/// when one changes.
///
/// It watches the files' folders rather than the files, so a save that
/// replaces a file (write a temporary file, rename it over) is seen too.
/// Events that arrive while the deck compiles stay queued, so none are lost.
pub struct Watcher {
    notify: RecommendedWatcher,
    dirs: HashSet<PathBuf>,
    tx: Sender<WatchMsg>,
    changed: Receiver<()>,
}

enum WatchMsg {
    Files(Vec<PathBuf>),
    Event(notify::Result<notify::Event>),
}

impl Watcher {
    /// Calls `wake` on the watcher's thread after each change.
    pub fn start(wake: impl Fn() + Send + 'static, deps: Vec<PathBuf>) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (changed_tx, changed) = mpsc::channel();
        let events = tx.clone();
        let notify = notify::recommended_watcher(move |event| {
            let _ = events.send(WatchMsg::Event(event));
        })?;
        thread::spawn(move || {
            let mut files = HashSet::new();
            // When the first change not yet reported came in.
            let mut first: Option<Instant> = None;
            loop {
                let wait = first.map_or(Duration::MAX, |first| {
                    SAVE_SETTLE.min(SAVE_SETTLE_MAX.saturating_sub(first.elapsed()))
                });
                match rx.recv_timeout(wait) {
                    Ok(WatchMsg::Files(list)) => files = list.into_iter().collect(),
                    Ok(WatchMsg::Event(Ok(event))) => {
                        if is_change(event.kind) && event.paths.iter().any(|p| files.contains(p)) {
                            first.get_or_insert_with(Instant::now);
                        }
                    }
                    Ok(WatchMsg::Event(Err(e))) => eprintln!("polyclops: watching: {e}"),
                    Err(RecvTimeoutError::Timeout) => {
                        first = None;
                        if changed_tx.send(()).is_err() {
                            return;
                        }
                        wake();
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        let mut watcher = Self {
            notify,
            dirs: HashSet::new(),
            tx,
            changed,
        };
        watcher.watch(deps);
        Ok(watcher)
    }

    /// Watches exactly these files from now on.
    pub fn watch(&mut self, deps: Vec<PathBuf>) {
        let dirs: HashSet<PathBuf> = deps
            .iter()
            .filter_map(|path| path.parent())
            .map(Path::to_path_buf)
            .collect();
        for dir in self.dirs.difference(&dirs) {
            let _ = self.notify.unwatch(dir);
        }
        for dir in dirs.difference(&self.dirs) {
            if let Err(e) = self.notify.watch(dir, RecursiveMode::NonRecursive) {
                eprintln!("polyclops: cannot watch {}: {e}", dir.display());
            }
        }
        self.dirs = dirs;
        // Fails only if the thread has stopped.
        let _ = self.tx.send(WatchMsg::Files(deps));
    }

    /// True if a file changed since the last call.
    pub fn changed(&self) -> bool {
        self.changed.try_iter().count() > 0
    }
}

/// Whether an event can change what a compile reads. Like `typst watch`, this
/// ignores reads and metadata-only changes such as `touch`.
const fn is_change(kind: EventKind) -> bool {
    !matches!(
        kind,
        EventKind::Access(_)
            | EventKind::Other
            | EventKind::Modify(ModifyKind::Metadata(_) | ModifyKind::Other)
    )
}
