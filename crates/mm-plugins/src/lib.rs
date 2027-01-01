//! The plug-ins of the mixer, each chain in a process of its own. One program opens
//! them and keeps them alive, and the one with the sound enters: it may have the
//! driver of a card loaded and must start no process itself.

use std::path::{Path, PathBuf};
use std::time::Duration;

use astack_host::{
    Direct, DirectChain, Door, Event, HostError, Keeper, Plugin, Room, RoomError, SavedState,
    Status,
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
    #[error("{doors} chains of plug-ins are open, and there are {chains}")]
    Doors { doors: usize, chains: usize },
}

/// Looks after the chains; without it they end.
pub struct Plugins(Vec<Kept>);

struct Kept {
    /// What the chain is called.
    name: String,
    strip: String,
    devices: Vec<String>,
    door: Door,
    keeper: Keeper,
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
    Ok(Plugins(kept.collect::<Result<_, _>>()?))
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
        self.0.iter().map(|kept| kept.door.clone()).collect()
    }

    /// Of each chain its strip, and the plug-ins as they call themselves.
    pub fn names(&self) -> impl Iterator<Item = (&str, &[String])> {
        (self.0.iter()).map(|kept| (kept.strip.as_str(), kept.keeper.names()))
    }

    /// Of each chain its strip and its devices, and why the sound goes past them just
    /// now, if it does.
    pub fn passed_by(&self) -> impl Iterator<Item = (&str, &[String], Option<&'static str>)> {
        self.0.iter().map(|kept| {
            let why = passed_by(&kept.keeper.status());
            (kept.strip.as_str(), kept.devices.as_slice(), why)
        })
    }

    /// What happened since the last call, each with the strip it happened in.
    pub fn events(&self) -> impl Iterator<Item = (&str, Event)> {
        (self.0.iter()).flat_map(|kept| {
            let events = kept.keeper.events();
            events.map(|event| (kept.strip.as_str(), event))
        })
    }

    /// The chains through which not every one of `blocks` went.
    #[must_use]
    pub fn problems(&self, blocks: u64) -> Vec<String> {
        let problems = self.0.iter().filter_map(|Kept { name, keeper, .. }| {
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

fn passed_by(status: &Status) -> Option<&'static str> {
    match status {
        Status { process: None, .. } => Some("their process is started again"),
        Status { resting: true, .. } => Some("they did not keep up and rest"),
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
        assert_eq!(passed_by(&status(Some(1), false)), None);
        let gone = passed_by(&status(None, true));
        assert_eq!(gone, Some("their process is started again"));
        let rests = passed_by(&status(Some(1), true));
        assert_eq!(rests, Some("they did not keep up and rest"));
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
