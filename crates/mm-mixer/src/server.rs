//! The thread through which everything goes: what surfaces want, what the sound says,
//! and the faders on their way.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, UNIX_EPOCH};

use astack_host::{Door, HostError};
use mm_mix::Plan;
use mm_plugins::{Editor, Plugins, State};
use mm_settings::{Change, PluginState, Settings, Values, What};
use mm_site::{Own, Site, Sort};
use mm_sound::{Filtered, FromSound, Heard, Start, ToSound, Wanted};
use mm_state::because;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::{oneshot, watch};
use wstack_mixer::serve::{Block, Desk, Job, No, PlayStep, RampStep, Step};
use wstack_mixer::{DeviceState, End, Reason, Rule, Value, Write};

use crate::due::{after, is_due};
use crate::editor::{NoWindow, Which};
use crate::kept::{Kept, Switch};
use crate::plays::Plays;
use crate::ramp::{ForSound, Ramps};
use crate::sound::{ENDS, STAYS, Sound};
use crate::{Counts, MixerError, Setup, Status, desk, lock};

/// The sound tells levels 30 times a second. After so long without a word it hangs.
const SILENT: Duration = Duration::from_secs(2);
/// So much longer it is waited then: when this thread stood still itself, or the whole
/// program, what was said meanwhile is on its way here.
const LATE: Duration = Duration::from_millis(300);
/// As [`SILENT`], before its first word.
const STARTING: Duration = Duration::from_secs(10);
/// One that ended sooner than this after its start is not started again at once, as
/// it would most likely end again.
const LIVED: Duration = Duration::from_secs(5);
const AGAIN: Duration = Duration::from_secs(1);
/// How often it is looked whether the plug-ins are heard.
const LOOK: Duration = Duration::from_millis(500);
/// When plug-ins that are nowhere are looked for again.
const LOAD: Duration = Duration::from_secs(10);
/// How long the sound waits for plug-ins that are loaded. Without them a microphone is
/// heard without its filter, and turned down for it.
const PATIENCE: Duration = Duration::from_secs(20);
/// How often it is looked whether they are there.
const SOON: Duration = Duration::from_millis(20);
/// How long a plug-in whose window is open has to say how it is set before it is ended.
/// Windows gives a program whose console is closed 5 seconds for everything.
const ASKS: Duration = Duration::from_secs(2);

pub(crate) enum Event {
    /// The start with this number said something.
    Said(u64, FromSound),
    /// It says nothing any more.
    Ended(u64),
    /// It is there no more, and ended like this.
    Gone(u64, String),
    /// Somebody wants something.
    Job(Job),
    /// It is to play or not. It is answered when that is so; the sound may take a while
    /// to begin.
    Switch(bool, oneshot::Sender<Result<(), String>>),
    /// Somebody wants the window of a plug-in.
    Editor(Which, oneshot::Sender<Result<Editor, NoWindow>>),
    /// The window of this plug-in is open, in this process. Only one is.
    Opened(Editor, u32),
    /// The plug-in with the window is set like this.
    Turned {
        of: Editor,
        saved: Result<Option<PluginState>, HostError>,
        /// Its window is there no more.
        is_over: bool,
    },
    End,
}

pub(crate) struct Server {
    setup: Setup,
    /// The set-up file, as it is written.
    set_up: String,
    site: Site,
    settings: Settings,
    kept: Kept,
    /// None while it is off.
    plugins: Option<Plugins>,
    /// The one whose window is open, and its process, until it said how it is set.
    opened: Option<(Editor, u32)>,
    /// The sound begins then, also without them.
    patience: Instant,
    pub desk: Desk,
    /// It is switched on, among others.
    pub status: watch::Sender<Status>,
    /// The version of the list of strips.
    list: u64,
    ramps: Ramps,
    plays: Plays,
    /// The places whose sound somebody wants.
    wanted: Vec<Wanted>,
    pub events: Sender<Event>,
    pub child: Arc<Mutex<crate::Child>>,
    /// Those that were killed and are still there: a driver holds them, and they the card.
    stuck: Vec<Sound>,
    /// The strips with a filter that is not heard in the sound that runs.
    out: BTreeSet<String>,
    /// How often the sound was started, and when the plug-ins are looked at again.
    starts: u64,
    look: Instant,
}

/// The child, or when there is one again. It is asked then whether the plug-ins are there.
enum Child {
    Runs {
        sound: Sound,
        since: Instant,
        /// When it has to have said something.
        speaks: Instant,
        /// It has not, and there is only [`LATE`] left.
        is_late: bool,
    },
    /// It was started then, and this thread ends it. Until it is gone the card may be in
    /// use.
    Ends(Instant, JoinHandle<Option<Sound>>),
    Comes(Instant),
    /// It is off.
    Waits,
}

impl Child {
    /// It starts with the settings as they are then, so one that is not there misses
    /// nothing.
    fn say(&self, word: ToSound) {
        if let Self::Runs { sound, .. } = self {
            sound.say(word);
        }
    }

    /// Waits until it is gone, and ends it if nobody does yet. What comes back is still
    /// there.
    fn finish(self) -> Option<Sound> {
        match self {
            Self::Runs { mut sound, .. } => sound.end().is_none().then_some(sound),
            Self::Ends(_, thread) => thread.join().ok().flatten(),
            Self::Comes(_) | Self::Waits => None,
        }
    }
}

impl Server {
    /// Reads the files. What surfaces want comes out of the second one, and everything
    /// that is to be done is sent to the first one's `events`, whose end is the third
    /// one.
    pub fn new(
        setup: Setup,
    ) -> Result<(Self, UnboundedReceiver<Job>, Receiver<Event>), MixerError> {
        let set_up = std::fs::read_to_string(&setup.set_up)
            .map_err(|error| MixerError::File(setup.set_up.clone(), error))?;
        let site = Site::parse(&set_up)?;
        let (keep, settings, begun) = crate::open(&setup.settings)?;
        let (switch, on) = Switch::open(setup.on.clone())?;
        // What does not fit is told now, and not when somebody switches it on.
        Plan::new(&site, &settings, &[])?;
        let status = Status {
            version: env!("CARGO_PKG_VERSION").into(),
            on,
            plays: false,
            because: None,
            passed_by: BTreeSet::new(),
            unasked: BTreeSet::new(),
            unset: BTreeSet::new(),
            unsaved: switch.why().map(str::to_owned),
            unused_network: None,
            settings: begun,
            crashes: 0,
            counts: None,
        };
        let status = watch::Sender::new(status);
        let tells = status.clone();
        let tell = move |why| tells.send_modify(|status| status.unsaved = why);
        let (desk, jobs) = Desk::new("master-mixer", env!("CARGO_PKG_VERSION"));
        let (events, queue) = mpsc::channel();
        let server = Self {
            setup,
            set_up,
            site,
            settings,
            kept: Kept::new(keep, switch, tell)?,
            plugins: None,
            opened: None,
            patience: Instant::now(),
            desk,
            status,
            list: 0,
            ramps: Ramps::default(),
            plays: Plays::default(),
            wanted: Vec::new(),
            events,
            child: Arc::default(),
            stuck: Vec::new(),
            out: BTreeSet::new(),
            starts: 0,
            look: Instant::now(),
        };
        Ok((server.listed()?, jobs, queue))
    }

    /// Tells surfaces what there is and how it stands.
    fn listed(mut self) -> Result<Self, MixerError> {
        let strips = desk::strips(&self.site, &self.settings);
        let is_on = self.status.borrow().on;
        let why = if is_on { because::STARTS } else { because::OFF };
        self.tell(Err(why.into()));
        let list = self.desk.list(&self.site.name, strips);
        self.list = list.map_err(MixerError::List)?;
        for (strip, settings) in &self.settings.strips {
            self.desk.now(strip, |now| *now = desk::now(settings));
        }
        self.tell_hosted(&if is_on { DeviceState::Starts } else { off() });
        Ok(self)
    }

    /// Whether it is heard, or why not.
    fn tell(&self, ready: Result<(), String>) {
        self.status.send_modify(|status| {
            status.plays = ready.is_ok();
            status.because = ready.clone().err();
        });
        self.desk.ready(ready);
    }

