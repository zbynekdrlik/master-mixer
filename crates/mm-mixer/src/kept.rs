//! The files with the settings and with the switch. A thread of its own writes them: a disk
//! may take its time, and neither a fader on its way nor a surface waits for that.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mm_settings::Settings;
use wstack_keep::{For, Keep, replace};

use crate::MixerError;

/// How long it waits for a change when nothing is to be written.
const QUIET: Duration = Duration::from_secs(3600);
/// When a switch that could not be written is tried again.
const AGAIN: Duration = Duration::from_millis(500);
/// How long whoever switches waits for the disk.
const WRITES: Duration = Duration::from_secs(2);

/// Whether the mixer is on, in its file: `true` or `false`.
pub(crate) struct Switch {
    file: PathBuf,
    /// What is not in the file yet.
    wanted: Option<bool>,
    /// Why it is not, or why the file does not read.
    why: Option<String>,
}

impl Switch {
    /// Whether it is on. Without a file it is off, as nobody has switched a new one on. So
    /// is one that has something else in it, and that is told.
    ///
    /// # Errors
    ///
    /// The file may say that it is on, and somebody holds it. This is not off.
    pub fn open(file: PathBuf) -> Result<(Self, bool), MixerError> {
        let (on, why) = match std::fs::read(&file) {
            Ok(text) => match String::from_utf8_lossy(&text).trim().parse() {
                Ok(on) => (on, None),
                Err(_) => (false, Some("it says neither true nor false".to_owned())),
            },
            Err(error) if error.kind() == ErrorKind::NotFound => (false, None),
            Err(error) => return Err(MixerError::File(file, error)),
        };
        let why = why.map(|why| format!("{}: {why}", file.display()));
        if let Some(why) = &why {
            tracing::error!(why, "the switch does not read, so the mixer is off");
        }
        let wanted = None;
        Ok((Self { file, wanted, why }, on))
    }

    /// Why it will be otherwise after a restart.
    pub fn why(&self) -> Option<&str> {
        self.why.as_deref()
    }

    fn write(&mut self) {
        let Some(on) = self.wanted else { return };
        let text = if on { "true" } else { "false" };
        match replace(&self.file, text.as_bytes(), For::Everybody) {
            Ok(()) => (self.wanted, self.why) = (None, None),
            Err(error) => {
                let why = format!("{}: {error}", self.file.display());
                tracing::error!(why, "the switch was not written");
                self.why = Some(why);
            }
        }
    }
}

enum Change {
    Settings(Settings),
    /// It is answered when it was written, or could not be.
    Switch(bool, Option<Sender<()>>),
}

/// What was set last is in the files when this is dropped.
pub(crate) struct Kept {
    /// The thread ends with this.
    changes: Option<Sender<Change>>,
    thread: Option<JoinHandle<()>>,
}

impl Kept {
    /// `tell` is told why something cannot be written, and nothing when all is in the files
    /// again.
    pub fn new(
        keep: Keep,
        switch: Switch,
        tell: impl Fn(Option<String>) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (changes, changed) = mpsc::channel();
        let thread = std::thread::Builder::new().name("settings".into());
        Ok(Self {
            changes: Some(changes),
            thread: Some(thread.spawn(move || write(keep, switch, &changed, tell))?),
        })
    }

    pub fn changed(&self, settings: &Settings) {
        self.say(Change::Settings(settings.clone()));
    }

    /// Waits until it was written, or could not be. When the disk takes too long it is no,
    /// and the last word of this is to be told by [`Self::tell_later`].
    pub fn switch(&self, on: bool) -> bool {
        let (done, is_done) = mpsc::channel();
        self.say(Change::Switch(on, Some(done)));
        is_done.recv_timeout(WRITES) != Err(RecvTimeoutError::Timeout)
    }

    /// Tells once more how it stands with the files, as soon as the disk goes on.
    pub fn tell_later(&self, on: bool) {
        self.say(Change::Switch(on, None));
    }

    fn say(&self, change: Change) {
        if let Some(changes) = &self.changes {
            // The thread is there as long as this.
            let _ = changes.send(change);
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

fn write(
    mut keep: Keep,
    mut switch: Switch,
    changed: &Receiver<Change>,
    tell: impl Fn(Option<String>),
) {
    let mut last = None;
    let mut unsaved = None;
    loop {
        let now = Instant::now();
        let wait = (keep.due()).map_or(QUIET, |due| due.saturating_duration_since(now));
        let wait = switch.wanted.map_or(wait, |_| wait.min(AGAIN));
        let (mut is_end, mut switched) = (false, None);
        match changed.recv_timeout(wait) {
            Ok(Change::Settings(settings)) => {
                keep.changed(Instant::now());
                last = Some(settings);
                continue;
            }
            Ok(Change::Switch(on, done)) => (switch.wanted, switched) = (Some(on), done),
            Err(ended) => is_end = ended == RecvTimeoutError::Disconnected,
        }
        switch.write();
        if let Some(last) = &last
            && (is_end || keep.is_due(Instant::now()))
        {
            let written = keep.write(last, Instant::now());
            unsaved = (written.err()).map(|error| format!("the settings: {error}"));
            if let Some(why) = &unsaved {
                tracing::error!(why, "they were not written");
            }
        }
        let why: Vec<&str> = unsaved.as_deref().into_iter().chain(switch.why()).collect();
        tell((!why.is_empty()).then(|| why.join("; ")));
        // Whoever waits for it asks then how it stands.
        drop(switched);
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
        let (switch, on) = Switch::open(folder.path().join("on.json")).unwrap();
        assert!(!on && switch.why().is_none());
        let kept = Kept::new(keep, switch, |_| {}).unwrap();
        let settings = Settings::default();
        kept.changed(&settings);
        // It does not wait, and brings nothing else to the disk.
        kept.switch(true);
        assert!(Switch::open(folder.path().join("on.json")).unwrap().1);
        assert!(!file.exists());
        drop(kept);
        let written = std::fs::read(file).unwrap();
        let written: Settings = serde_json::from_slice(&written).unwrap();
        assert_eq!(written, settings);
    }

    #[test]
    fn what_has_something_else_in_it_is_off_and_told() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("on.json");
        // The second is what `'true' > on.json` makes in Windows PowerShell 5.1.
        let utf16: Vec<u8> = "\u{feff}true\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        for (text, reads) in [(&b"true\r\n"[..], true), (&utf16, false), (b"", false)] {
            std::fs::write(&file, text).unwrap();
            let (switch, on) = Switch::open(file.clone()).unwrap();
            assert_eq!((on, switch.why().is_none()), (reads, reads), "{text:?}");
        }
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
        let (switch, _) = Switch::open(folder.join("on.json")).unwrap();
        let kept = Kept::new(keep, switch, move |why| drop(tell.send(why))).unwrap();
        let next = || told.recv_timeout(Duration::from_secs(10)).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        kept.changed(&Settings::default());
        assert!(next().is_some());
        std::fs::create_dir(&folder).unwrap();
        // It is tried again by itself, and some tries may have been on their way.
        assert!((0..1000).any(|_| next().is_none()));
        // Once more, for whoever did not wait for it.
        kept.tell_later(true);
        assert!(next().is_none());
        assert!(Switch::open(folder.join("on.json")).unwrap().1);
        drop(kept);
        assert!(folder.join("settings.json").exists());
    }
}
