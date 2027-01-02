//! The plug-ins of the mixer, each chain in a process of its own. One program opens
//! them and keeps them alive, and the one with the sound enters: it may have the
//! driver of a card loaded and must start no process itself.

mod switch;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use astack_host::{
    Direct, DirectChain, Door, Event, Failure, HostError, Keeper, Plugin, Room, RoomError,
    SavedState, Status,
};
use astack_window::Window;
use mm_mix::{Chain, Hosted};
use mm_settings::PluginState;
use mm_site::Site;
use switch::Switches;

/// A chain counts beside the sound, a little later.
const LOOK: Duration = Duration::from_millis(20);
const LOOKS: usize = 250;
/// How often it is looked at the end whether nothing is switched any more.
const ENDS: usize = 100;
const AGAIN: &str = "their process is started again";

/// Why a chain is not there.
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error("where is the plug-in {0}?")]
    NoFile(String),
    #[error("{0}: {1}")]
    NotLoaded(String, String),
    #[error("{0}: {1}")]
    Host(String, HostError),
    #[error("{0}: {1}")]
    Room(String, RoomError),
    #[error("{0}")]
    Thread(std::io::Error),
    #[error("{doors} chains of plug-ins are open, and there are {chains}")]
    Doors { doors: usize, chains: usize },
}

/// Looks after the chains; without it they end.
pub struct Plugins {
    all: Vec<Kept>,
}

struct Kept {
    /// What the chain is called.
    name: String,
    strip: String,
    devices: Vec<String>,
    door: Door,
    keeper: Arc<Keeper>,
    switches: Switches,
    /// The plug-ins that want to know of the strip's mute, each with its setting for that.
    mutes: Vec<(usize, String)>,
    /// What it said since the last look.
    events: Vec<Event>,
    known: Known,
}

/// What is known of a chain from its events.
#[derive(Default)]
struct Known {
    /// Its plug-ins ran once.
    ran: bool,
    /// Why they could not be loaded the last time, as long as they do not run.
    why: Option<String>,
    /// What plug-ins did not take of their switch or of the strip's mute, and why.
    unset: Vec<String>,
}

impl Known {
    fn hear(&mut self, event: &Event) {
        match event {
            Event::Started { .. } | Event::Back { .. } => (self.ran, self.why) = (true, None),
            Event::Failed {
                how: Failure::NotStarted,
                reason,
                ..
            } => self.why = Some(reason.clone()),
            Event::NotSet { .. } => {
                // It may refuse each time anew.
                let unset = event.to_string();
                if !self.unset.contains(&unset) {
                    self.unset.push(unset);
                }
            }
            _ => {}
        }
    }

    fn state(&self, status: &Status, events: &[Event]) -> State {
        match (&self.why, self.ran, passed_by(status, events)) {
            (Some(why), ..) => State::PassedBy(format!("they cannot be loaded: {why}")),
            (None, false, _) => State::Starts,
            (None, true, Some(past)) => State::PassedBy(past.into()),
            (None, true, None) => State::Runs,
        }
    }
}

impl Kept {
    fn hear(&mut self) {
        for event in self.keeper.events() {
            if let Event::Started { .. } = event {
                let plugins = self.keeper.names().join(", ");
                tracing::info!(chain = self.name, plugins, "loaded");
            }
            self.known.hear(&event);
            self.events.push(event);
        }
    }

    /// It waits for nobody: one that does not run gets it when it does.
    fn mute(&self, is_muted: bool) {
        for (place, title) in &self.mutes {
            let set = (self.keeper).set(*place, title.as_str(), f64::from(is_muted));
            if let Err(error) = set {
                let chain = &self.name;
                tracing::error!(chain, place, %error, "it does not know of the mute");
            }
        }
    }
}

/// A plug-in whose window somebody wants. It does not keep the plug-ins.
#[derive(Clone)]
pub struct Editor {
    pub strip: String,
    pub device: String,
    keeper: Weak<Keeper>,
    place: usize,
}