    /// The same of each plug-in and each filter.
    fn tell_hosted(&self, state: &DeviceState) {
        let is_hosted = |sort: &Sort| matches!(sort, Sort::Plugin(_) | Sort::Own(Own::Dfb));
        self.tell_devices(is_hosted, state);
    }

    fn tell_devices(&self, is_meant: impl Fn(&Sort) -> bool, state: &DeviceState) {
        for strip in &self.site.strips {
            let meant = strip.devices.iter().filter(|device| is_meant(&device.sort));
            let meant: Vec<_> = meant.map(|device| &device.id).collect();
            if meant.is_empty() {
                continue;
            }
            self.desk.now(&strip.id, |now| {
                for id in meant {
                    if let Some(device) = now.devices.get_mut(id) {
                        device.state = state.clone();
                        // What it did before says nothing of it now.
                        device.does = None;
                        if let Some(takes) = device.values.get_mut(desk::TAKES) {
                            *takes = Value::Unknown;
                        }
                    }
                }
            });
        }
    }

    /// What dfb does, as the sound says once a second.
    fn filters(&mut self, all: Vec<Filtered>, unused: Option<String>) {
        self.status.send_if_modified(|status| {
            let is_new = status.unused_network != unused;
            status.unused_network = unused;
            is_new
        });
        let out = all.iter().filter(|filter| filter.is_out);
        let out = out.map(|filter| filter.strip.clone()).collect();
        if std::mem::replace(&mut self.out, out) != self.out {
            self.look_at_plugins();
        }
        for filter in all {
            if let Some(why) = &filter.past {
                let Filtered { strip, device, .. } = &filter;
                tracing::warn!(strip, device, why, "the sound went past it");
            }
            self.desk.now(&filter.strip, |now| {
                if let Some(device) = now.devices.get_mut(&filter.device) {
                    let is_heard = filter.past.is_none();
                    device.does = is_heard.then_some(filter.does);
                    device.state = filter.past.map_or(DeviceState::Runs, DeviceState::PassedBy);
                    // Else it would be another one every second.
                    let takes_db = (f64::from(filter.takes_db) * 10.0).round() / 10.0;
                    let takes = is_heard.then(|| Value::is(takes_db));
                    (device.values).insert(desk::TAKES.into(), takes.unwrap_or(Value::Unknown));
                }
            });
        }
    }

    pub fn run(mut self, queue: &Receiver<Event>) {
        let is_on = self.status.borrow().on;
        let mut child = if is_on {
            Child::Comes(Instant::now())
        } else {
            tracing::info!("{}", because::OFF);
            Child::Waits
        };
        while self.turn(&mut child, queue) {}
        self.ask_opened();
        // First the settings: the sound may take its time to end, and whoever waits for
        // this may not.
        drop(self.kept);
        self.stuck.extend(child.finish());
        if is_any_there(&mut self.stuck) {
            tracing::error!(STAYS);
        }
    }

    /// Does what is due, and the next thing that somebody wants or says. At the end it
    /// says no.
    fn turn(&mut self, child: &mut Child, queue: &Receiver<Event>) -> bool {
        if matches!(child, Child::Comes(at) if is_due(*at)) {
            *child = self.begin();
        }
        self.move_faders(child, Instant::now());
        for word in self.plays.step(Instant::now()) {
            child.say(word);
        }
        if is_due(self.look) {
            self.look = after(LOOK);
            self.look_at_plugins();
        }
        let next = match child {
            Child::Runs { speaks, .. } => *speaks,
            Child::Ends(..) => self.look,
            Child::Comes(at) => *at,
            Child::Waits => self.look,
        };
        let due = self.ramps.due().into_iter().chain(self.plays.due());
        let next = due.fold(next.min(self.look), Instant::min);
        match queue.recv_timeout(next.saturating_duration_since(Instant::now())) {
            // Of one that was ended already.
            Ok(Event::Said(from, _) | Event::Ended(from) | Event::Gone(from, _))
                if from != self.starts => {}
            Ok(Event::Job(job)) => self.work(job, child),
            Ok(Event::Switch(on, done)) => {
                // Who asked may be gone.
                let _ = done.send(self.switch(on, child));
            }
            Ok(Event::Editor(which, to)) => drop(to.send(self.editor(which))),
            // That of one that is ended already says nothing any more.
            Ok(Event::Opened(of, process)) if self.is_loaded(&of) => {
                self.opened = Some((of, process));
            }
            Ok(Event::Opened(..)) => {}
            Ok(Event::Turned { of, saved, is_over }) => self.turned(&of, saved, is_over),
            Ok(Event::Said(_, word)) => {
                // It may have said that on its way out.
                if let Child::Runs {
                    speaks, is_late, ..
                } = child
                {
                    (*speaks, *is_late) = (after(SILENT), false);
                    self.heard(word, child);
                }
            }
            Ok(Event::Ended(_)) => self.end(child),
            Ok(Event::Gone(_, how)) => {
                if let Child::Ends(since, _) = child {
                    let next = comes(*since);
                    tracing::error!(how, "the sound ended and is started again");
                    self.stuck.retain_mut(Sound::is_there);
                    self.stuck.extend(std::mem::replace(child, next).finish());
                }
            }
            // Nothing is left to read of what it said.
            Err(RecvTimeoutError::Timeout) => match child {
                Child::Runs {
                    speaks, is_late, ..
                } if is_due(*speaks) && !*is_late => (*speaks, *is_late) = (after(LATE), true),
                Child::Runs { sound, speaks, .. } if is_due(*speaks) => {
                    tracing::error!("the sound says nothing any more");
                    sound.kill();
                    self.end(child);
                }
                _ => {}
            },
            Ok(Event::End) | Err(RecvTimeoutError::Disconnected) => return false,
        }
        true
    }

    /// A plug-in has it already, and gets it again when it is loaded anew. One that was
    /// asked before the plug-ins were ended is told by its window too, and that counts no
    /// more: others may be loaded by then.
    fn turned(
        &mut self,
        of: &Editor,
        saved: Result<Option<PluginState>, HostError>,
        is_over: bool,
    ) {
        if (self.opened.as_ref()).is_none_or(|(is, _)| is != of) {
            return;
        }
        if is_over {
            self.opened = None;
        }
        let strip = self.settings.strips.get_mut(&of.strip);
        let device = strip.and_then(|strip| strip.devices.get_mut(&of.device));
        let is = device.map(|device| &mut device.values);
        let name = of.to_string();
        match (is, saved) {
            (Some(Values::Plugin(is)), Ok(Some(state))) => {
                if is_over {
                    tracing::info!(%of, "its window was open, and what it is set to is kept");
                }
                if *is != state {
                    *is = state;
                    self.kept.changed(&self.settings);
                }
                (self.status).send_if_modified(|status| status.unasked.remove(&name));
            }
            // A dialog may be open, and it is asked again.
            (_, Err(error)) if !is_over => {
                tracing::info!(%of, %error, "it does not say yet how it is set");
            }
            (_, Err(error)) => {
                tracing::error!(%of, %error, "what was turned in its window is not known");
                (self.status).send_if_modified(|status| status.unasked.insert(name));
            }
            _ => {}
        }
    }

    /// The last that can be known of it: the plug-ins are ended.
    fn ask_opened(&mut self) {
        if let Some((of, process)) = self.opened.clone() {
            let asked = of.clone();
            let saved = in_time(move || asked.save(process));
            self.turned(&of, saved.unwrap_or(Err(HostError::Down)), true);
        }
    }

    fn is_loaded(&self, of: &Editor) -> bool {
        let plugins = self.plugins.as_ref();
        let is = plugins.and_then(|plugins| plugins.editor(&of.strip, &of.device));
        is.is_some_and(|is| is == *of)
    }

    fn editor(&self, which: Which) -> Result<Editor, NoWindow> {
        let plugins = self.plugins.as_ref().ok_or(NoWindow::NotLoaded)?;
        let editor = plugins.editor(&which.strip, &which.device);
        editor.ok_or(NoWindow::Unknown(which))
    }

