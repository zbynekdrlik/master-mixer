//! The plug-ins, each chain in a process of its own.

use std::error::Error;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use astack_host::{Direct, DirectChain, Door, Keeper, Plugin, Room, SavedState};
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
            if !name.starts_with(&plugin.name) {
                return Err(format!("{chain}: the file has {name}, not {}", plugin.name).into());
            }
        }
        sound.push(DirectChain::enter(&door)?);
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
            while status.quanta < blocks && Instant::now() < until {
                std::thread::sleep(LOOK);
                status = keeper.status();
            }
            let missing = blocks.saturating_sub(status.quanta) + status.dry;
            (missing > 0).then(|| format!("{name}: {missing} of {blocks} blocks went past them"))
        });
        problems.collect()
    }
}
