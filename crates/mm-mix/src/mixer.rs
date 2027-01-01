//! A mixer that is ready to play.

use std::collections::BTreeMap;

use astack_dynamics::{Compressor, Gate};
use astack_graph::{
    Change, ChangeError, Control, DeviceId, Engine, Feed, ListenerId, OutputId, StripId,
};
use mm_settings::{DeviceSettings, Values, What};
use mm_site::Tap;

use crate::level::Level;
use crate::listen::{Listeners, fixed};
use crate::pilot::Pilot;

/// Its parts, each for a thread.
pub struct Mixer {
    pub sound: Sound,
    pub controls: Controls,
    pub listeners: Listeners,
}

/// The half of the thread with the sound.
pub struct Sound {
    pub engine: Engine,
    /// What the card plays.
    pub channels: Vec<Channel>,
    /// What it plays besides, when the set-up file wants it.
    pub pilot: Option<Pilot>,
    /// The places that were asked for beside that, in their order.
    pub places: Vec<OutputId>,
}

/// The half of whoever turns something and looks how it goes.
pub struct Controls {
    /// What is not turned but looked at, such as levels, and the players.
    pub graph: Control,
    /// Of each strip that is a player, where its sound is written to.
    pub feeds: BTreeMap<String, Feed>,
    pub(crate) strips: BTreeMap<String, StripId>,
    /// The devices of ours, by the ids of strip and device.
    pub(crate) own: BTreeMap<(String, String), Handle>,
    /// The chains of plug-ins, with what they are called.
    pub(crate) chains: Vec<(String, DeviceId)>,
    /// Who can be given the sound of any place.
    pub(crate) sounds: Vec<ListenerId>,
}

impl Controls {
    /// The strip with this id in the set-up file.
    #[must_use]
    pub fn strip(&self, id: &str) -> Option<StripId> {
        self.strips.get(id).copied()
    }

    /// Makes changes that the settings took
    /// ([`Settings::change`](mm_settings::Settings::change)), all in the same block.
    /// A plug-in is passed over: whoever keeps its process changes it.
    ///
    /// # Errors
    ///
    /// Fails for a strip that is not there and for a value that a device refuses;
    /// then none is made.
    pub fn change(&mut self, changes: &[mm_settings::Change]) -> Result<(), ChangeError> {
        let mut next = self.graph.change();
        for change in changes {
            let strip = self.strips.get(&change.strip);
            let strip = *strip.ok_or_else(|| ChangeError::Unknown(change.strip.clone()))?;
            next = match &change.what {
                What::TrimDb(db) => next.trim(strip, *db),
                What::Pan(pan) => next.pan(strip, *pan),
                What::FaderDb(db) => next.fader(strip, db.unwrap_or(f64::NEG_INFINITY)),
                What::Muted(is_muted) => next.mute(strip, *is_muted),
                What::Device { id, set } => {
                    match self.own.get(&(change.strip.clone(), id.clone())) {
                        Some(device) => device.set(next, set),
                        None => next,
                    }
                }
            };
        }
        next.give()
    }

    /// Gives one of the listeners for sounds ([`Listeners::sounds`]) the sound of a
    /// place, or silence. It goes out and in again within 10 ms.
    ///
    /// # Errors
    ///
    /// Fails for a listener and for a place that are not there, such as one behind a
    /// device.
    pub fn listen(&mut self, sound: usize, at: Option<&Tap>) -> Result<(), ChangeError> {
        let listener = self.sounds.get(sound);
        let listener = *listener.ok_or_else(|| ChangeError::Unknown(format!("sound {sound}")))?;
        let place = |tap: &Tap| {
            let place = self.strip(&tap.strip).zip(fixed(&tap.place));
            let place = place.map(|(strip, place)| strip.at(place));
            place.ok_or_else(|| ChangeError::Unknown(tap.to_string()))
        };
        let at = at.map(place).transpose()?;
        self.graph.change().listen(listener, at).give()
    }

    /// Frames that one of them had no room for, as nobody took them.
    #[must_use]
    pub fn unheard(&self, sound: usize) -> u64 {
        let listener = self.sounds.get(sound);
        listener.map_or(0, |listener| self.graph.unheard(*listener))
    }

    /// The strips into which sound came that is none, and the devices that made
    /// such, with the number of blocks that were silenced for it.
    #[must_use]
    pub fn broken(&self) -> Vec<(String, u64)> {
        let strips = self.strips.iter();
        let strips = strips.map(|(name, id)| (name.clone(), self.graph.broken_input(*id)));
        let own = self.own.iter().map(|((strip, device), handle)| {
            (format!("{strip}: {device}"), handle.broken(&self.graph))
        });
        let chains = self.chains.iter();
        let chains = chains.map(|(name, id)| (name.clone(), self.graph.broken(*id)));
        (strips.chain(own).chain(chains))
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

/// A device of ours as the graph knows it.
#[derive(Clone, Copy)]
pub(crate) enum Handle {
    Level(DeviceId<Level>),
    Gate(DeviceId<Gate>),
    Compressor(DeviceId<Compressor>),
}

impl Handle {
    /// Settings of another sort of device change nothing.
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
        }
    }
}