    /// Says why it is not so. Whether it stays so over a restart is in the status.
    fn switch(&mut self, on: bool, child: &mut Child) -> Result<(), String> {
        let was = self.status.borrow().on;
        tracing::info!(on, was, "switched");
        // First: the sound takes its time to end, and whoever ends the mixer meanwhile
        // wants it off all the same.
        if !self.kept.switch(on) {
            let why = format!("{}: the disk does not answer", self.setup.on.display());
            tracing::error!(why, "the switch is not written yet");
            (self.status).send_modify(|status| status.unsaved = Some(why));
            self.kept.tell_later(on);
        }
        self.status.send_modify(|status| status.on = on);
        if on && !was {
            self.tell(Err(because::STARTS.into()));
            self.tell_hosted(&DeviceState::Starts);
            *child = Child::Comes(Instant::now());
        } else if !on && (was || !self.stuck.is_empty()) {
            // The sound closes the outputs and releases the card, and then the plug-ins
            // end.
            (self.stuck).extend(std::mem::replace(child, Child::Waits).finish());
            self.ask_opened();
            self.plugins = None;
            self.out.clear();
            self.look_at_plugins();
            let is_free = self.stuck.is_empty();
            let why = if is_free {
                because::OFF
            } else {
                because::STUCK
            };
            self.tell(Err(why.into()));
            drop(self.plays.fail(because::OFF));
            lock(&self.child).process = None;
            self.status.send_modify(|status| {
                status.counts = None;
                status.unused_network = None;
            });
            self.tell_hosted(&off());
            if is_any_there(&mut self.stuck) {
                tracing::error!(why = because::STUCK, "it is switched off");
                return Err(because::STUCK.into());
            }
            if !is_free {
                self.tell(Err(because::OFF.into()));
            }
        }
        Ok(())
    }

    /// The way to the plug-ins, when the sound may begin: when every chain runs or is known
    /// not to, or when they had their time. Else when it is to be asked again.
    fn doors(&mut self) -> Result<Vec<Door>, Instant> {
        if self.plugins.is_none() {
            self.tell(Err(because::LOADS.into()));
            self.patience = after(PATIENCE);
            let opened = self.open().map_err(|error| {
                tracing::error!(%error, "the plug-ins cannot be loaded");
                self.tell(Err(format!("{}: {error}", because::NO_PLUGINS)));
                after(LOAD)
            })?;
            self.plugins = Some(opened);
            self.look_at_plugins();
        }
        let is_time = is_due(self.patience);
        let doors = (self.plugins.as_mut())
            .and_then(|plugins| (plugins.are_known() || is_time).then(|| plugins.doors()));
        doors.ok_or_else(|| after(SOON))
    }

    fn open(&self) -> Result<Plugins, MixerError> {
        let chains = Plan::new(&self.site, &self.settings, &[])?.chains();
        let Setup {
            program, plugins, ..
        } = &self.setup;
        Ok(mm_plugins::open(program, &chains, plugins, &self.site)?)
    }

    fn work(&mut self, job: Job, child: &Child) {
        match job {
            // The surface was told that nobody answers, so it must not be done late.
            _ if job.is_abandoned() => tracing::warn!(?job, "too late, and not done"),
            Job::Step(step) => self.step(step, child),
            Job::Ramp(ramp) => self.ramp(ramp),
            Job::Wanted(wanted) => {
                // The list has no other places than those that can be read.
                let places = wanted.sound.iter().filter_map(|((strip, place), &wish)| {
                    let at = format!("{strip}@{place}").parse().ok()?;
                    Some(Wanted { at, wish })
                });
                self.wanted = places.collect();
                tracing::info!(places = ?wanted.sound, "what is listened to");
                child.say(ToSound::Listen(self.wanted.clone()));
            }
            Job::Play(play) => self.play(play, child),
            // It is ours.
            Job::List(_) => {}
        }
    }

    fn step(&mut self, step: Step, child: &Child) {
        let before = self.settings.clone();
        let (mut changes, mut each) = (Vec::new(), Vec::new());
        match self.make(&step.writes) {
            Ok(all) => {
                changes = all;
                each.resize_with(step.writes.len(), || Ok(()));
            }
            // Nearly all that cannot be is refused by the list already. What is left are two
            // values of a device that do not go together, and one by one it is seen which.
            Err(_) => {
                for write in &step.writes {
                    let made = self.make(std::slice::from_ref(write));
                    each.push(made.map(|made| changes.extend(made)));
                }
            }
        }
        let wrong = each.iter().enumerate();
        let mut wrong = wrong.filter_map(|(place, done)| Some((place, done.as_ref().err()?)));
        if let Some((place, no)) = wrong.next() {
            tracing::warn!(by = step.by, why = no.message, "a write was refused");
            if step.rule == Rule::All {
                self.settings = before;
                return step.refused(place, no);
            }
        }
        for change in &changes {
            tracing::info!(by = step.by, strip = change.strip, what = ?change.what, "set");
            match &change.what {
                What::FaderDb(_) => self.ramps.end(&change.strip),
                What::Muted(is_muted) => {
                    if let Some(plugins) = &self.plugins {
                        plugins.mute(&change.strip, *is_muted);
                    }
                }
                // The sound passes over those that are plug-ins.
                What::Device { id, set } => {
                    if let Some(plugins) = &self.plugins {
                        plugins.switch(&change.strip, id, set.on);
                    }
                }
                _ => {}
            }
        }
        if !changes.is_empty() {
            child.say(ToSound::Change(changes));
            self.kept.changed(&self.settings);
        }
        let writes = step.writes.iter().zip(each);
        let each = writes.map(|(write, done)| done.map(|()| write.what.clone()));
        let each = each.collect();
        step.answered(each);
    }