impl Editor {
    /// Opens its window, and closes those of the other plug-ins of its chain. That takes
    /// seconds.
    ///
    /// # Errors
    ///
    /// Fails while the plug-ins do not run or when they were ended meanwhile, for one
    /// without a window, and where there is no desktop. [`HostError::Busy`] when it needs
    /// more than ten seconds, and while one of the chain has a dialog open.
    pub fn open(&self) -> Result<Window, HostError> {
        self.keeper()?.open_window(self.place)
    }

    /// Closes it. While the plug-in has a dialog open, it only goes off the screen.
    ///
    /// # Errors
    ///
    /// Fails while the plug-ins do not run or when they were ended meanwhile.
    pub fn close(&self) -> Result<(), HostError> {
        self.keeper()?.close_window(self.place)
    }

    /// Its settings as they are now in `process`, that of its window. None when it has none
    /// to save. All plug-ins of its chain are asked.
    ///
    /// # Errors
    ///
    /// Fails while the plug-ins do not run or when they were ended meanwhile, and when one
    /// of the chain cannot save or has a dialog open. Also when they run in another process
    /// by now: that one has the settings of before, and knows nothing of what was turned in
    /// the window.
    pub fn save(&self, process: u32) -> Result<Option<PluginState>, HostError> {
        let keeper = self.keeper()?;
        let saved = keeper.save()?.into_iter().nth(self.place).flatten();
        if keeper.status().process != Some(process) {
            return Err(HostError::Down);
        }
        let bytes = saved.map(|saved| saved.as_bytes().to_vec());
        // Nobody could load it with that.
        let bytes = bytes.filter(|bytes| !bytes.is_empty());
        Ok(bytes.map(PluginState))
    }

    fn keeper(&self) -> Result<Arc<Keeper>, HostError> {
        let keeper = self.keeper.upgrade().ok_or(HostError::Down)?;
        // While its plug-ins are loaded an answer would take as long as that.
        (keeper.status().process.is_some())
            .then_some(keeper)
            .ok_or(HostError::Down)
    }
}

impl fmt::Display for Editor {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(to, "{}: {}", self.strip, self.device)
    }
}

impl PartialEq for Editor {
    /// When the plug-ins were loaded again, it is another one of the same name.
    fn eq(&self, other: &Self) -> bool {
        self.keeper.ptr_eq(&other.keeper) && self.place == other.place
    }
}

/// How a chain is.
pub struct Look<'a> {
    pub strip: &'a str,
    pub devices: &'a [String],
    /// What happened since the last look.
    pub events: Vec<Event>,
    /// What its plug-ins did not take of their switch or of the strip's mute, and why, since
    /// they were opened.
    pub unset: &'a [String],
    pub state: State,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Runs,
    /// Its plug-ins are loaded for the first time.
    Starts,
    /// Why the sound went past them since the last look. That may be over already: one
    /// that is started again is back within a second.
    PassedBy(String),
}

