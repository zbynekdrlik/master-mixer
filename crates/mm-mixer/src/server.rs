//! The thread through which everything goes: what surfaces want, what the sound says,
//! and the faders on their way.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use mm_plugins::Plugins;
use mm_settings::{Change, Settings, What};
use mm_site::{Site, Tap};
use mm_sound::{FromSound, Start, ToSound};
use wstack_keep::Keep;
use wstack_mixer::serve::{Block, Desk, Job, No, RampStep, Step};
use wstack_mixer::{DeviceState, End, Loudness, Reason, Rule, Value, Write};

use crate::ramp::Ramps;
use crate::sound::Sound;
use crate::{MixerError, Setup, desk, lock};

/// The sound tells levels 30 times a second. After so long without a word it hangs.
const SILENT: Duration = Duration::from_secs(2);
/// The same before its first word.
const STARTING: Duration = Duration::from_secs(10);
/// One that ended sooner than this after its start is not started again at once, as
/// it would most likely end again.
const LIVED: Duration = Duration::from_secs(5);
const AGAIN: Duration = Duration::from_secs(1);
/// How often it is looked whether the plug-ins are heard.
const LOOK: Duration = Duration::from_millis(500);

pub(crate) enum Event {
    /// The start with this number said something.
    Said(u64, FromSound),
    /// It says nothing any more.
    Ended(u64),
    /// Somebody wants something.
    Job(Job),
    End,
}

pub(crate) struct Server {
    pub setup: Setup,
    /// The set-up file, as it is written.
    pub set_up: String,
    pub site: Site,
    pub settings: Settings,
    pub keep: Keep,
    pub plugins: Plugins,
    pub desk: Desk,
    /// The version of the list of strips.
    pub list: u64,
    pub ramps: Ramps,
    /// The places whose sound somebody wants.
    pub wanted: Vec<Tap>,
    pub events: Sender<Event>,
    pub child: Arc<Mutex<crate::Child>>,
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

impl Child {
    /// It starts with the settings as they are then, so one that is not there misses
    /// nothing.
    fn say(&self, word: ToSound) {
        if let Self::Runs { sound, .. } = self {
            sound.say(word);
        }
    }
}

impl Server {
    /// Tells surfaces what there is and how it stands.
    pub fn listed(mut self) -> Result<Self, MixerError> {
        let strips = desk::strips(&self.site);
        self.desk.ready(Err("the sound is started".into()));
        let list = self.desk.list(&self.site.name, strips);
        self.list = list.map_err(MixerError::List)?;
        for (strip, settings) in &self.settings.strips {
            self.desk.now(strip, |now| *now = desk::now(settings));
        }
        Ok(self)
    }