    /// Changes the settings as all these writes want it, or not at all.
    fn make(&mut self, writes: &[Write]) -> Result<Vec<Change>, No> {
        let changes = desk::changes(&self.settings, writes)?;
        let done = self.settings.change(&self.site, &changes);
        done.map(|()| changes).map_err(|problems| No {
            code: Reason::OutOfRange,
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

    /// While nothing is heard nobody can play, as the sound would only wait.
    fn play(&mut self, play: PlayStep, child: &Child) {
        let because = self.status.borrow().because.clone();
        tracing::info!(wanted = ?play.wanted(), ?because, "a surface plays");
        match because {
            None => child.say(self.plays.begin(play, Instant::now())),
            Some(message) => play.refused(No {
                code: Reason::Unavailable,
                message,
            }),
        }
    }

    fn move_faders(&mut self, child: &Child, now: Instant) {
        let all = self.ramps.step(now);
        let has_moved = !all.is_empty();
        for at in all {
            if let Some(strip) = self.settings.strips.get_mut(&at.strip) {
                strip.fader_db = desk::fader_db(at.level);
            }
            if at.is_told {
                self.desk.now(&at.strip, |now| {
                    now.fader = Some(Value::by(at.level, at.by));
                    if let Some(ramp) = now.ramp.as_mut().filter(|_| at.is_end) {
                        ramp.end = Some(End::Reached);
                    }
                });
            }
            match at.sound {
                Some(ForSound::Is(level)) => child.say(ToSound::Change(vec![Change {
                    strip: at.strip,
                    what: What::FaderDb(desk::fader_db(level)),
                }])),
                Some(ForSound::Goes { from, to, ms }) => child.say(ToSound::Fade {
                    strip: at.strip,
                    from,
                    to,
                    ms,
                }),
                None => {}
            }
        }
        if has_moved {
            self.kept.changed(&self.settings);
        }
    }

    fn begin(&mut self) -> Child {
        let doors = match self.doors() {
            Ok(doors) => doors,
            Err(at) => return Child::Comes(at),
        };
        // Before it is said that it plays. The filters are made with the sound.
        self.out.clear();
        self.look_at_plugins();
        self.tell_devices(|sort| *sort == Sort::Own(Own::Dfb), &DeviceState::Starts);
        self.starts += 1;
        let starts = self.starts;
        let start = Start {
            set_up: self.set_up.clone(),
            settings: self.settings.clone(),
            doors,
            network: (self.setup.set_up.parent().map(Path::to_owned)).unwrap_or_default(),
            card: self.setup.card.clone(),
        };
        let since = Instant::now();
        match Sound::start(&self.setup, starts, self.events.clone()) {
            Ok(sound) => {
                sound.say(ToSound::Start(Box::new(start)));
                sound.say(ToSound::Listen(self.wanted.clone()));
                self.ramps.untold();
                tracing::info!(process = sound.id(), starts, "the sound was started");
                *lock(&self.child) = crate::Child {
                    process: Some(sound.id()),
                    starts,
                };
                Child::Runs {
                    sound,
                    since,
                    speaks: after(STARTING),
                    is_late: false,
                }
            }
            Err(error) => {
                tracing::error!(%error, "the sound cannot be started");
                self.tell(Err(format!("{}: {error}", because::NO_SOUND)));
                Child::Comes(after(AGAIN))
            }
        }
    }

    /// The sound is heard no more, and there will be another one.
    fn end(&mut self, child: &mut Child) {
        match std::mem::replace(child, Child::Comes(Instant::now())) {
            Child::Runs { sound, since, .. } => {
                let thread = sound.gone(self.starts, self.events.clone());
                *child = Child::Ends(since, thread);
            }
            other => return *child = other,
        }
        lock(&self.child).process = None;
        self.status.send_modify(|status| {
            status.crashes += 1;
            status.counts = None;
            status.unused_network = None;
        });
        self.tell(Err(because::AGAIN.into()));
        drop(self.plays.fail(because::AGAIN));
    }

    fn heard(&mut self, word: FromSound, child: &Child) {
        match word {
            FromSound::Levels(levels) => {
                self.desk.peaks(self.list, &desk::peaks(&levels));
            }
            FromSound::Loud(loud) => {
                let places = desk::loudness(loud, self.site.strips.len());
                self.desk.loudness(self.list, &places);
            }
            // Nobody may want it any more: it was on its way.
            FromSound::Heard(heard) => drop(self.sound(&heard)),
            FromSound::Playing(all) => self.plays.heard(&all),
            FromSound::Filters { all, unused } => self.filters(all, unused),
            FromSound::Now(now) => {
                tracing::info!(?now, "the sound");
                self.status.send_modify(|status| {
                    status.counts = Some(Counts {
                        late: now.late,
                        overloads: now.overloads,
                        resets: now.resets,
                        longest_us: now.longest_us,
                        broken: broken(&now.broken),
                    });
                });
                let because = now.because.unwrap_or_else(|| because::OPENS.into());
                self.tell(now.plays.then_some(()).ok_or_else(|| because.clone()));
                // Else what it has of them would be heard whenever the card is back.
                if !now.plays {
                    for stop in self.plays.fail(&because) {
                        child.say(stop);
                    }
                }
            }
        }
    }

    /// Whether somebody wants it.
    fn sound(&mut self, heard: &Heard) -> bool {
        let first = Duration::from_secs_f64(heard.first as f64 / f64::from(self.site.rate));
        let block = Block {
            wish: heard.wish,
            first: heard.first,
            at: UNIX_EPOCH + Duration::from_micros(heard.began_us) + first,
            rate: self.site.rate,
            channels: 2,
            samples: &heard.samples,
        };
        let place = heard.at.place.to_string();
        self.desk.sound(&heard.at.strip, &place, &block)
    }

    /// The status first, here and in [`tell`](Self::tell): whoever hears something at a
    /// surface and looks there has to find it.
    fn look_at_plugins(&mut self) {
        let (mut past, mut unset) = (self.out.clone(), BTreeSet::new());
        let mut looks = Vec::new();
        for look in self.plugins.iter_mut().flat_map(Plugins::look) {
            for event in &look.events {
                tracing::warn!(strip = look.strip, %event, "the plug-ins");
            }
            unset.extend((look.unset.iter()).map(|unset| format!("{}: {unset}", look.strip)));
            let state = match look.state {
                State::Runs => DeviceState::Runs,
                State::Starts => DeviceState::Starts,
                State::PassedBy(why) => DeviceState::PassedBy(why),
            };
            if state != DeviceState::Runs {
                past.insert(look.strip.to_owned());
            }
            looks.push((look.strip, look.devices, state));
        }
        self.status.send_if_modified(|status| {
            let now = (past, unset);
            let before = (
                std::mem::take(&mut status.passed_by),
                std::mem::take(&mut status.unset),
            );
            let is_new = before != now;
            (status.passed_by, status.unset) = now;
            is_new
        });
        for (strip, devices, state) in looks {
            self.desk.now(strip, |now| {
                for id in devices {
                    if let Some(device) = now.devices.get_mut(id) {
                        device.state = state.clone();
                    }
                }
            });
        }
    }
}

/// What a plug-in says, if it does so within [`ASKS`]. One that hangs is left alone.
fn in_time<T: Send + 'static>(asks: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (to, said) = mpsc::channel();
    std::thread::spawn(move || drop(to.send(asks())));
    said.recv_timeout(ASKS).ok()
}

/// Two chains of a strip may have the same name.
fn broken(all: &[(String, u64)]) -> BTreeMap<String, u64> {
    let mut sum = BTreeMap::new();
    for (name, blocks) in all {
        *sum.entry(name.clone()).or_default() += blocks;
    }
    sum
}

/// Ends those that end by now, and says whether one is still there.
fn is_any_there(stuck: &mut Vec<Sound>) -> bool {
    let end = after(ENDS);
    for sound in &mut *stuck {
        sound.kill();
    }
    loop {
        stuck.retain_mut(Sound::is_there);
        if stuck.is_empty() || is_due(end) {
            return !stuck.is_empty();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn off() -> DeviceState {
    DeviceState::PassedBy(because::OFF.into())
}

/// When it is started again, if it was started then.
fn comes(since: Instant) -> Child {
    let wait = if is_due(since + LIVED) {
        Duration::ZERO
    } else {
        AGAIN
    };
    Child::Comes(after(wait))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use std::net::SocketAddr;
    use std::path::Path;

    use tokio::time::timeout;
    use wstack_mixer::follow::{Live, Surface};
    use wstack_mixer::serve::Keys;
    use wstack_mixer::{Rule, Use, What as ToWhat, Wish, Wishes};

    use super::*;

    const LONG: Duration = Duration::from_secs(10);

    fn setup(folder: &Path, program: &Path) -> Setup {
        let strips = ["voice", "band"];
        let of = |id| {
            format!("[[strip]]\nid = \"{id}\"\nname = \"{id}\"\nkind = \"input\"\ncard = [1]\n")
        };
        let set_up = "name = \"Test\"\nrate = 48000\nblock = 256\n".to_owned();
        std::fs::write(folder.join("hall.toml"), set_up + &strips.map(of).concat()).unwrap();
        let of = |id| {
            format!(r#""{id}":{{"trim_db":0,"pan":0,"fader_db":0,"muted":false,"devices":{{}}}}"#)
        };
        let settings = format!(r#"{{"strips":{{{}}}}}"#, strips.map(of).join(","));
        std::fs::write(folder.join("settings.json"), settings).unwrap();
        std::fs::write(folder.join("on.json"), "true\n").unwrap();
        Setup {
            program: program.to_owned(),
            set_up: folder.join("hall.toml"),
            settings: folder.join("settings.json"),
            on: folder.join("on.json"),
            plugins: Vec::new(),
            card: mm_sound::Card::Clock {
                hears: 0.5,
                opens_ms: 0,
            },
            machine: folder.join("machine.json"),
            log: Some(folder.to_owned()),
        }
    }

    fn replace_in(file: &Path, from: &str, to: &str) {
        let text = std::fs::read_to_string(file).unwrap();
        assert!(text.contains(from), "{text}");
        std::fs::write(file, text.replacen(from, to, 1)).unwrap();
    }

    /// The same with a plug-in in the voice.
    fn with_eq(folder: &Path, program: &Path) -> Setup {
        let mut setup = setup(folder, program);
        let file = astack_testplug::install(folder).unwrap();
        setup.plugins = vec![("astack-testplug".into(), file)];
        let eq =
            "card = [1]\ndevices = [{ id = \"eq\", plugin = \"astack-testplug\", without_db = 0 }]";
        replace_in(&setup.set_up, "card = [1]", eq);
        let eq = r#""devices":{"eq":{"on":true,"values":{"plugin":"AAAA"}}}"#;
        replace_in(&setup.settings, r#""devices":{}"#, eq);
        setup
    }

    /// The same with dfb in the voice, which hears the band in the hall.
    fn with_dfb(folder: &Path, program: &Path) -> Setup {
        let setup = setup(folder, program);
        let dfb = "card = [1]\ndevices = [{ id = \"dfb\", own = \"dfb\", \
                   key = \"band@after-mute\", without_db = -12 }]";
        replace_in(&setup.set_up, "card = [1]", dfb);
        let dfb = r#""devices":{"dfb":{"on":true,"values":{"dfb":{"pa_after_ms":5,
            "quieter_there":false}}}}"#;
        replace_in(&setup.settings, r#""devices":{}"#, dfb);
        setup
    }

    /// The same with a strip that a surface can play into.
    fn with_song(folder: &Path, program: &Path) -> Setup {
        let setup = setup(folder, program);
        let song =
            "[[strip]]\nid = \"song\"\nname = \"S\"\nkind = \"input\"\nplayer = true\n\n[[strip]]";
        replace_in(&setup.set_up, "[[strip]]", song);
        let song =
            r#"{"song":{"trim_db":0,"pan":0,"fader_db":0,"muted":false,"devices":{}},"voice""#;
        replace_in(&setup.settings, r#"{"voice""#, song);
        setup
    }

    fn song(set_up: u64) -> wstack_mixer::Play {
        wstack_mixer::Play {
            set_up,
            strip: "song".into(),
            by: "test".into(),
            rate: 48_000,
            channels: 2,
        }
    }

    /// A surface that sees the mixer already.
    async fn surface(desk: &Desk) -> Surface {
        listener(desk).await.0
    }

    /// One that can listen too, as long as it has the second of the two.
    async fn listener(desk: &Desk) -> (Surface, tokio::sync::mpsc::Receiver<Live>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let key = "a-key-that-may-do-everything";
        let keys = Keys::new(key.into(), None).unwrap();
        let router = desk.router(keys, &[], axum::Router::new());
        let service = router.into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, service).await });
        let (surface, live) = Surface::open(&address, key, "test").unwrap();
        let mut seen = surface.seen();
        let there = seen.wait_for(|seen| seen.state.is_some());
        drop(timeout(LONG, there).await.unwrap().unwrap());
        (surface, live)
    }

    #[tokio::test]
    async fn a_command_nobody_waits_for_any_more_is_not_done() {
        let folder = tempfile::tempdir().unwrap();
        let (mut server, mut jobs, _queue) =
            Server::new(setup(folder.path(), Path::new(""))).unwrap();
        let surface = surface(&server.desk).await;
        let list = server.list;
        let set = |is_muted| {
            let write = Write {
                strip: "voice".into(),
                what: ToWhat::Mute(is_muted),
            };
            surface.set(list, "test", Rule::All, vec![write])
        };
        let none = Child::Comes(Instant::now());
        // The list comes first.
        let listed = timeout(LONG, jobs.recv()).await.unwrap();
        assert!(matches!(listed, Some(Job::List(_))), "{listed:?}");
        let (answer, ()) = tokio::join!(set(true), async {
            server.work(jobs.recv().await.unwrap(), &none);
        });
        assert!(answer.is_ok() && server.settings.strips["voice"].muted);
        // The mixer does not answer until the surface is told so.
        assert!(timeout(LONG, set(false)).await.unwrap().is_err());
        let late = timeout(LONG, jobs.recv()).await.unwrap().unwrap();
        server.work(late, &none);
        assert!(server.settings.strips["voice"].muted);
    }

    #[tokio::test]
    async fn a_step_that_cannot_be_is_not_done_at_all() {
        let folder = tempfile::tempdir().unwrap();
        let (mut server, mut jobs, _queue) =
            Server::new(setup(folder.path(), Path::new(""))).unwrap();
        let surface = surface(&server.desk).await;
        let listed = timeout(LONG, jobs.recv()).await.unwrap();
        assert!(matches!(listed, Some(Job::List(_))), "{listed:?}");
        // The list has it, and the settings do not: no surface can bring that about.
        server.settings.strips.remove("band");
        let before = server.settings.clone();
        let writes = ["voice", "band"].map(|strip| Write {
            strip: strip.into(),
            what: ToWhat::Mute(true),
        });
        let none = Child::Comes(Instant::now());
        for rule in [Rule::All, Rule::Each] {
            let (answer, ()) = tokio::join!(
                surface.set(server.list, "test", rule, writes.to_vec()),
                async { server.work(jobs.recv().await.unwrap(), &none) }
            );
            assert!(answer.is_err(), "{rule:?}: {answer:?}");
            assert_eq!(server.settings, before, "{rule:?}");
        }
    }

    #[tokio::test]
    async fn what_is_played_goes_on_to_the_sound_when_it_is_time() {
        let folder = tempfile::tempdir().unwrap();
        let setup = with_song(folder.path(), Path::new(""));
        let (server, mut jobs, _queue) = Server::new(setup).unwrap();
        let surface = surface(&server.desk).await;
        let mut plays = Plays::default();
        let began = Instant::now();
        assert_eq!(plays.due(), None);
        let (playing, ()) = tokio::join!(surface.play(song(server.list), 0), async {
            let job = loop {
                let job = timeout(LONG, jobs.recv()).await.unwrap();
                if let Some(Job::Play(job)) = job {
                    break job;
                }
            };
            let word = plays.begin(job, began);
            assert!(matches!(word, ToSound::Play { strip, play: 1 } if strip == "song"));
        });
        assert_eq!(plays.due(), Some(began));
        assert!(plays.step(began).is_empty());
        assert_eq!(plays.due(), Some(began + Duration::from_millis(20)));
        let mut playing = playing.unwrap();
        // As much as it begins with, and no more.
        playing.send(&[0.5; 9600]).await.unwrap();
        // Until it has come. It is not looked at before it is time.
        for nth in 1.. {
            tokio::time::sleep(Duration::from_millis(5)).await;
            let now = began + Duration::from_millis(20) * nth;
            assert!(plays.step(now - Duration::from_millis(1)).is_empty());
            let words = plays.step(now);
            if let [ToSound::Feed { strip, samples }] = &words[..] {
                assert_eq!((strip.as_str(), samples.len()), ("song", 9600));
                break;
            }
            assert!(nth < 2000, "it does not come");
        }
        assert!(matches!(&plays.fail("gone")[..], [ToSound::Stop { .. }]));
        assert_eq!(plays.due(), None);
    }

    /// It says nothing. What is said to it comes into `heard` in the folder.
    #[cfg(unix)]
    const QUIET: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/quiet.sh");

    /// One of them may hang.
    #[cfg(unix)]
    #[test]
    fn plug_ins_are_waited_for_and_not_for_ever() {
        let folder = tempfile::tempdir().unwrap();
        let hangs = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/hangs.sh");
        let setup = with_eq(folder.path(), Path::new(hangs));
        let (mut server, _jobs, _queue) = Server::new(setup).unwrap();
        for _ in 0..2 {
            let at = server.doors().unwrap_err();
            assert!(at <= after(SOON));
            assert!(!is_due(server.patience) && server.patience <= after(PATIENCE));
        }
        let now = server.status.borrow().clone();
        assert_eq!(now.because.unwrap(), because::LOADS);
        assert_eq!(now.passed_by, ["voice".into()].into());
        server.patience = Instant::now();
        assert_eq!(server.doors().unwrap().len(), 1);
        // Whoever follows it hears of what is new only.
        let status = server.status.subscribe();
        server.look_at_plugins();
        assert!(!status.has_changed().unwrap());
        server.switch(false, &mut Child::Waits).unwrap();
        assert!(status.borrow().passed_by.is_empty());
        // The next time they have as long again.
        assert!(server.doors().is_err() && !is_due(server.patience));
    }

    #[cfg(unix)]
    #[test]
    fn a_sound_is_not_ended_for_a_server_that_stood_still() {
        let folder = tempfile::tempdir().unwrap();
        let setup = setup(folder.path(), Path::new(QUIET));
        let (mut server, _jobs, queue) = Server::new(setup).unwrap();
        let mut child = Child::Comes(Instant::now());
        let end = Instant::now() + LONG;
        while !matches!(child, Child::Runs { .. }) {
            assert!(Instant::now() < end && server.turn(&mut child, &queue));
        }
        // It is long ago that it had to say something, and it did.
        let stood_still = |child: &mut Child| match child {
            Child::Runs { speaks, .. } => *speaks = Instant::now(),
            _ => panic!("it does not run"),
        };
        let said = Event::Said(1, FromSound::Levels(Vec::new()));
        server.events.send(said).unwrap();
        assert!(server.turn(&mut child, &queue));
        stood_still(&mut child);
        let said = Event::Said(1, FromSound::Levels(Vec::new()));
        server.events.send(said).unwrap();
        assert!(server.turn(&mut child, &queue));
        let Child::Runs { speaks, .. } = &child else {
            panic!("it was ended")
        };
        assert!(!is_due(*speaks) && *speaks <= after(SILENT));
        // And what it said may come a little later yet.
        stood_still(&mut child);
        assert!(server.turn(&mut child, &queue));
        let said = Event::Said(1, FromSound::Levels(Vec::new()));
        server.events.send(said).unwrap();
        assert!(server.turn(&mut child, &queue));
        // But not much later.
        stood_still(&mut child);
        let (began, mut turns) = (Instant::now(), 0);
        while matches!(child, Child::Runs { .. }) {
            assert!(server.turn(&mut child, &queue));
            turns += 1;
        }
        assert!(began.elapsed() >= LATE && began.elapsed() < SILENT);
        assert!(turns > 1);
        assert_eq!(lock(&server.child).process, None);
    }

    /// One that says nothing any more and does not end either.
    #[cfg(unix)]
    const HANGS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/stays.sh");

    #[cfg(unix)]
    #[test]
    fn whoever_ends_it_or_switches_it_off_leaves_no_sound_behind() {
        for is_switched in [false, true] {
            let folder = tempfile::tempdir().unwrap();
            let setup = setup(folder.path(), Path::new(HANGS));
            let (server, _jobs, queue) = Server::new(setup).unwrap();
            let (events, child) = (server.events.clone(), Arc::clone(&server.child));
            let thread = std::thread::spawn(move || server.run(&queue));
            let end = Instant::now() + LONG;
            // Until it is heard no more. It is there yet, with the card.
            while lock(&child).starts == 0 || lock(&child).process.is_some() {
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(1));
            }
            let first = std::fs::read_to_string(folder.path().join("process"));
            let process = format!("/proc/{}", first.unwrap().trim());
            assert!(Path::new(&process).exists());
            if is_switched {
                let (done, is_done) = oneshot::channel();
                events.send(Event::Switch(false, done)).unwrap();
                assert_eq!(is_done.blocking_recv().unwrap(), Ok(()));
                assert!(!Path::new(&process).exists());
            }
            events.send(Event::End).unwrap();
            thread.join().unwrap();
            assert!(!Path::new(&process).exists());
            assert_eq!(lock(&child).starts, 1);
        }
    }

    /// The card is not free then, and another program would not get it.
    #[cfg(unix)]
    #[test]
    fn it_is_not_off_as_long_as_a_sound_is_there() {
        for is_started_again in [false, true] {
            let folder = tempfile::tempdir().unwrap();
            let setup = setup(folder.path(), Path::new(HANGS));
            let (mut server, _jobs, queue) = Server::new(setup).unwrap();
            let mut child = server.begin();
            let Child::Runs { sound, .. } = &mut child else {
                panic!("it does not run")
            };
            let process = format!("/proc/{}", sound.id());
            // A driver holds it.
            sound.kills = |_| Ok(());
            if is_started_again {
                server.end(&mut child);
                let end = Instant::now() + LONG;
                while server.starts < 2 {
                    assert!(server.turn(&mut child, &queue) && Instant::now() < end);
                }
            }
            let why = server.switch(false, &mut child).unwrap_err();
            assert_eq!(why, because::STUCK);
            let status = server.status.borrow().clone();
            assert!(!status.on && status.because.unwrap() == why);
            assert!(Path::new(&process).exists());
            // Whoever asks again is not told otherwise, until it is so.
            assert!(server.switch(false, &mut child).is_err());
            for sound in &mut server.stuck {
                sound.kills = std::process::Child::kill;
            }
            assert_eq!(server.switch(false, &mut child), Ok(()));
            assert!(!Path::new(&process).exists());
            assert_eq!(
                server.status.borrow().because.as_deref(),
                Some(because::OFF)
            );
        }
    }

    /// The card is wanted by another program.
    #[test]
    fn off_does_not_wait_for_a_disk_that_stands_still() {
        let folder = tempfile::tempdir().unwrap();
        let setup = setup(folder.path(), Path::new("none"));
        let (keep, ..) = crate::open(&setup.settings).unwrap();
        let (switch, _) = Switch::open(setup.on.clone()).unwrap();
        let (mut server, _jobs, _queue) = Server::new(setup).unwrap();
        let (goes, stands) = mpsc::channel::<()>();
        let tells = server.status.clone();
        let tell = move |why| {
            let _ = stands.recv_timeout(LONG);
            tells.send_modify(|status| status.unsaved = why);
        };
        server.kept = Kept::new(keep, switch, tell).unwrap();
        let began = Instant::now();
        assert_eq!(server.switch(false, &mut Child::Waits), Ok(()));
        assert!(began.elapsed() < LONG / 2);
        let unsaved = || server.status.borrow().unsaved.clone();
        assert!(unsaved().unwrap().contains("the disk"));
        // It is told when it goes on.
        drop(goes);
        let end = Instant::now() + LONG;
        while unsaved().is_some() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn nobody_waits_for_a_sound_that_does_not_end() {
        let folder = tempfile::tempdir().unwrap();
        let setup = setup(folder.path(), Path::new(HANGS));
        let (mut server, _jobs, queue) = Server::new(setup).unwrap();
        let mut child = Child::Comes(Instant::now());
        let (began, mut longest) = (Instant::now(), Duration::ZERO);
        while server.starts < 2 {
            let turn = Instant::now();
            assert!(server.turn(&mut child, &queue));
            longest = longest.max(turn.elapsed());
            assert!(began.elapsed() < LONG);
        }
        assert!(longest < 2 * LOOK, "{longest:?}");
        // The card may be in use until the first one is gone, so the second one waited.
        assert!(began.elapsed() >= crate::sound::ENDS);
    }

    #[test]
    fn only_one_that_ends_soon_is_waited_with() {
        let comes = |ago| match comes(Instant::now().checked_sub(ago).unwrap()) {
            Child::Comes(at) => is_due(at),
            _ => panic!("it does not come"),
        };
        assert!(comes(LIVED) && !comes(Duration::ZERO));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn what_one_says_that_was_ended_already_counts_no_more() {
        let folder = tempfile::tempdir().unwrap();
        let setup = setup(folder.path(), Path::new(QUIET));
        let (server, mut jobs, queue) = Server::new(setup).unwrap();
        let (events, child) = (server.events.clone(), Arc::clone(&server.child));
        let (surface, list) = (surface(&server.desk).await, server.list);
        let mut seen = surface.seen();
        let mut status = server.status.subscribe();
        let thread = std::thread::spawn(move || server.run(&queue));
        let asked = events.clone();
        tokio::spawn(async move {
            while let Some(job) = jobs.recv().await {
                asked.send(Event::Job(job)).unwrap();
            }
        });
        let until = |process: bool, starts| {
            let end = Instant::now() + LONG;
            loop {
                let child = *lock(&child);
                if child.process.is_some() == process && child.starts == starts {
                    return;
                }
                assert!(Instant::now() < end, "{child:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        until(true, 1);
        // All that is set in one step is said in one word, so it is heard at once.
        let writes = [ToWhat::Mute(true), ToWhat::Pan(0.5)].map(|what| Write {
            strip: "voice".into(),
            what,
        });
        let done = surface.set(list, "test", Rule::All, writes.into()).await;
        assert!(done.is_ok());
        let heard = folder.path().join("heard");
        let end = Instant::now() + LONG;
        let words = loop {
            // Its program makes the file, and may not have come to that.
            let words = std::fs::read_to_string(&heard).unwrap_or_default();
            if words.lines().count() == 3 {
                break words;
            }
            assert!(Instant::now() < end, "{words}");
            std::thread::sleep(Duration::from_millis(5));
        };
        let word = serde_json::from_str(words.lines().last().unwrap()).unwrap();
        assert!(matches!(word, ToSound::Change(changes) if changes.len() == 2));
        events.send(Event::Ended(0)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        until(true, 1);
        let plays = || {
            let now = mm_sound::Now {
                plays: true,
                ..mm_sound::Now::default()
            };
            events.send(Event::Said(1, FromSound::Now(now))).unwrap();
        };
        plays();
        let counts = timeout(LONG, status.wait_for(|status| status.counts.is_some()));
        assert_eq!(counts.await.unwrap().unwrap().crashes, 0);
        let is_ready = |ready| {
            move |seen: &wstack_mixer::follow::Seen| {
                seen.state.as_ref().is_some_and(|s| s.mixer.ready == ready)
            }
        };
        drop(
            timeout(LONG, seen.wait_for(is_ready(true)))
                .await
                .unwrap()
                .unwrap(),
        );
        // One that ended soon after its start comes again only after a while.
        events.send(Event::Ended(1)).unwrap();
        until(false, 1);
        drop(
            timeout(LONG, seen.wait_for(is_ready(false)))
                .await
                .unwrap()
                .unwrap(),
        );
        plays();
        let ready = seen.wait_for(is_ready(true));
        assert!(timeout(Duration::from_millis(300), ready).await.is_err());
        until(true, 2);
        // Nobody counts for the one that comes.
        let status = status.borrow().clone();
        assert_eq!((status.crashes, status.counts), (1, None));
        events.send(Event::End).unwrap();
        thread.join().unwrap();
    }

    #[tokio::test]
    async fn whoever_comes_hears_nothing_of_a_count_that_is_over() {
        let folder = tempfile::tempdir().unwrap();
        let (mut server, mut jobs, _queue) =
            Server::new(setup(folder.path(), Path::new(""))).unwrap();
        let (surface, _live) = listener(&server.desk).await;
        let listed = timeout(LONG, jobs.recv()).await.unwrap();
        assert!(matches!(listed, Some(Job::List(_))), "{listed:?}");
        // What the sound makes for a place that is wanted, when it is here.
        let heard = |wanted: &[Wanted], strip: &str| {
            let wanted = wanted.iter().find(|wanted| wanted.at.strip == strip);
            let wanted = wanted.unwrap().clone();
            Heard {
                at: wanted.at,
                wish: wanted.wish,
                first: 0,
                began_us: 0,
                samples: vec![0.0; 2],
            }
        };
        let mut first = Vec::new();
        for strips in [vec!["voice", "band"], vec!["band"], vec!["voice", "band"]] {
            let sound = strips.into_iter().map(|strip| Wish {
                strip: strip.into(),
                place: "in".into(),
                to: Use::Recording,
            });
            surface.wish(Wishes {
                sound: sound.collect(),
                ..Wishes::default()
            });
            let job = timeout(LONG, jobs.recv()).await.unwrap().unwrap();
            assert!(matches!(job, Job::Wanted(_)), "{job:?}");
            // The voice is wanted again, and the sound does not know it yet.
            if !first.is_empty() {
                assert!(!server.sound(&heard(&first, "voice")));
            }
            server.work(job, &Child::Waits);
            if first.is_empty() {
                first.clone_from(&server.wanted);
                assert!(server.sound(&heard(&first, "voice")));
            }
            // Nobody stopped listening to it.
            assert!(server.sound(&heard(&first, "band")));
        }
        assert!(!server.sound(&heard(&first, "voice")));
        let now = server.wanted.clone();
        assert!(server.sound(&heard(&now, "voice")));
    }

    /// With its plug-ins, which never run.
    fn loaded(setup: &Setup) -> (Server, Editor) {
        let (mut server, _jobs, _queue) = Server::new(setup.clone()).unwrap();
        // That they cannot run may be known already, or not yet.
        drop(server.doors());
        let eq = editor(&server);
        (server, eq)
    }

    fn editor(server: &Server) -> Editor {
        let (strip, device) = ("voice".into(), "eq".into());
        let eq = server.editor(Which { strip, device });
        eq.unwrap_or_else(|_| panic!("there is none"))
    }

    #[test]
    fn what_is_turned_in_a_window_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let setup = with_eq(folder.path(), Path::new("none"));
        let text = || std::fs::read_to_string(&setup.settings).unwrap();
        let state = |bytes: &[u8]| Ok(Some(PluginState(bytes.to_vec())));
        let written = text();
        let (mut server, eq) = loaded(&setup);
        let before = server.settings.clone();
        // Nobody opened it, and it has nothing to say.
        server.turned(&eq, state(b"turned"), true);
        for saved in [Ok(None), state(&[0; 3])] {
            server.opened = Some((eq.clone(), 1));
            server.turned(&eq, saved, true);
            assert!(server.opened.is_none());
        }
        assert_eq!(server.settings, before);
        // It is written by the time the server is gone.
        drop(server);
        assert_eq!(text(), written);

        let (mut server, eq) = loaded(&setup);
        server.opened = Some((eq.clone(), 1));
        server.turned(&eq, state(b"turned"), true);
        let after = server.settings.clone();
        let eq = &after.strips["voice"].devices["eq"];
        let wanted = Values::Plugin(PluginState(b"turned".to_vec()));
        assert_eq!((eq.on, &eq.values), (true, &wanted));
        drop(server);
        assert_eq!(loaded(&setup).0.settings, after);
    }

    #[test]
    fn what_is_turned_is_kept_while_the_window_is_open() {
        let folder = tempfile::tempdir().unwrap();
        let setup = with_eq(folder.path(), Path::new("none"));
        let (mut server, eq) = loaded(&setup);
        server.opened = Some((eq.clone(), 1));
        let (events, queue) = mpsc::channel();
        let turn = |server: &mut Server, saved| {
            let (of, is_over) = (eq.clone(), false);
            events.send(Event::Turned { of, saved, is_over }).unwrap();
            assert!(server.turn(&mut Child::Waits, &queue));
            assert!(server.opened == Some((eq.clone(), 1)));
            assert!(server.status.borrow().unasked.is_empty());
            server.settings.strips["voice"].devices["eq"].values.clone()
        };
        for turned in [b"once", b"more"] {
            let wanted = PluginState(turned.to_vec());
            let is = turn(&mut server, Ok(Some(wanted.clone())));
            assert_eq!(is, Values::Plugin(wanted));
        }
        // While a dialog is open nothing is lost yet.
        for error in [HostError::Busy, HostError::Down] {
            let is = turn(&mut server, Err(error));
            assert_eq!(is, Values::Plugin(PluginState(b"more".to_vec())));
        }
        let after = server.settings.clone();
        // It may be open still when the window is over.
        server.turned(&eq, Err(HostError::Busy), true);
        assert!(server.opened.is_none());
        assert_eq!(server.status.borrow().unasked.len(), 1);
        assert_eq!(server.settings, after);
        drop(server);
        assert_eq!(loaded(&setup).0.settings, after);
    }

    #[test]
    fn a_window_of_plug_ins_that_were_ended_says_nothing_of_the_new_ones() {
        let folder = tempfile::tempdir().unwrap();
        let setup = with_eq(folder.path(), Path::new("none"));
        let (mut server, old) = loaded(&setup);
        let before = server.settings.clone();
        server.plugins = None;
        drop(server.doors());
        let new = editor(&server);
        server.opened = Some((new.clone(), 1));
        server.turned(&old, Ok(Some(PluginState(b"old".to_vec()))), true);
        assert_eq!(server.settings, before);
        assert!(server.opened.as_ref().is_some_and(|(is, _)| *is == new));
        // Nor is one open that came up while they were ended.
        let (events, queue) = mpsc::channel();
        for (of, process) in [(new.clone(), Some(7)), (old, None)] {
            server.opened = None;
            events.send(Event::Opened(of, 7)).unwrap();
            assert!(server.turn(&mut Child::Waits, &queue));
            assert_eq!(server.opened.as_ref().map(|(_, is)| *is), process);
        }
    }

    #[test]
    fn a_plug_in_whose_window_is_open_is_asked_before_it_is_ended() {
        let folder = tempfile::tempdir().unwrap();
        let setup = with_eq(folder.path(), Path::new("none"));
        let (mut server, eq) = loaded(&setup);
        let unasked = |server: &Server| server.status.borrow().unasked.clone();
        // Nobody has to be.
        server.switch(false, &mut Child::Waits).unwrap();
        assert!(unasked(&server).is_empty());
        // This one does not run, so whoever looks is told that.
        server.switch(true, &mut Child::Waits).unwrap();
        server.opened = Some((eq.clone(), 1));
        server.switch(false, &mut Child::Waits).unwrap();
        assert!(server.opened.is_none());
        assert_eq!(unasked(&server), ["voice: eq".to_owned()].into());
        // Until it is known again.
        server.opened = Some((eq.clone(), 1));
        server.turned(&eq, Ok(Some(PluginState(vec![1]))), true);
        assert!(unasked(&server).is_empty());

        let status = server.status.subscribe();
        // Nobody can want anything any more.
        let (_, queue) = mpsc::channel();
        server.opened = Some((eq, 1));
        server.run(&queue);
        assert_eq!(status.borrow().unasked.len(), 1);
    }

    /// The sound says it once a second, and it is told again when it is over.
    #[test]
    fn what_dfb_does_is_told_to_surfaces() {
        let folder = tempfile::tempdir().unwrap();
        let (mut server, _jobs, _queue) =
            Server::new(with_dfb(folder.path(), Path::new("none"))).unwrap();
        let dfb = |server: &Server| {
            let state = server.desk.state();
            let device = state.at["voice"].devices["dfb"].clone();
            let takes = device.values.get(desk::TAKES).cloned();
            (device.state, device.does, takes)
        };
        // The desk knows from the list that there is one.
        assert_eq!(
            dfb(&server),
            (DeviceState::Starts, None, Some(Value::Unknown))
        );
        let told = |past: Option<&str>, is_out| FromSound::Filters {
            all: vec![Filtered {
                strip: "voice".into(),
                device: "dfb".into(),
                does: "knows".into(),
                takes_db: 6.04,
                past: past.map(str::to_owned),
                is_out,
            }],
            unused: is_out.then(|| "it is none".to_owned()),
        };
        let past = |why: &str| DeviceState::PassedBy(why.into());
        for (why, is_out, state) in [
            (None, false, DeviceState::Runs),
            (Some("it was late"), false, past("it was late")),
            (
                Some("it does not keep up"),
                true,
                past("it does not keep up"),
            ),
            (None, false, DeviceState::Runs),
        ] {
            server.heard(told(why, is_out), &Child::Waits);
            let (does, takes) = match why {
                None => (Some("knows".to_owned()), Value::is(6.0)),
                Some(_) => (None, Value::Unknown),
            };
            assert_eq!(dfb(&server), (state, does, Some(takes)));
            // One that was late for a block is there again already.
            let status = server.status.borrow().clone();
            assert_eq!(status.passed_by.contains("voice"), is_out, "{why:?}");
            let unused = is_out.then(|| "it is none".to_owned());
            assert_eq!(status.unused_network, unused);
        }
        for why in [Some("it broke down"), None] {
            server.heard(told(why, why.is_some()), &Child::Waits);
            server.status.send_modify(|status| status.on = true);
            server.switch(false, &mut Child::Waits).unwrap();
            assert_eq!(dfb(&server), (off(), None, Some(Value::Unknown)));
            let status = server.status.borrow().clone();
            assert!(status.passed_by.is_empty() && status.unused_network.is_none());
        }
    }

    /// Whoever ends the mixer may have 5 seconds.
    #[test]
    fn a_plug_in_that_says_nothing_is_not_waited_for_long() {
        assert_eq!(in_time(|| 7), Some(7));
        let (until, over) = mpsc::channel::<()>();
        let asked = Instant::now();
        assert!(in_time(move || over.recv().is_ok()).is_none());
        assert!(asked.elapsed() < Duration::from_secs(4));
        drop(until);
    }

    #[test]
    fn what_the_sound_counts_is_in_the_status() {
        let folder = tempfile::tempdir().unwrap();
        let (mut server, _jobs, _queue) =
            Server::new(setup(folder.path(), Path::new("none"))).unwrap();
        assert_eq!(server.status.borrow().counts, None);
        let now = mm_sound::Now {
            plays: true,
            because: None,
            late: 3,
            overloads: 4,
            resets: 5,
            longest_us: 6,
            broken: [("voice", 4), ("band", 1), ("voice", 2)]
                .map(|(name, blocks)| (name.into(), blocks))
                .into(),
        };
        server.heard(FromSound::Now(now), &Child::Waits);
        let counts = serde_json::to_value(&server.status.borrow().counts).unwrap();
        let wanted = serde_json::json!({
            "late": 3, "overloads": 4, "resets": 5, "longest_us": 6,
            "broken": {"voice": 6, "band": 1},
        });
        assert_eq!(counts, wanted);
    }

    /// Else what was on its way would be heard whenever the card is back.
    #[cfg(unix)]
    #[tokio::test]
    async fn nobody_plays_into_a_sound_that_is_not_heard() {
        let folder = tempfile::tempdir().unwrap();
        let setup = with_song(folder.path(), Path::new(QUIET));
        let (server, mut jobs, queue) = Server::new(setup).unwrap();
        let events = server.events.clone();
        let (surface, list) = (surface(&server.desk).await, server.list);
        let thread = std::thread::spawn(move || server.run(&queue));
        let asked = events.clone();
        tokio::spawn(async move {
            while let Some(job) = jobs.recv().await {
                asked.send(Event::Job(job)).unwrap();
            }
        });
        let stands = |plays, because: Option<&str>| {
            let because = because.map(str::to_owned);
            let now = mm_sound::Now {
                plays,
                because,
                ..mm_sound::Now::default()
            };
            events.send(Event::Said(1, FromSound::Now(now))).unwrap();
        };
        let heard = || std::fs::read_to_string(folder.path().join("heard")).unwrap_or_default();
        let until = async |word: &str| {
            let end = Instant::now() + LONG;
            while !heard().contains(word) {
                assert!(Instant::now() < end, "{word}: {}", heard());
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        until("start").await;
        stands(true, None);
        let mut seen = surface.seen();
        let ready = seen.wait_for(|seen| seen.state.as_ref().is_some_and(|s| s.mixer.ready));
        drop(timeout(LONG, ready).await.unwrap().unwrap());
        let mut playing = surface.play(song(list), 0).await.unwrap();
        playing.send(&[0.5; 9600]).await.unwrap();
        until(r#"{"feed":"#).await;
        stands(false, Some("the card is gone"));
        let mut head = playing.head();
        let ended = head.wait_for(|head| head.end.is_some());
        let end = timeout(LONG, ended).await.unwrap().unwrap().end.clone();
        let gone = wstack_mixer::PlayEnd::Failed("the card is gone".into());
        assert_eq!(end, Some(gone));
        until(r#"{"stop":{"strip":"song"}}"#).await;
        events.send(Event::End).unwrap();
        thread.join().unwrap();
    }
}