/// Starts all chains, and waits for none. One whose plug-ins cannot be loaded, or are not
/// those that the set-up file names, is tried again and again. `files` says where each
/// plug-in is installed, and `program` is one that calls [`astack_host::run_if_helper`]
/// first of all.
///
/// # Errors
///
/// Fails for a plug-in that is nowhere.
pub fn open(
    program: &Path,
    chains: &[Chain],
    files: &[(String, PathBuf)],
    site: &Site,
) -> Result<Plugins, PluginError> {
    let plugin = |plugin: &Hosted| {
        let file = files.iter().find(|(name, _)| *name == plugin.name);
        let (_, file) = file.ok_or_else(|| PluginError::NoFile(plugin.name.clone()))?;
        Ok(Plugin {
            file: file.clone(),
            state: Some(SavedState::new(plugin.state.0.clone())),
        })
    };
    // Of all chains, before the first process is started.
    let plugins = (chains.iter()).map(|chain| chain.plugins.iter().map(plugin).collect());
    let plugins = plugins.collect::<Result<Vec<Vec<Plugin>>, PluginError>>()?;
    let kept = chains
        .iter()
        .zip(plugins)
        .enumerate()
        .map(|(nth, (chain, plugins))| {
            let direct = Direct {
                rate: site.rate,
                frames: site.block,
                key: chain.key,
                room: room(site, nth)
                    .map_err(|error| PluginError::Room(chain.to_string(), error))?,
                off: {
                    let plugins = chain.plugins.iter().enumerate();
                    let off = plugins.filter(|(_, plugin)| !plugin.on);
                    off.map(|(place, _)| place).collect()
                },
                names: (chain.plugins.iter().map(|plugin| plugin.name.clone())).collect(),
                variables: Vec::new(),
            };
            let (door, keeper) = Door::open_at_once(program, &plugins, &direct)
                .map_err(|error| PluginError::Host(chain.to_string(), error))?;
            let keeper = Arc::new(keeper);
            let switches = Switches::new(chain.to_string(), &keeper, &chain.plugins);
            let mutes = chain.plugins.iter().enumerate();
            let mutes = mutes.filter_map(|(place, plugin)| Some((place, plugin.mute.clone()?)));
            let kept = Kept {
                name: chain.to_string(),
                strip: chain.strip.clone(),
                devices: (chain.plugins.iter().map(|plugin| plugin.device.clone())).collect(),
                door,
                keeper,
                switches: switches.map_err(PluginError::Thread)?,
                mutes: mutes.collect(),
                events: Vec::new(),
                known: Known::default(),
            };
            kept.mute(chain.is_muted);
            Ok(kept)
        });
    Ok(Plugins {
        all: kept.collect::<Result<_, _>>()?,
    })
}

/// Where a chain is computed.
fn room(site: &Site, nth: usize) -> Result<Room, RoomError> {
    let processors = site.processors.iter().cycle().nth(nth);
    Room::new(processors.map(Vec::as_slice), None)
}

/// Takes the sound's place in the chains that another program opened, one door for
/// each, in their order.
///
/// # Errors
///
/// Fails when they are not as many, and for a door behind which somebody else is.
pub fn enter(chains: &[Chain], doors: &[Door]) -> Result<Vec<DirectChain>, PluginError> {
    let (doors, chains) = match (doors.len(), chains.len()) {
        (open, needed) if open == needed => (doors, chains),
        (doors, chains) => return Err(PluginError::Doors { doors, chains }),
    };
    let inside = chains.iter().zip(doors).map(|(chain, door)| {
        let mut inside = DirectChain::enter(door)
            .map_err(|error| PluginError::Host(chain.to_string(), error))?;
        inside.stand_in_at(astack_core::setting::gain(chain.without_db));
        Ok(inside)
    });
    inside.collect()
}

impl Plugins {
    #[must_use]
    pub fn doors(&self) -> Vec<Door> {
        self.all.iter().map(|kept| kept.door.clone()).collect()
    }

    /// Whether every chain has run, or is known not to.
    pub fn are_known(&mut self) -> bool {
        self.all.iter_mut().for_each(Kept::hear);
        (self.all.iter()).all(|kept| kept.known.ran || kept.known.why.is_some())
    }

    /// Waits until all chains run.
    ///
    /// # Errors
    ///
    /// Fails as soon as the plug-ins of one cannot be loaded.
    pub fn wait(&mut self) -> Result<(), PluginError> {
        loop {
            let is_over = self.are_known();
            let why =
                (self.all.iter()).find_map(|kept| Some((&kept.name, kept.known.why.as_ref()?)));
            if let Some((chain, why)) = why {
                return Err(PluginError::NotLoaded(chain.clone(), why.clone()));
            }
            if is_over {
                return Ok(());
            }
            std::thread::sleep(LOOK);
        }
    }

    /// Of each chain its strip, and the plug-ins that run as they call themselves.
    pub fn names(&self) -> impl Iterator<Item = (&str, &[String])> {
        (self.all.iter()).map(|kept| (kept.strip.as_str(), kept.keeper.names()))
    }

    /// Whether a plug-in is heard from now on. It goes on working while it is not, unless it
    /// has a setting for that.
    /// `false` when there is none with this id.
    pub fn switch(&self, strip: &str, device: &str, on: bool) -> bool {
        let found = self.find(strip, device);
        found.is_some_and(|(kept, place)| kept.switches.switch(place, on))
    }

