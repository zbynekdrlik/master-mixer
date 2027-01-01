//! The mixer as it runs: this process owns the settings and the plug-ins, answers
//! surfaces, and has a child with the sound.
//!
//! When the sound crashes or says nothing any more, it is started again at once with
//! the settings as they are then. The plug-ins go on meanwhile and are not loaded
//! again.
//!
//! It is off until somebody switches it on, and stays as it was switched. While it is
//! off it answers surfaces and has neither the card nor a plug-in, but for one whose window
//! was being opened: that one ends as soon as it is open.

mod computer;
mod desk;
mod due;
mod editor;
mod kept;
mod plays;
mod ramp;
mod serve;
mod server;
mod sound;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use mm_mix::PlanError;
use mm_plugins::PluginError;
use mm_settings::Settings;
use mm_site::SiteError;
use mm_sound::Card;
use serde::Serialize;
use tokio::sync::watch;
use wstack_keep::{Found, Keep, Pace};
use wstack_mixer::serve::Desk;

pub use computer::{Installed, logs};
pub use serve::{KeyError, ServeError, keys};
use server::{Event, Server};
#[cfg(unix)]
use unix as system;
#[cfg(windows)]
use windows as system;

pub use system::{input, told_to_end};

/// A fader on its way makes hundreds of changes, and a crash must not cost much.
const PACE: Pace = Pace {
    rest: Duration::from_millis(500),
    most: Duration::from_secs(5),
};

/// What a mixer is made of.
#[derive(Clone, Debug)]
pub struct Setup {
    /// This program: it is the sound and the plug-ins too.
    pub program: PathBuf,
    /// The set-up file.
    pub set_up: PathBuf,
    /// The settings. They are written there as they change.
    pub settings: PathBuf,
    /// Whether it is switched on: `true` or `false`. Without the file it is off.
    pub on: PathBuf,
    /// Where each plug-in is installed, by the name it has in the set-up file.
    pub plugins: Vec<(String, PathBuf)>,
    pub card: Card,
    /// The folder of the logs; without it they go to the console.
    pub log: Option<PathBuf>,
}

/// Why there is no mixer.
#[derive(Debug, thiserror::Error)]
pub enum MixerError {
    #[error("{0}: {1}")]
    File(PathBuf, std::io::Error),
    #[error("{0}: {1}")]
    Computer(PathBuf, toml::de::Error),
    #[error(transparent)]
    Site(#[from] SiteError),
    #[error("{0}: there are no settings. mm-import makes them out of a copy of the set")]
    NoSettings(PathBuf),
    #[error("the settings do not read ({why}), and were put aside as {aside}")]
    Unreadable { aside: PathBuf, why: String },
    #[error(transparent)]
    Plan(#[from] PlanError),
    #[error(transparent)]
    Plugin(#[from] PluginError),
    #[error("surfaces do not take the list of the strips: {0}")]
    List(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// The process with the sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Child {
    /// Its number. None while there is none.
    pub process: Option<u32>,
    /// How often it was started.
    pub starts: u64,
}

/// How the mixer is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub version: &'static str,
    /// It is switched on.
    pub on: bool,
    /// It is heard.
    pub plays: bool,
    /// Why not.
    pub because: Option<String>,
    /// The strips with plug-ins that are not heard just now, each at the level that the
    /// set-up file has for that. What happened is told with the plug-ins.
    pub passed_by: BTreeSet<String>,
    /// Why the settings, or whether it is on, are not in their files. After a restart the
    /// hall would sound as it did before.
    pub unsaved: Option<String>,
    /// Why the settings are not the last ones: another version wrote those, and this one
    /// cannot read them.
    pub older: Option<String>,
}

/// A mixer that runs until it is dropped, or until somebody ends it through the network.
pub struct Mixer {
    desk: Desk,
    events: Sender<Event>,
    child: Arc<Mutex<Child>>,
    status: watch::Receiver<Status>,
    /// Ends with the thread, and says then that it ended as it should.
    runs: watch::Receiver<bool>,
    thread: Option<JoinHandle<()>>,
}

impl Mixer {
    /// Reads the files. When it is switched on, it loads the plug-ins and starts the
    /// sound.
    ///
    /// # Errors
    ///
    /// Fails for files that are not there or do not fit. A card that is not there is no
    /// error: it is tried again and again, and surfaces are told why it does not play. Nor
    /// is a plug-in that cannot be loaded: the rest is heard without it.
    pub fn start(setup: Setup) -> Result<Self, MixerError> {
        let (server, mut jobs, queue) = Server::new(setup)?;
        let (desk, events) = (server.desk.clone(), server.events.clone());
        let (child, status) = (Arc::clone(&server.child), server.status.subscribe());
        let asked = events.clone();
        std::thread::Builder::new()
            .name("asked".into())
            .spawn(move || {
                while let Some(job) = jobs.blocking_recv() {
                    if asked.send(Event::Job(job)).is_err() {
                        return;
                    }
                }
            })?;
        let (runs, seen) = watch::channel(false);
        let thread = std::thread::Builder::new().name("mixer".into());
        let thread = thread.spawn(move || {
            server.run(&queue);
            runs.send_replace(true);
        })?;
        Ok(Self {
            desk,
            events,
            child,
            status,
            runs: seen,
            thread: Some(thread),
        })
    }

    #[must_use]
    pub fn child(&self) -> Child {
        *lock(&self.child)
    }

    #[must_use]
    pub fn status(&self) -> Status {
        self.status.borrow().clone()
    }
}

impl Drop for Mixer {
    /// Writes what is not written yet, and ends the sound and the plug-ins.
    fn drop(&mut self) {
        let _ = self.events.send(Event::End);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn lock(child: &Mutex<Child>) -> MutexGuard<'_, Child> {
    child.lock().unwrap_or_else(PoisonError::into_inner)
}

fn open(file: &Path) -> Result<(Keep, Settings), MixerError> {
    let found = Keep::open(file.to_path_buf(), PACE);
    match found.map_err(|error| MixerError::File(file.to_path_buf(), error))? {
        (keep, Found::State(settings)) => Ok((keep, settings)),
        (_, Found::Nothing) => Err(MixerError::NoSettings(file.to_path_buf())),
        (_, Found::Unreadable { aside, why }) => Err(MixerError::Unreadable { aside, why }),
    }
}
