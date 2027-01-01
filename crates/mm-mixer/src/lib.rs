//! The mixer as it runs: this process owns the settings and the plug-ins, and has a
//! child with the sound.
//!
//! When the sound crashes or says nothing any more, it is started again at once with
//! the settings as they are then. The plug-ins go on meanwhile and are not loaded
//! again.

mod sound;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mm_mix::{Plan, PlanError};
use mm_plugins::{PluginError, Plugins};
use mm_settings::{Change, Settings};
use mm_site::{Site, SiteError};
use mm_sound::{Card, FromSound, Now, Start, ToSound};
use wstack_keep::{Found, Keep, Pace};

use sound::Sound;

/// A fader on its way makes hundreds of changes, and a crash must not cost much.
const PACE: Pace = Pace {
    rest: Duration::from_millis(500),
    most: Duration::from_secs(5),
};
/// The sound tells levels 30 times a second. After so long without a word it hangs.
const SILENT: Duration = Duration::from_secs(2);
/// The same before its first word.
const STARTING: Duration = Duration::from_secs(10);
/// One that ended sooner than this after its start is not started again at once, as
/// it would most likely end again.
const LIVED: Duration = Duration::from_secs(5);
const AGAIN: Duration = Duration::from_secs(1);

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
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// How it stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stands {
    /// The process with the sound. None while there is none.
    pub process: Option<u32>,
    /// How often it was started.
    pub starts: u64,
    /// What it said last. None before its first word.
    pub sound: Option<Now>,
    /// Of each strip in the order of the set-up file, the highest level of the last
    /// 33 ms, left and right, as an amplitude. Nothing while there is no sound.
    pub levels: Vec<[f32; 2]>,
}

/// A mixer that runs until it is dropped.
pub struct Mixer {
    events: Sender<Event>,
    stands: Arc<Mutex<Stands>>,
    thread: Option<JoinHandle<()>>,
}

type Answer = Sender<Result<(), Vec<String>>>;

pub(crate) enum Event {
    /// The start with this number said something.
    Said(u64, FromSound),
    /// It says nothing any more.
    Ended(u64),
    Change(Vec<Change>, Answer),
    End,
}

impl Mixer {
    /// Reads the files, loads the plug-ins and starts the sound.
    ///
    /// # Errors
    ///
    /// Fails for files that are not there or do not fit, and for a plug-in that
    /// cannot be loaded. A card that is not there is no error: it is opened again
    /// and again, and [`stands`](Self::stands) says why it does not play.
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
        let (events, queue) = mpsc::channel();
        let stands = Arc::new(Mutex::new(Stands::default()));
        let server = Server {
            setup,
            set_up,
            site,
            settings,
            keep,
            plugins,
            events: events.clone(),
            stands: Arc::clone(&stands),
        };
        let thread = std::thread::Builder::new().name("mixer".into());
        Ok(Self {
            events,
            stands,
            thread: Some(thread.spawn(move || server.run(&queue))?),
        })
    }

    /// Makes all these changes in the same block, or none.
    ///
    /// # Errors
    ///
    /// Says what is wrong with them.
    pub fn change(&self, changes: Vec<Change>) -> Result<(), Vec<String>> {
        let (answer, answered) = mpsc::channel();
        let gone = || vec!["the mixer ends".to_owned()];
        let asked = self.events.send(Event::Change(changes, answer));
        asked.map_err(|_| gone())?;
        answered.recv().map_err(|_| gone())?
    }

    #[must_use]
    pub fn stands(&self) -> Stands {
        lock(&self.stands).clone()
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

fn lock(stands: &Mutex<Stands>) -> MutexGuard<'_, Stands> {
    stands.lock().unwrap_or_else(PoisonError::into_inner)
}

fn open(file: &Path) -> Result<(Keep, Settings), MixerError> {
    let found = Keep::open(file.to_path_buf(), PACE);
    match found.map_err(|error| MixerError::File(file.to_path_buf(), error))? {
        (keep, Found::State(settings)) => Ok((keep, settings)),
        (_, Found::Nothing) => Err(MixerError::NoSettings(file.to_path_buf())),
        (_, Found::Unreadable { aside, why }) => Err(MixerError::Unreadable { aside, why }),
    }
}