    /// Tells it to the plug-ins of a strip that want to know.
    pub fn mute(&self, strip: &str, is_muted: bool) {
        let of = self.all.iter().filter(|kept| kept.strip == strip);
        of.for_each(|kept| kept.mute(is_muted));
    }

    /// `None` when there is none with this id.
    #[must_use]
    pub fn editor(&self, strip: &str, device: &str) -> Option<Editor> {
        let (kept, place) = self.find(strip, device)?;
        Some(Editor {
            strip: strip.to_owned(),
            device: device.to_owned(),
            keeper: Arc::downgrade(&kept.keeper),
            place,
        })
    }

    /// The chain with this plug-in, and which one of it that is.
    fn find(&self, strip: &str, device: &str) -> Option<(&Kept, usize)> {
        let mut of = self.all.iter().filter(|kept| kept.strip == strip);
        of.find_map(|kept| {
            let place = kept.devices.iter().position(|id| id == device)?;
            Some((kept, place))
        })
    }

    /// What became of each chain since the last call.
    pub fn look(&mut self) -> impl Iterator<Item = Look<'_>> {
        self.all.iter_mut().map(|kept| {
            kept.hear();
            let events = std::mem::take(&mut kept.events);
            Look {
                strip: &kept.strip,
                devices: &kept.devices,
                state: kept.known.state(&kept.keeper.status(), &events),
                unset: &kept.known.unset,
                events,
            }
        })
    }

    /// The chains through which not every one of `blocks` went, and what plug-ins did not
    /// take.
    #[must_use]
    pub fn problems(&mut self, blocks: u64) -> Vec<String> {
        self.all.iter_mut().for_each(Kept::hear);
        let problems = self.all.iter().filter_map(|Kept { name, keeper, .. }| {
            let look = || {
                let past = past(&keeper.status(), blocks);
                if past.is_none() {
                    std::thread::sleep(LOOK);
                }
                past
            };
            match std::iter::repeat_with(look).take(LOOKS).flatten().next() {
                Some(0) => None,
                Some(past) => Some(format!("{name}: {past} of {blocks} blocks went past them")),
                None => Some(format!("{name}: not all of {blocks} blocks came back")),
            }
        });
        let unset = self.all.iter().flat_map(|kept| {
            let unset = kept.known.unset.iter();
            unset.map(|unset| format!("{}: {unset}", kept.name))
        });
        problems.chain(unset).collect()
    }
}

impl Drop for Plugins {
    /// The chains end, also one whose window is opened or that is started just now. Only
    /// where a plug-in hangs while it is asked for something else, nobody waits so long.
    fn drop(&mut self) {
        for kept in &mut self.all {
            kept.switches.end();
            kept.keeper.end();
        }
        let hangs = (0..ENDS).all(|_| {
            let is_busy = self.all.iter().any(|kept| kept.switches.is_busy());
            if is_busy {
                std::thread::sleep(LOOK);
            }
            is_busy
        });
        if hangs {
            tracing::error!("a chain of plug-ins does not end yet, and is left alone");
        }
    }
}

fn passed_by(status: &Status, events: &[Event]) -> Option<&'static str> {
    let is_slow = |event: &Event| {
        let how = match event {
            Event::Failed { how, .. } => how,
            _ => return None,
        };
        Some(*how == Failure::TooSlow)
    };
    let rest = "they did not keep up and rest";
    match (status, events.iter().rev().find_map(is_slow)) {
        (_, Some(false)) => Some(AGAIN),
        (Status { process: None, .. }, _) => Some(AGAIN),
        (Status { resting: true, .. }, _) | (_, Some(true)) => Some(rest),
        _ => None,
    }
}

