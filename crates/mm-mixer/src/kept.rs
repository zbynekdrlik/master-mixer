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
    /// `tell` is told why the settings cannot be written, and nothing when they are in
    /// the file again.
    pub fn new(
        keep: Keep,
        tell: impl Fn(Option<String>) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (changes, changed) = mpsc::channel();
        let thread = std::thread::Builder::new().name("settings".into());
        Ok(Self {
            changes: Some(changes),
            thread: Some(thread.spawn(move || write(keep, &changed, tell))?),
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

fn write(mut keep: Keep, changed: &Receiver<Settings>, tell: impl Fn(Option<String>)) {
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
        if let Some(last) = &last {
            let written = keep.write(last, Instant::now());
            if let Err(error) = &written {
                tracing::error!(%error, "the settings were not written");
            }
            tell(written.err().map(|error| error.to_string()));
        }
        if is_end {
            return;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use wstack_keep::Pace;

    use super::*;

    #[test]
    fn the_last_settings_are_in_the_file_at_the_end() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.json");
        let pace = Pace {
            rest: QUIET,
            most: QUIET,
        };
        let (keep, _) = Keep::open::<Settings>(file.clone(), pace).unwrap();
        let kept = Kept::new(keep, |_| {}).unwrap();
        let settings = Settings::default();
        kept.changed(&settings);
        drop(kept);
        let written = std::fs::read(file).unwrap();
        let written: Settings = serde_json::from_slice(&written).unwrap();
        assert_eq!(written, settings);
    }

    #[test]
    fn it_is_told_as_long_as_they_cannot_be_written() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("data");
        std::fs::create_dir(&folder).unwrap();
        let pace = Pace {
            rest: Duration::from_millis(10),
            most: QUIET,
        };
        let (keep, _) = Keep::open::<Settings>(folder.join("settings.json"), pace).unwrap();
        let (tell, told) = mpsc::channel();
        let kept = Kept::new(keep, move |why| drop(tell.send(why))).unwrap();
        let next = || told.recv_timeout(Duration::from_secs(10)).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        kept.changed(&Settings::default());
        assert!(next().is_some());
        std::fs::create_dir(&folder).unwrap();
        // It is tried again by itself, and some tries may have been on their way.
        assert!((0..1000).any(|_| next().is_none()));
        drop(kept);
        assert!(folder.join("settings.json").exists());
    }
}
