//! The plug-ins of the mixer, each chain in a process of its own. One program opens
//! them and keeps them alive, and the one with the sound enters: it may have the
//! driver of a card loaded and must start no process itself.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use astack_host::{
    Direct, DirectChain, Door, Event, Failure, HostError, Keeper, Plugin, Room, RoomError,
    SavedState, Status,
};
use mm_mix::Chain;
use mm_site::Site;

/// A chain counts beside the sound, a little later.
const LOOK: Duration = Duration::from_millis(20);
const LOOKS: usize = 250;

/// Why a chain is not there.
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error("where is the plug-in {0}?")]
    NoFile(String),
    #[error("{chain}: the file has {has}, not {wanted}")]
    Other {
        chain: String,
        has: String,
        wanted: String,
    },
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
    chains: Arc<Vec<Kept>>,
    /// To a thread of its own: a process that is started again just now answers only
    /// then.
    switches: Option<Sender<Switch>>,
    thread: Option<JoinHandle<()>>,
}

/// A plug-in by its places, and whether it is heard from now on.
struct Switch {
    chain: usize,
    plugin: usize,
    on: bool,
}

struct Kept {
    /// What the chain is called.
    name: String,
    strip: String,
    devices: Vec<String>,
    door: Door,
    keeper: Keeper,
}

/// How a chain is.
pub struct Look<'a> {
    pub strip: &'a str,
    pub devices: &'a [String],
    pub events: Vec<Event>,
    /// Why the sound went past them, if it did since the last look. That may be over
    /// already: one that is started again is back within a second.
    pub passed_by: Option<&'static str>,
}

/// Starts all chains. `files` says where each plug-in is installed, and `program` is
/// one that calls [`astack_host::run_if_helper`] first of all.
///
/// # Errors
///
/// Fails for a plug-in that cannot be loaded or is not the one that the set-up file
/// names.
pub fn open(
    program: &Path,
    chains: &[Chain],
    files: &[(String, PathBuf)],
    site: &Site,
) -> Result<Plugins, PluginError> {
    let kept = chains.iter().enumerate().map(|(nth, chain)| {
        let plugins = chain.plugins.iter().map(|plugin| {
            let file = files.iter().find(|(name, _)| *name == plugin.name);
            let (_, file) = file.ok_or_else(|| PluginError::NoFile(plugin.name.clone()))?;
            Ok(Plugin {
                file: file.clone(),
                state: Some(SavedState::new(plugin.state.0.clone())),
            })
        });
        let plugins = plugins.collect::<Result<Vec<_>, PluginError>>()?;
        let direct = Direct {
            rate: site.rate,
            frames: site.block,
            key: chain.key,
            room: room(site, nth).map_err(|error| PluginError::Room(chain.to_string(), error))?,
            off: {
                let plugins = chain.plugins.iter().enumerate();
                let off = plugins.filter(|(_, plugin)| !plugin.on);
                off.map(|(place, _)| place).collect()
            },
            variables: Vec::new(),
        };
        let (door, keeper) = Door::open(program, &plugins, &direct)
            .map_err(|error| PluginError::Host(chain.to_string(), error))?;
        for (name, plugin) in keeper.names().iter().zip(&chain.plugins) {
            // Behind its name is its version.
            let is_it = (name.rsplit_once(' ')).map_or(name.as_str(), |(name, _)| name);
            if is_it != plugin.name {
                return Err(PluginError::Other {
                    chain: chain.to_string(),
                    has: name.clone(),
                    wanted: plugin.name.clone(),
                });
            }
        }
        Ok(Kept {
            name: chain.to_string(),
            strip: chain.strip.clone(),
            devices: (chain.plugins.iter().map(|plugin| plugin.device.clone())).collect(),
            door,
            keeper,
        })
    });
    let chains = Arc::new(kept.collect::<Result<Vec<_>, _>>()?);
    let (switches, asked) = mpsc::channel::<Switch>();
    let of = Arc::clone(&chains);
    let thread = std::thread::Builder::new().name("switches".into());
    let thread = thread.spawn(move || {
        for Switch { chain, plugin, on } in asked {
            let Some(kept) = of.get(chain) else { continue };
            if let Err(error) = kept.keeper.set_plugin_on(plugin, on) {
                tracing::error!(chain = kept.name, plugin, %error, "it was not switched");
            }
        }
    });
    Ok(Plugins {
        chains,
        switches: Some(switches),
        thread: Some(thread.map_err(PluginError::Thread)?),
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
        self.chains.iter().map(|kept| kept.door.clone()).collect()
    }

    /// Of each chain its strip, and the plug-ins as they call themselves.
    pub fn names(&self) -> impl Iterator<Item = (&str, &[String])> {
        (self.chains.iter()).map(|kept| (kept.strip.as_str(), kept.keeper.names()))
    }

    /// Whether a plug-in is heard from now on. It goes on working while it is not.
    /// `false` when there is none with this id.
    pub fn switch(&self, strip: &str, device: &str, on: bool) -> bool {
        let chains = self.chains.iter().enumerate();
        let mut of = chains.filter(|(_, kept)| kept.strip == strip);
        let found = of.find_map(|(chain, kept)| {
            let plugin = kept.devices.iter().position(|id| id == device)?;
            Some(Switch { chain, plugin, on })
        });
        let to = self.switches.as_ref();
        (found.zip(to)).is_some_and(|(switch, to)| to.send(switch).is_ok())
    }

    /// What became of each chain since the last call.
    pub fn look(&self) -> impl Iterator<Item = Look<'_>> {
        self.chains.iter().map(|kept| {
            let events: Vec<Event> = kept.keeper.events().collect();
            Look {
                strip: &kept.strip,
                devices: &kept.devices,
                passed_by: passed_by(&kept.keeper.status(), &events),
                events,
            }
        })
    }

    /// The chains through which not every one of `blocks` went.
    #[must_use]
    pub fn problems(&self, blocks: u64) -> Vec<String> {
        let problems = self.chains.iter().filter_map(|Kept { name, keeper, .. }| {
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
        problems.collect()
    }
}

impl Drop for Plugins {
    /// The chains end with the last one who has them.
    fn drop(&mut self) {
        self.switches = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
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
    let again = "their process is started again";
    let rest = "they did not keep up and rest";
    match (status, events.iter().rev().find_map(is_slow)) {
        (Status { process: None, .. }, _) | (_, Some(false)) => Some(again),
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
        let again = Some("their process is started again");
        let rest = Some("they did not keep up and rest");
        for (process, resting, events, wanted) in [
            (Some(1), false, vec![], None),
            (Some(1), false, vec![Event::Missed { quanta: 1 }], None),
            (None, true, vec![], again),
            (Some(1), true, vec![], rest),
            // It is over already.
            (Some(2), false, vec![failed(Failure::Hung), back()], again),
            (Some(1), false, vec![failed(Failure::TooSlow)], rest),
        ] {
            let told = passed_by(&status(process, resting), &events);
            assert_eq!(told, wanted, "{process:?} {resting} {events:?}");
        }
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