/// Of so many blocks, those that were not heard from the plug-ins; `None` as long
/// as not every one is counted.
fn past(status: &Status, blocks: u64) -> Option<u64> {
    // Each one either came back or was heard without them.
    (status.done + status.dry >= blocks).then_some(status.dry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_refused_again_is_told_once() {
        let mut known = Known::default();
        for setting in ["Muted", "Device On", "Muted"] {
            known.hear(&Event::NotSet {
                slot: 0,
                plugin: Some("filter".into()),
                setting: setting.into(),
                reason: "no".into(),
            });
        }
        let wanted = ["Muted", "Device On"];
        let wanted = wanted.map(|setting| format!("{setting} of filter was not set: no"));
        assert_eq!(known.unset, wanted);
    }

    #[test]
    fn sound_goes_past_what_is_gone_or_rests() {
        let status = |process, resting| Status {
            process,
            resting,
            ..Status::default()
        };
        let failed = |how| Event::Failed {
            how,
            plugin: None,
            reason: "it does not come back".into(),
            again_in: Duration::ZERO,
        };
        let back = || Event::Back { process: 2 };
        let started = || Event::Started {
            process: 1,
            latency: 0,
        };
        let again = Some(AGAIN);
        let rest = Some("they did not keep up and rest");
        for (process, resting, events, wanted) in [
            (Some(1), false, vec![], None),
            (Some(1), false, vec![Event::Missed { quanta: 1 }], None),
            (None, true, vec![], again),
            (Some(1), true, vec![], rest),
            // It has ended since it said so.
            (None, false, vec![started()], again),
            (
                None,
                false,
                vec![started(), failed(Failure::Crashed)],
                again,
            ),
            // It is over already.
            (Some(2), false, vec![failed(Failure::Hung), back()], again),
            (Some(1), false, vec![failed(Failure::TooSlow)], rest),
        ] {
            let told = passed_by(&status(process, resting), &events);
            assert_eq!(told, wanted, "{process:?} {resting} {events:?}");
        }
    }

    #[test]
    fn a_chain_is_what_its_events_say() {
        let mut known = Known::default();
        let runs = Status {
            process: Some(1),
            ..Status::default()
        };
        let mut is = |event: Event, wanted: State| {
            known.hear(&event);
            let state = known.state(&runs, &[]);
            assert_eq!(state, wanted, "{event:?}");
        };
        let failed = |how, reason: &str| Event::Failed {
            how,
            plugin: None,
            reason: reason.into(),
            again_in: Duration::ZERO,
        };
        let away = State::PassedBy("they cannot be loaded: it is away".into());
        is(Event::Missed { quanta: 1 }, State::Starts);
        is(failed(Failure::NotStarted, "it is away"), away.clone());
        let started = Event::Started {
            process: 1,
            latency: 0,
        };
        is(started, State::Runs);
        // What a crash does is seen elsewhere.
        is(failed(Failure::Crashed, "it ended"), State::Runs);
        is(failed(Failure::NotStarted, "it is away"), away);
        is(Event::Back { process: 2 }, State::Runs);
    }

    #[test]
    fn chains_take_the_processors_in_turn() -> Result<(), Box<dyn std::error::Error>> {
        let with = |line: &str| {
            Site::parse(&format!(
                "name = \"Test\"\nrate = 96000\nblock = 128\n{line}"
            ))
        };
        let site = with("processors = [[8, 9], [10]]")?;
        for (nth, processors) in [(0, vec![8, 9]), (1, vec![10]), (2, vec![8, 9])] {
            assert_eq!(room(&site, nth)?, Room::new(Some(&processors), None)?);
        }
        assert!(room(&with("")?, 1)?.is_open());
        Ok(())
    }

    #[test]
    fn a_block_that_was_only_handed_over_is_not_counted_yet() {
        let status = |quanta, done, dry| Status {
            quanta,
            done,
            dry,
            ..Status::default()
        };
        assert_eq!(past(&status(9, 9, 0), 10), None);
        assert_eq!(past(&status(10, 9, 0), 10), None);
        assert_eq!(past(&status(10, 10, 0), 10), Some(0));
        assert_eq!(past(&status(10, 9, 1), 10), Some(1));
        // One that was finished too late is counted on both sides.
        assert_eq!(past(&status(10, 9, 2), 10), Some(2));
    }
}
