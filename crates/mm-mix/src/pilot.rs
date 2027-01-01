//! The tone by which a watch counts the breaks in the mixer's sound.

use std::f64::consts::TAU;

/// In Hz, and in dB of full scale, as dasio's watch expects it.
const PITCH: u32 = 440;
const LEVEL_DB: f64 = -70.0;

/// A tone without an end. It is made in the thread with the sound, block by block
/// with the sound itself, so a block that is missed there is missing in it too.
pub struct Pilot {
    /// The channels of the card that play it, counted from 1.
    pub card: Vec<u16>,
    rate: u32,
    /// The next frame, counted within a second, after which the tone repeats.
    frame: u32,
}

impl Pilot {
    pub(crate) fn new(card: Vec<u16>, rate: u32) -> Self {
        Self {
            card,
            rate,
            frame: 0,
        }
    }

    /// The next frames, the same for all its channels.
    pub fn play(&mut self, into: &mut [f64]) {
        let level = astack_core::setting::gain(LEVEL_DB);
        for sample in into {
            let turns = f64::from(PITCH) * f64::from(self.frame) / f64::from(self.rate);
            *sample = level * (TAU * turns.fract()).sin();
            self.frame = (self.frame + 1) % self.rate;
        }
    }
}
