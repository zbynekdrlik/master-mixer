//! The file with the settings. A thread of its own writes it: a disk may take its time,
//! and neither a fader on its way nor a surface waits for that.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mm_settings::Settings;
use wstack_keep::Keep;

/// How long it waits for a change when nothing is to be written.
const QUIET: Duration = Duration::from_secs(3600);

/// The last settings are in the file when this is dropped.
pub(crate) struct Kept {
    /// The thread ends with this.
    changes: Option<Sender<Settings>>,
    thread: Option<JoinHandle<()>>,
}

impl Kept {
    pub fn new(keep: Keep) -> std::io::Result<Self> {
        let (changes, changed) = mpsc::channel();
        let thread = std::thread::Builder::new().name("settings".into());
        Ok(Self {
            changes: Some(changes),
            thread: Some(thread.spawn(move || write(keep, &changed))?),
        })
    }

    pub fn changed(&self, settings: &Settings) {
        if let Some(changes) = &self.changes {
            // The thread is there as long as this.
            let _ = changes.send(settings.clone());
        }
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.changes = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn write(mut keep: Keep, changed: &Receiver<Settings>) {
    let mut last = None;
    loop {
        let now = Instant::now();
        let wait = (keep.due()).map_or(QUIET, |due| due.saturating_duration_since(now));
        let is_end = match changed.recv_timeout(wait) {
            Ok(settings) => {
                keep.changed(Instant::now());
                last = Some(settings);
                continue;
            }
            Err(ended) => ended == RecvTimeoutError::Disconnected,
        };
        if let Some(Err(error)) = (last.as_ref()).map(|last| keep.write(last, Instant::now())) {
            tracing::error!(%error, "the settings were not written");
        }
        if is_end {
            return;
        }
    }
}