    pub fn run(mut self, queue: &Receiver<Event>) {
        let mut child = Child::Comes(Instant::now());
        let mut look = Instant::now();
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
            self.move_faders(&child, now);
            if look <= now {
                look = now + LOOK;
                self.look_at_plugins();
            }
            if self.keep.is_due(now) {
                self.write();
            }
            let next = match &child {
                Child::Runs { speaks, .. } => *speaks,
                Child::Comes(at) => *at,
            };
            let others = [self.keep.due(), self.ramps.due()];
            let next = (others.into_iter().flatten()).fold(next.min(look), Instant::min);
            match queue.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(Event::Job(job)) => self.work(job, &child),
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

    fn work(&mut self, job: Job, child: &Child) {
        match job {
            // The surface was told that nobody answers, so it must not be done late.
            _ if job.is_abandoned() => tracing::warn!(?job, "too late, and not done"),
            Job::Step(step) => self.step(step, child),
            Job::Ramp(ramp) => self.ramp(ramp),
            Job::Wanted(wanted) => {
                let places = wanted.sound.iter();
                // The list has no other places than those that can be read.
                let places =
                    places.filter_map(|(strip, place)| format!("{strip}@{place}").parse().ok());
                self.wanted = places.collect();
                tracing::info!(places = ?wanted.sound, "what is listened to");
                child.say(ToSound::Listen(self.wanted.clone()));
            }
            // It is ours.
            Job::List(_) => {}
        }
    }

    fn step(&mut self, step: Step, child: &Child) {
        let before = self.settings.clone();
        let mut changes = Vec::new();
        let mut each = Vec::new();
        for (place, write) in step.writes.iter().enumerate() {
            match self.make(write) {
                Ok(change) => {
                    changes.push(change);
                    each.push(Ok(write.what.clone()));
                }
                Err(no) if step.rule == Rule::All => {
                    tracing::warn!(by = step.by, why = no.message, "a step was refused");
                    self.settings = before;
                    return step.refused(place, &no);
                }
                Err(no) => each.push(Err(no)),
            }
        }
        for change in &changes {
            tracing::info!(by = step.by, strip = change.strip, what = ?change.what, "set");
            if let What::FaderDb(_) = change.what {
                self.ramps.end(&change.strip);
            }
        }
        if !changes.is_empty() {
            child.say(ToSound::Change(changes));
            self.keep.changed(Instant::now());
        }
        step.answered(each);
    }

    /// Changes the settings as a write wants it.
    fn make(&mut self, write: &Write) -> Result<Change, No> {
        let change = desk::change(&self.site, &self.settings, write)?;
        let done = (self.settings).change(&self.site, std::slice::from_ref(&change));
        done.map(|()| change).map_err(|problems| No {
            code: Reason::Failed,
            message: problems.join("; "),
        })
    }

    fn ramp(&mut self, ramp: RampStep) {
        let RampStep {
            strip, to, ms, by, ..
        } = &ramp;
        tracing::info!(by, strip, ?to, ms, "a ramp");
        let from = self.settings.strips.get(strip);
        let from = desk::level(from.and_then(|strip| strip.fader_db));
        self.ramps.begin(strip, from, *to, *ms, by, Instant::now());
        ramp.started();
    }

    fn move_faders(&mut self, child: &Child, now: Instant) {
        let mut changes = Vec::new();
        for at in self.ramps.step(now) {
            let fader_db = desk::fader_db(at.level);
            if let Some(strip) = self.settings.strips.get_mut(&at.strip) {
                strip.fader_db = fader_db;
            }
            if at.is_told {
                self.desk.now(&at.strip, |now| {
                    now.fader = Some(Value::by(at.level, at.by));
                    if let Some(ramp) = now.ramp.as_mut().filter(|_| at.is_end) {
                        ramp.end = Some(End::Reached);
                    }
                });
            }
            changes.push(Change {
                strip: at.strip,
                what: What::FaderDb(fader_db),
            });
        }
        if !changes.is_empty() {
            child.say(ToSound::Change(changes));
            self.keep.changed(now);
        }
    }

    fn begin(&self, starts: u64) -> Child {
        let start = Start {
            set_up: self.set_up.clone(),
            settings: self.settings.clone(),
            doors: self.plugins.doors(),
            card: self.setup.card.clone(),
        };
        let now = Instant::now();
        match Sound::start(&self.setup, starts, self.events.clone()) {
            Ok(sound) => {
                sound.say(ToSound::Start(Box::new(start)));
                sound.say(ToSound::Listen(self.wanted.clone()));
                tracing::info!(process = sound.id(), starts, "the sound was started");
                *lock(&self.child) = crate::Child {
                    process: Some(sound.id()),
                    starts,
                };
                Child::Runs {
                    sound,
                    since: now,
                    speaks: now + STARTING,
                }
            }
            Err(error) => {
                tracing::error!(%error, "the sound cannot be started");
                self.desk
                    .ready(Err(format!("the sound cannot be started: {error}")));
                Child::Comes(now + AGAIN)
            }
        }
    }

    /// When it is started again.
    fn ended(&self, since: Instant) -> Child {
        lock(&self.child).process = None;
        self.desk
            .ready(Err("the sound ended and is started again".into()));
        let now = Instant::now();
        let wait = if since + LIVED <= now {
            Duration::ZERO
        } else {
            AGAIN
        };
        Child::Comes(now + wait)
    }

    fn heard(&self, word: FromSound) {
        match word {
            FromSound::Levels(levels) => {
                self.desk.peaks(self.list, &desk::peaks(&levels));
            }
            FromSound::Loud(loud) => {
                let places: Vec<Loudness> = loud.into_iter().map(desk::loudness).collect();
                self.desk.loudness(self.list, &places);
            }
            FromSound::Heard(heard) => {
                let first = Duration::from_secs_f64(heard.first as f64 / f64::from(self.site.rate));
                let block = Block {
                    first: heard.first,
                    at: UNIX_EPOCH + Duration::from_micros(heard.began_us) + first,
                    rate: self.site.rate,
                    channels: 2,
                    samples: &heard.samples,
                };
                // Nobody wants it any more, when it was on its way.
                let place = heard.at.place.to_string();
                self.desk.sound(&heard.at.strip, &place, &block);
            }
            FromSound::Now(now) => {
                tracing::info!(?now, "the sound");
                let because = now.because.unwrap_or_else(|| "the card is opened".into());
                self.desk.ready(now.plays.then_some(()).ok_or(because));
            }
        }
    }

    fn look_at_plugins(&self) {
        for (strip, devices, why) in self.plugins.passed_by() {
            let state = why.map_or(DeviceState::Runs, |why| DeviceState::PassedBy(why.into()));
            self.desk.now(strip, |now| {
                for id in devices {
                    if let Some(device) = now.devices.get_mut(id) {
                        device.state = state.clone();
                    }
                }
            });
        }
    }

    fn write(&mut self) {
        if let Err(error) = self.keep.write(&self.settings, Instant::now()) {
            tracing::error!(%error, "the settings were not written");
        }
    }
}
