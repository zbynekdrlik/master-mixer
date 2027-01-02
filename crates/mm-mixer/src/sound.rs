//! The child with the sound.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use mm_sound::ToSound;

use crate::server::Event;
use crate::{Setup, system};

/// The first argument of this program when it is the sound.
pub const ROLE: &str = "sound";

/// How long it may take to end by itself. A driver that is not closed properly may
/// not open again.
pub(crate) const ENDS: Duration = if cfg!(test) {
    // Those of the tests have no driver, and some of them never end by themselves.
    Duration::from_secs(1)
} else {
    Duration::from_secs(3)
};
const LOOKS: u32 = 300;
/// A driver holds it, and with it the card.
pub(crate) const STAYS: &str = "the sound was killed and is still there";

pub(crate) struct Sound {
    child: Child,
    /// Its input ends with this.
    words: Option<Sender<ToSound>>,
    /// What ends it at once, unless a driver holds it.
    pub kills: fn(&mut Child) -> std::io::Result<()>,
}

impl Sound {
    /// Starts it. What it says comes out of `events` under this number.
    pub fn start(setup: &Setup, number: u64, events: Sender<Event>) -> std::io::Result<Self> {
        let mut command = Command::new(&setup.program);
        command.arg(ROLE);
        if let Some(log) = &setup.log {
            command.arg("--log").arg(log);
        }
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        system::alone(&mut command);
        let mut child = command.spawn()?;
        let (words, said) = mpsc::channel();
        if let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) {
            // Threads of their own, as one that hangs takes nothing.
            std::thread::spawn(move || write(to, &said));
            std::thread::spawn(move || {
                for line in BufReader::new(from).split(b'\n').map_while(Result::ok) {
                    match serde_json::from_slice(&line) {
                        Ok(word) => drop(events.send(Event::Said(number, word))),
                        // A driver may print too, and in letters of its own.
                        Err(_) => {
                            let line = String::from_utf8_lossy(&line);
                            tracing::warn!(%line, "the sound said something else");
                        }
                    }
                }
                drop(events.send(Event::Ended(number)));
            });
        }
        Ok(Self {
            child,
            words: Some(words),
            kills: Child::kill,
        })
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn say(&self, word: ToSound) {
        if let Some(words) = &self.words {
            // When it is gone, its end is on its way here.
            let _ = words.send(word);
        }
    }

    /// Ends it beside, as that may take its time, and tells then how it ended. What comes
    /// out of the thread is still there.
    pub fn gone(mut self, number: u64, events: Sender<Event>) -> JoinHandle<Option<Self>> {
        std::thread::spawn(move || {
            let how = self.end();
            let stays = how.is_none().then_some(self);
            drop(events.send(Event::Gone(number, how.unwrap_or_else(|| STAYS.into()))));
            stays
        })
    }

    /// Ends it, and says how it ended. None: a driver holds it, and it is still there,
    /// though it was killed.
    pub fn end(&mut self) -> Option<String> {
        self.words = None;
        self.ended().or_else(|| {
            self.kill();
            self.ended()
        })
    }

    /// Ends it at once, as one that hangs does not end by itself.
    pub fn kill(&mut self) {
        // What went wrong here goes wrong again when it is dropped, and is told then.
        let _ = (self.kills)(&mut self.child);
    }

    /// Whether it is still there, when it is looked at once.
    pub fn is_there(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// How it ended, if that does not take too long.
    fn ended(&mut self) -> Option<String> {
        (0..LOOKS).find_map(|_| match self.child.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            Ok(None) => {
                std::thread::sleep(ENDS / LOOKS);
                None
            }
            Err(error) => Some(error.to_string()),
        })
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        // It was ended already, as far as that can be.
        if self.words.is_none() {
            return;
        }
        match self.end() {
            Some(how) => tracing::debug!(how, "the sound ended"),
            None => tracing::error!(STAYS),
        }
    }
}

fn write(mut to: ChildStdin, words: &Receiver<ToSound>) {
    for word in words {
        let line = match serde_json::to_string(&word) {
            Ok(line) => line,
            Err(error) => {
                tracing::error!(%error, "a word to the sound cannot be written");
                continue;
            }
        };
        if writeln!(to, "{line}").and_then(|()| to.flush()).is_err() {
            return;
        }
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use std::path::{Path, PathBuf};

    use mm_sound::{Card, FromSound};

    use super::*;

    fn setup(program: &str, log: Option<PathBuf>) -> Setup {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        Setup {
            program: data.join(program),
            set_up: "".into(),
            settings: "".into(),
            on: "".into(),
            plugins: Vec::new(),
            card: Card::Clock {
                hears: 0.0,
                opens_ms: 0,
            },
            machine: "".into(),
            log,
        }
    }

    /// One that does not end by itself either.
    #[test]
    fn whoever_drops_it_leaves_nothing_of_it() {
        let folder = tempfile::tempdir().unwrap();
        let setup = setup("stays.sh", Some(folder.path().to_path_buf()));
        let sound = Sound::start(&setup, 1, mpsc::channel().0).unwrap();
        let process = sound.id().to_string();
        let is_there = || {
            let asked = Command::new("kill").args(["-0", &process]).output();
            asked.unwrap().status.success()
        };
        assert!(is_there());
        drop(sound);
        assert!(!is_there());
    }

    #[test]
    fn what_a_driver_prints_ends_nothing() {
        let (events, said) = mpsc::channel();
        let mut sound = Sound::start(&setup("prints.sh", None), 7, events).unwrap();
        let next = || said.recv_timeout(Duration::from_secs(20)).unwrap();
        let word = next();
        assert!(matches!(word, Event::Said(7, FromSound::Levels(_))));
        sound.end();
        assert!(matches!(next(), Event::Ended(7)));
    }
}
