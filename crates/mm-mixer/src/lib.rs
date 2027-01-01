//! The mixer as it runs: this process owns the settings and the plug-ins, answers
//! surfaces, and has a child with the sound.
//!
//! When the sound crashes or says nothing any more, it is started again at once with
//! the settings as they are then. The plug-ins go on meanwhile and are not loaded
//! again.

mod desk;
mod ramp;
mod serve;
mod server;
mod sound;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use mm_mix::{Plan, PlanError};
use mm_plugins::PluginError;
use mm_settings::Settings;
use mm_site::{Site, SiteError};
use mm_sound::Card;
use tokio::sync::watch;
use wstack_keep::{Found, Keep, Pace};
use wstack_mixer::serve::Desk;

pub use serve::{KeyError, ServeError, keys};
use server::{Event, Server};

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

/// A mixer that runs until it is dropped.
pub struct Mixer {
    desk: Desk,
    events: Sender<Event>,
    child: Arc<Mutex<Child>>,
    /// Ends with the thread.
    runs: watch::Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl Mixer {
    /// Reads the files, loads the plug-ins and starts the sound.
    ///
    /// # Errors
    ///
    /// Fails for files that are not there or do not fit, and for a plug-in that
    /// cannot be loaded. A card that is not there is no error: it is opened again
    /// and again, and surfaces are told why it does not play.
    pub fn start(setup: Setup) -> Result<Self, MixerError> {
        let set_up = std::fs::read_to_string(&setup.set_up)
            .map_err(|error| MixerError::File(setup.set_up.clone(), error))?;
        let site = Site::parse(&set_up)?;
        let (keep, settings) = open(&setup.settings)?;
        let chains = Plan::new(&site, &settings, &[])?.chains();
        let plugins = mm_plugins::open(&setup.program, &chains, &setup.plugins, &site)?;
        for (strip, names) in plugins.names() {
            tracing::info!(strip, plugins = names.join(", "), "loaded");
        }

        let (desk, mut jobs) = Desk::new("master-mixer", env!("CARGO_PKG_VERSION"));
        let (events, queue) = mpsc::channel();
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
        let child = Arc::new(Mutex::new(Child::default()));
        let server = Server {
            setup,
            set_up,
            site,
            settings,
            keep,
            plugins,
            desk: desk.clone(),
            list: 0,
            ramps: ramp::Ramps::default(),
            wanted: Vec::new(),
            events: events.clone(),
            child: Arc::clone(&child),
        };
        let (runs, seen) = watch::channel(());
        let thread = std::thread::Builder::new().name("mixer".into());
        let server = server.listed()?;
        let thread = thread.spawn(move || {
            let _runs = runs;
            server.run(&queue);
        })?;
        Ok(Self {
            desk,
            events,
            child,
            runs: seen,
            thread: Some(thread),
        })
    }

    #[must_use]
    pub fn child(&self) -> Child {
        *lock(&self.child)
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
