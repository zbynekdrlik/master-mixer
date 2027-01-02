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
mod page;
mod plays;
mod ramp;
mod rig;
mod serve;
mod server;
mod sound;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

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
pub use mm_state::{Begun, Counts, Status};
use tokio::sync::watch;
use wstack_keep::{Keep, Pace};
use wstack_mixer::serve::Desk;

pub use computer::{Installed, logs};
use rig::Rig;
pub use serve::{KeyError, ServeError, keys, write_key};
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
    /// The settings. As they change, they are written beside it, into a file of this version.
    pub settings: PathBuf,
    /// Whether it is switched on: `true` or `false`. Without the file it is off.
    pub on: PathBuf,
    /// Where each plug-in is installed, by the name it has in the set-up file.
    pub plugins: Vec<(String, PathBuf)>,
    pub card: Card,
    /// What this computer is called in the rig, and its addresses there: `{name, addresses}`.
    pub machine: PathBuf,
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
    #[error("there are no settings that can be used: {0}")]
    Unusable(String),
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

/// A mixer that runs until it is dropped, or until somebody ends it through the network.
pub struct Mixer {
    desk: Desk,
    events: Sender<Event>,
    child: Arc<Mutex<Child>>,
    status: watch::Receiver<Status>,
    rig: Rig,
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
        let rig = Rig::of(&setup.machine);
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
            rig,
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

/// The newest settings that this version can use, and what is to be known of them.
fn open(file: &Path) -> Result<(Keep, Settings, Begun), MixerError> {
    let no = |error| MixerError::File(file.to_path_buf(), error);
    // Not what does not fit the set-up file: that is somebody's mistake and told as one, and
    // not a reason to take settings of long ago.
    let fits = |settings: &Settings| {
        let beyond = settings.beyond();
        beyond.is_empty().then_some(()).ok_or(beyond.join("; "))
    };
    let found = Keep::of_version_that(file, env!("CARGO_PKG_VERSION"), PACE, fits);
    let (keep, newest) = found.map_err(no)?;
    let name = |file: &Path| {
        let name = file.file_name().unwrap_or(file.as_os_str());
        name.to_string_lossy().into_owned()
    };
    let newer: Vec<String> = (newest.unread.iter())
        .map(|one| format!("{}: {}", name(&one.file), one.why))
        .collect();
    let newer = (!newer.is_empty()).then(|| newer.join("; "));
    let (Some(settings), Some(from)) = (newest.state, newest.from) else {
        return Err(newer.map_or_else(
            || MixerError::NoSettings(file.to_path_buf()),
            MixerError::Unusable,
        ));
    };
    let begun = Begun {
        file: name(&from),
        written: written(&from).map_err(no)?,
        newer,
        own: newest.own.as_deref().map(name),
    };
    tracing::info!(?begun, "the settings");
    if let Some(newer) = &begun.newer {
        tracing::error!(newer, "the last settings cannot be used");
    }
    Ok((keep, settings, begun))
}

/// Down to the second.
fn written(file: &Path) -> std::io::Result<String> {
    let at = std::fs::metadata(file)?.modified()?;
    let at = jiff::Timestamp::try_from(at).map_err(std::io::Error::other)?;
    Ok(format!("{at:.0}"))
}
