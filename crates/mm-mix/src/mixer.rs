//! A mixer that is ready to play.

use std::collections::BTreeMap;

use astack_dynamics::{Compressor, Gate};
use astack_graph::{Change, Control, DeviceId, Engine, Feed, OutputId, StripId};
use mm_settings::{DeviceSettings, Values};

use crate::level::Level;
use crate::pilot::Pilot;

pub struct Mixer {
    /// For the thread with the sound.
    pub engine: Engine,
    /// For whoever changes it.
    pub control: Control,
    /// What the card plays.
    pub channels: Vec<Channel>,
    /// What it plays besides, when the set-up file wants it.
    pub pilot: Option<Pilot>,
    /// The places that were asked for beside that, in their order.
    pub places: Vec<OutputId>,
    /// Of each strip that is a player, where its sound is written to.
    pub feeds: BTreeMap<String, Feed>,
    pub(crate) strips: BTreeMap<String, StripId>,
    pub(crate) devices: Vec<(String, Handle)>,
}

impl Mixer {
    /// The strip with this id in the set-up file.
    #[must_use]
    pub fn strip(&self, id: &str) -> Option<StripId> {
        self.strips.get(id).copied()
    }

    /// The strips into which sound came that is none, and the devices that made
    /// such, with the number of blocks that were silenced for it.
    #[must_use]
    pub fn broken(&self) -> Vec<(String, u64)> {
        let strips = self.strips.iter();
        let strips = strips.map(|(name, id)| (name.clone(), self.control.broken_input(*id)));
        let devices = self.devices.iter();
        let devices = devices.map(|(name, handle)| (name.clone(), handle.broken(&self.control)));
        strips
            .chain(devices)
            .filter(|(_, blocks)| *blocks > 0)
            .collect()
    }
}

/// A channel of the card, and what it plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channel {
    /// Counted from 1.
    pub card: u16,
    pub output: OutputId,
    side: Side,
    /// The longest block.
    block: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Left,
    Right,
    /// Both in one channel, 6 dB lower, as Live gives a stereo track to one.
    Both,
}

impl Channel {
    pub(crate) fn of(output: OutputId, card: &[u16], block: usize) -> Vec<Self> {
        let sides: &[Side] = match card {
            [_] => &[Side::Both],
            _ => &[Side::Left, Side::Right],
        };
        let channels = card.iter().zip(sides);
        let channels = channels.map(|(&card, &side)| Self {
            card,
            output,
            side,
            block,
        });
        channels.collect()
    }

    /// What the channel plays of the block that was computed last, and silence for
    /// what is longer than a block.
    pub fn read(&self, engine: &Engine, into: &mut [f64]) {
        into.fill(0.0);
        let frames = into.len().min(self.block);
        let [left, right] = engine.output(self.output, frames);
        for (to, (left, right)) in into.iter_mut().zip(left.iter().zip(right)) {
            *to = match self.side {
                Side::Left => *left,
                Side::Right => *right,
                Side::Both => (left + right) / 2.0,
            };
        }
    }
}

/// A device as the graph knows it.
#[derive(Clone, Copy)]
pub(crate) enum Handle {
    Level(DeviceId<Level>),
    Gate(DeviceId<Gate>),
    Compressor(DeviceId<Compressor>),
    Chain(DeviceId),
}

impl Handle {
    /// Plug-ins are not set this way, they have their state.
    pub fn set<'a>(self, change: Change<'a>, set: &DeviceSettings) -> Change<'a> {
        match (self, &set.values) {
            (Self::Level(device), Values::GainDb(db)) => change.set(device, db, set.on),
            (Self::Gate(device), Values::Gate(gate)) => change.set(device, gate, set.on),
            (Self::Compressor(device), Values::Compressor(compressor)) => {
                change.set(device, compressor, set.on)
            }
            _ => change,
        }
    }

    fn broken(self, control: &Control) -> u64 {
        match self {
            Self::Level(device) => control.broken(device),
            Self::Gate(device) => control.broken(device),
            Self::Compressor(device) => control.broken(device),
            Self::Chain(device) => control.broken(device),
        }
    }
}
