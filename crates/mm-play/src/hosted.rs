//! The plug-ins, each chain in a process of its own.

use std::error::Error;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use astack_host::{Direct, DirectChain, Door, Keeper, Plugin, Room, SavedState, Status};
use mm_mix::Chain;
use mm_site::Site;

/// A chain counts beside the sound, a little later.
const COUNTS: Duration = Duration::from_secs(5);
const LOOK: Duration = Duration::from_millis(20);

/// What looks after the chains; without it they end.
pub struct Plugins(Vec<(String, Keeper)>);

/// Starts all chains. `files` says where each plug-in is installed.
pub fn open(
    chains: &[Chain],
    files: &[(String, PathBuf)],
    site: &Site,
) -> Result<(Vec<DirectChain>, Plugins), Box<dyn Error>> {
    let program = std::env::current_exe()?;
    let (mut sound, mut keepers) = (Vec::new(), Vec::new());
    for chain in chains {
        let plugins = chain.plugins.iter().map(|plugin| {
            let file = files.iter().find(|(name, _)| *name == plugin.name);
            let (_, file) = file.ok_or_else(|| format!("where is the plug-in {}?", plugin.name))?;
            Ok(Plugin {
                file: file.clone(),
                state: Some(SavedState::new(plugin.state.0.clone())),
            })
        });
        let plugins = plugins.collect::<Result<Vec<_>, String>>()?;
        let direct = Direct {
            rate: site.rate,
            frames: site.block,
            key: chain.key,
            room: Room::default(),
            variables: Vec::new(),
        };
        let (door, keeper) =
            Door::open(&program, &plugins, &direct).map_err(|error| format!("{chain}: {error}"))?;
        for (name, plugin) in keeper.names().iter().zip(&chain.plugins) {
            // Behind its name is its version.
            let is_it = name
                .rsplit_once(' ')
                .map_or(name.as_str(), |(name, _)| name);
            if is_it != plugin.name {
                return Err(format!("{chain}: the file has {name}, not {}", plugin.name).into());
            }
        }
        let mut inside = DirectChain::enter(&door)?;
        inside.stand_in_at(astack_core::setting::gain(chain.without_db));
        sound.push(inside);
        println!(
            "{}: {}, {} frames",
            chain.strip,
            keeper.names().join(", "),
            keeper.status().latency
        );
        keepers.push((chain.to_string(), keeper));
    }
    Ok((sound, Plugins(keepers)))
}

impl Plugins {
    /// The chains through which not every one of `blocks` went.
    pub fn problems(&self, blocks: u64) -> Vec<String> {
        let until = Instant::now() + COUNTS;
        let problems = self.0.iter().filter_map(|(name, keeper)| {
            let mut status = keeper.status();
            while past(&status, blocks).is_none() && Instant::now() < until {
                std::thread::sleep(LOOK);
                status = keeper.status();
            }
            match past(&status, blocks) {
                Some(0) => None,
                Some(past) => Some(format!("{name}: {past} of {blocks} blocks went past them")),
                None => Some(format!("{name}: not all of {blocks} blocks came back")),
            }
        });
        problems.collect()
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
