//! A strip's devices as the graph has them: plug-ins that follow each other are
//! one there.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use mm_settings::{DeviceSettings, DfbSettings, PluginState, StripSettings, Values};
use mm_site::{Device, Place, Sort, Strip, Tap};

use crate::listen::fixed;

/// Plug-ins that the sound of a strip runs through one after the other. They live
/// in one process, so the sound goes there and back once for all of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    pub strip: String,
    pub plugins: Vec<Hosted>,
    /// Which of them has a second input, by its place.
    pub key: Option<usize>,
    /// How loud the strip goes on without them, in dB. They are passed by together,
    /// so it is the lowest of theirs.
    pub without_db: f64,
    /// The strip is muted, behind them.
    pub is_muted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hosted {
    /// The device's id in its strip.
    pub device: String,
    /// What the plug-in calls itself.
    pub name: String,
    pub state: PluginState,
    /// One that is off works all the same, so it can be switched on while it plays.
    pub on: bool,
    /// The title of its setting for that, if it has one.
    pub switch: Option<String>,
    /// And of the one that says that the strip is muted.
    pub mute: Option<String>,
}

impl fmt::Display for Chain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self
            .plugins
            .iter()
            .map(|plugin| plugin.name.as_str())
            .collect();
        write!(f, "{}: {}", self.strip, names.join(", "))
    }
}

/// dfb on a strip. It computes in a thread of its own in the program with the sound, and
/// whoever makes the thread keeps the way to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub strip: String,
    /// The device's id in its strip.
    pub device: String,
    pub set: DfbSettings,
    /// One that is off works all the same, so it can be switched on while it plays.
    pub on: bool,
    /// The strip is muted, behind it.
    pub is_muted: bool,
    /// How loud the strip goes on without it, in dB.
    pub without_db: f64,
    /// Those of its thread. Empty: any.
    pub processors: Vec<u32>,
}

impl fmt::Display for Filter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.strip, self.device)
    }
}

/// One device of the graph.
pub(crate) enum Link<'a> {
    Own {
        device: &'a Device,
        set: &'a DeviceSettings,
    },
    Filter {
        filter: Filter,
        key: Option<&'a Tap>,
    },
    Chain {
        chain: Chain,
        key: Option<&'a Tap>,
    },
}

impl<'a> Link<'a> {
    pub fn key(&self) -> Option<&'a Tap> {
        match self {
            Self::Own { device, .. } => device.key.as_ref(),
            Self::Filter { key, .. } | Self::Chain { key, .. } => *key,
        }
    }
}

pub(crate) struct Row<'a> {
    pub links: Vec<Link<'a>>,
    /// Behind how many links each device is done.
    behind: BTreeMap<&'a str, usize>,
}

impl<'a> Row<'a> {
    /// `tapped` are the devices behind which somebody takes sound: a chain ends
    /// there.
    pub fn new(strip: &'a Strip, settings: &'a StripSettings, tapped: &BTreeSet<&str>) -> Self {
        let mut row = Self {
            links: Vec::new(),
            behind: BTreeMap::new(),
        };
        let mut is_cut = true;
        for device in &strip.devices {
            if let Some(set) = settings.devices.get(&device.id) {
                match (&device.sort, &set.values) {
                    (Sort::Plugin(name), Values::Plugin(state)) => {
                        let hosted = Hosted {
                            device: device.id.clone(),
                            name: name.clone(),
                            state: state.clone(),
                            on: set.on,
                            switch: device.switch.clone(),
                            mute: device.mute.clone(),
                        };
                        row.host(&strip.id, settings.muted, hosted, device, is_cut);
                        is_cut = false;
                    }
                    (_, Values::Dfb(dfb)) => row.links.push(Link::Filter {
                        filter: Filter {
                            strip: strip.id.clone(),
                            device: device.id.clone(),
                            set: *dfb,
                            on: set.on,
                            is_muted: settings.muted,
                            without_db: device.without_db,
                            processors: device.processors.clone(),
                        },
                        key: device.key.as_ref(),
                    }),
                    _ => row.links.push(Link::Own { device, set }),
                }
            }
            is_cut |= tapped.contains(device.id.as_str());
            row.behind.insert(&device.id, row.links.len());
        }
        row
    }

    fn host(
        &mut self,
        strip: &str,
        is_muted: bool,
        plugin: Hosted,
        device: &'a Device,
        is_cut: bool,
    ) {
        let plugin_key = device.key.as_ref();
        if let Some(Link::Chain { chain, key }) = self.links.last_mut()
            && !is_cut
            && (key.is_none() || plugin_key.is_none())
        {
            if plugin_key.is_some() {
                (chain.key, *key) = (Some(chain.plugins.len()), plugin_key);
            }
            chain.without_db = chain.without_db.min(device.without_db);
            chain.plugins.push(plugin);
            return;
        }
        self.links.push(Link::Chain {
            chain: Chain {
                strip: strip.to_owned(),
                plugins: vec![plugin],
                key: plugin_key.map(|_| 0),
                without_db: device.without_db,
                is_muted,
            },
            key: plugin_key,
        });
    }

    /// The place in the graph. `None` for a device that is not there.
    pub fn place(&self, place: &Place) -> Option<astack_graph::Place> {
        match place {
            Place::Behind(device) => {
                let behind = self.behind.get(device.as_str()).copied();
                behind.map(astack_graph::Place::Behind)
            }
            other => fixed(other),
        }
    }

    /// Behind how many links a place is at least.
    pub fn depth(&self, place: &Place) -> usize {
        match place {
            Place::In => 0,
            Place::Behind(device) => self.behind.get(device.as_str()).copied().unwrap_or(0),
            Place::BeforeFader | Place::AfterFader | Place::AfterMute => self.links.len(),
        }
    }
}