struct Server {
    setup: Setup,
    set_up: String,
    site: Site,
    settings: Settings,
    keep: Keep,
    plugins: Plugins,
    events: Sender<Event>,
    stands: Arc<Mutex<Stands>>,
}

/// The child, or when there is one again.
enum Child {
    Runs {
        sound: Sound,
        since: Instant,
        /// When it has to have said something.
        speaks: Instant,
    },
    Comes(Instant),
}

impl Server {
    fn run(mut self, queue: &Receiver<Event>) {
        let mut child = Child::Comes(Instant::now());
        let mut starts = 0;
        loop {
            let now = Instant::now();
            child = match child {
                Child::Comes(at) if at <= now => {
                    starts += 1;
                    self.begin(starts)
                }
                Child::Runs {
                    sound,
                    since,
                    speaks,
                } if speaks <= now => {
                    tracing::error!("the sound says nothing any more and is started again");
                    drop(sound);
                    self.ended(since)
                }
                other => other,
            };
            if self.keep.is_due(now) {
                self.write();
            }
            let next = match &child {
                Child::Runs { speaks, .. } => *speaks,
                Child::Comes(at) => *at,
            };
            let next = self.keep.due().map_or(next, |due| due.min(next));
            match queue.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(Event::Change(changes, answer)) => {
                    let done = self.settings.change(&self.site, &changes);
                    if done.is_ok() {
                        tracing::debug!(?changes, "changed");
                        self.keep.changed(Instant::now());
                        if let Child::Runs { sound, .. } = &child {
                            sound.say(ToSound::Change(changes));
                        }
                    }
                    let _ = answer.send(done);
                }
                Ok(Event::Said(from, word)) if from == starts => {
                    if let Child::Runs { speaks, .. } = &mut child {
                        *speaks = Instant::now() + SILENT;
                    }
                    self.heard(word);
                }
                Ok(Event::Ended(from)) if from == starts => {
                    if let Child::Runs { sound, since, .. } = child {
                        tracing::error!(how = sound.end(), "the sound ended and is started again");
                        child = self.ended(since);
                    }
                }
                // Of one that was ended already.
                Ok(Event::Said(..) | Event::Ended(_)) | Err(RecvTimeoutError::Timeout) => {}
                Ok(Event::End) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        drop(child);
        self.write();
    }

    fn begin(&self, starts: u64) -> Child {
        let start = Start {
            set_up: self.set_up.clone(),
            settings: self.settings.clone(),
            doors: self.plugins.doors(),
            card: self.setup.card.clone(),
        };
        let now = Instant::now();
        let sound = Sound::start(&self.setup, starts, self.events.clone());
        match sound {
            Ok(sound) => {
                sound.say(ToSound::Start(Box::new(start)));
                tracing::info!(process = sound.id(), starts, "the sound was started");
                *lock(&self.stands) = Stands {
                    process: Some(sound.id()),
                    starts,
                    ..Stands::default()
                };
                Child::Runs {
                    sound,
                    since: now,
                    speaks: now + STARTING,
                }
            }
            Err(error) => {
                tracing::error!(%error, "the sound cannot be started");
                Child::Comes(now + AGAIN)
            }
        }
    }

    /// When it is started again.
    fn ended(&self, since: Instant) -> Child {
        let mut stands = lock(&self.stands);
        *stands = Stands {
            starts: stands.starts,
            ..Stands::default()
        };
        let now = Instant::now();
        let wait = if since + LIVED <= now {
            Duration::ZERO
        } else {
            AGAIN
        };
        Child::Comes(now + wait)
    }

    fn heard(&self, word: FromSound) {
        let mut stands = lock(&self.stands);
        match word {
            FromSound::Levels(levels) => stands.levels = levels,
            FromSound::Now(now) => {
                tracing::info!(?now, "the sound");
                stands.sound = Some(now);
            }
        }
    }

    fn write(&mut self) {
        if let Err(error) = self.keep.write(&self.settings, Instant::now()) {
            tracing::error!(%error, "the settings were not written");
        }
    }
}
