//! Between the mixer's sound and dfb's.

use std::sync::Arc;

use astack_core::Insert;
use dfb_mic::channel::Channel;

use crate::wanted::Wanted;

/// The filter as a device in a strip. It hears both sides as one and gives the same to both,
/// as dfb's plug-in does, and so it hears the loudspeakers, which are its key.
pub(crate) struct Microphone {
    channel: Channel,
    wanted: Arc<Wanted>,
    /// How much quieter the microphone goes out while the network gives no sound.
    lower_db: f32,
    /// As long as the longest block.
    sound: Vec<f32>,
    pa: Vec<f32>,
    delay: usize,
}

impl Microphone {
    /// `without_db` is how loud the strip goes on without it, for blocks of up to `frames`.
    pub fn new(channel: Channel, wanted: Arc<Wanted>, without_db: f64, frames: usize) -> Self {
        let mut new = Self {
            delay: channel.delay(),
            channel,
            wanted,
            lower_db: -without_db as f32,
            sound: vec![0.0; frames],
            pa: vec![0.0; frames],
        };
        // Nobody has heard it otherwise.
        new.wanted.tell(&mut new.channel, new.lower_db);
        new
    }
}

/// Of both sides; silence where there is none.
fn mean([left, right]: [&[f64]; 2], to: &mut [f32]) {
    let sides = left
        .iter()
        .zip(right)
        .map(|(left, right)| (left + right) / 2.0);
    for (to, mean) in to.iter_mut().zip(sides.chain(std::iter::repeat(0.0))) {
        *to = mean as f32;
    }
}

impl Insert for Microphone {
    /// Switched off it has no delay, and it comes there and back without a break of its own.
    /// It is told as the one that it has when it is on: a change of it would be covered with
    /// the dry sound, which is quieter.
    fn latency(&self) -> usize {
        self.delay
    }

    fn process(&mut self, sound: [&mut [f64]; 2], key: [&[f64]; 2]) {
        self.wanted.tell(&mut self.channel, self.lower_db);
        let [left, right] = sound;
        let longest = self.sound.len().max(1);
        let sides = left.chunks_mut(longest).zip(right.chunks_mut(longest));
        let mut keys = key.map(|side| side.chunks(longest));
        for (left, right) in sides {
            let key = keys.each_mut().map(|side| side.next().unwrap_or_default());
            let frames = left.len();
            let (sound, pa) = (self.sound.get_mut(..frames), self.pa.get_mut(..frames));
            let (Some(sound), Some(pa)) = (sound, pa) else {
                return;
            };
            mean([left, right], sound);
            mean(key, pa);
            self.channel.run(sound, pa);
            for side in [left, right] {
                for (to, from) in side.iter_mut().zip(&*sound) {
                    *to = f64::from(*from);
                }
            }
        }
        self.delay = self.delay.max(self.channel.delay());
    }

    /// The hall is still the same.
    fn restart(&mut self) {
        self.channel.reset();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use std::time::{Duration, Instant};

    use astack_beside::{Aside, Seat};
    use astack_core::Beside;
    use dfb_mic::weights;
    use mm_mix::Filter;
    use mm_settings::DfbSettings;

    use super::*;

    const BLOCK: usize = 128;
    const LEFT: usize = 0;
    const RIGHT: usize = 1;
    const PA: usize = 2;
    const ON_AGAIN: usize = 700;

    /// Three tones that come and go, each in its own time.
    fn sound(nth: usize, block: usize) -> Vec<f64> {
        let hz = [200.0, 330.0, 470.0][nth];
        let tone = |frame: usize| {
            let t = std::f64::consts::TAU * (block * BLOCK + frame) as f64 / 96_000.0;
            0.1 * (hz * t).sin() * (1.0 + (hz / 100.0 * t).sin())
        };
        (0..BLOCK).map(tone).collect()
    }

    fn channel() -> Channel {
        let network = weights::network(None).0;
        Channel::new(96_000.0, network, Arc::default()).unwrap()
    }

    /// Beside the sound it is the very filter that dfb judges, also while it is switched,
    /// muted and set: not a sample is another one, and nothing of the dry sound is heard.
    #[test]
    fn it_is_dfb_sample_for_sample() {
        let mut filter = Filter {
            strip: "voice".into(),
            device: "dfb".into(),
            set: DfbSettings {
                pa_after_ms: 5.0,
                quieter_there: false,
            },
            on: true,
            is_muted: false,
            without_db: -9.0,
            processors: Vec::new(),
        };
        let wanted = Arc::new(Wanted::new(&filter));
        let microphone = Microphone::new(channel(), Arc::clone(&wanted), -9.0, BLOCK);
        let (mut aside, watch) = Aside::new(microphone, 96_000, BLOCK, &Seat::default()).unwrap();
        aside.stand_in_at(0.35);
        let mut alone = channel();
        let (mut loudest, mut silent) = (0.0_f64, 0);
        for block in 0..900 {
            match block {
                200 => filter.is_muted = true,
                300 => filter.is_muted = false,
                400 => filter.set.pa_after_ms = 12.0,
                500 => filter.set.quieter_there = true,
                600 => filter.on = false,
                ON_AGAIN => filter.on = true,
                _ => {}
            }
            wanted.set(&filter.set, filter.on);
            wanted.mute(filter.is_muted);
            let [left, right, pa] = [LEFT, RIGHT, PA].map(|nth| sound(nth, block));
            let silence = [0.0; BLOCK];
            aside.hand([&left, &right], [&pa, &silence]);
            let (mut to_left, mut to_right) = ([1.0; BLOCK], [1.0; BLOCK]);
            let until = Instant::now() + Duration::from_secs(20);
            aside.take([&mut to_left, &mut to_right], until);

            alone.set(f32::from(u8::from(filter.on)), false, 9.0);
            alone.heard_after(filter.set.pa_after_ms as f32);
            alone.quieter_there(filter.set.quieter_there);
            alone.mute(filter.is_muted);
            let both = left.iter().zip(&right);
            let mut wanted: Vec<f32> = both.map(|(l, r)| ((l + r) / 2.0) as f32).collect();
            let pa: Vec<f32> = pa.iter().map(|pa| (pa / 2.0) as f32).collect();
            alone.run(&mut wanted, &pa);
            let mut wanted: Vec<f64> = wanted.iter().copied().map(f64::from).collect();
            if block == 0 {
                // No sound had the time to come through it yet.
                wanted.fill(0.0);
            }
            assert!(to_left == to_right, "block {block}");
            let pairs = to_left.iter().zip(&wanted);
            let most = pairs.fold(0.0, |most: f64, (is, wanted)| most.max((is - wanted).abs()));
            // Switched off it sleeps, and each of them wakes for a step in between when it is
            // its turn. So they know a little less or more of the sound afterwards.
            let may = if block < ON_AGAIN { 0.0 } else { 0.01 };
            assert!(most <= may, "block {block}: {most}");
            loudest = wanted.iter().fold(loudest, |most, s| most.max(s.abs()));
            silent += u32::from(wanted.iter().all(|s| *s == 0.0));
        }
        let look = watch.look();
        assert_eq!((look.blocks, look.dry, look.panic), (900, 0, None));
        // So there was something to compare, and the mute was heard.
        assert!(loudest > 0.05, "{loudest}");
        assert!((50..100).contains(&silent), "{silent} silent blocks");
    }

    /// As a card that is asked for other blocks than it was opened with.
    #[test]
    fn a_block_may_be_longer_and_have_no_key() {
        let filter = Filter {
            strip: String::new(),
            device: String::new(),
            set: DfbSettings {
                pa_after_ms: 5.0,
                quieter_there: false,
            },
            on: true,
            is_muted: false,
            without_db: 0.0,
            processors: Vec::new(),
        };
        let new = |frames| {
            let wanted = Arc::new(Wanted::new(&filter));
            Microphone::new(channel(), wanted, 0.0, frames)
        };
        let (mut short, mut long) = (new(BLOCK), new(4 * BLOCK));
        let coming: Vec<f64> = (0..40).flat_map(|block| sound(LEFT, block)).collect();
        let [mut one, mut other] = [&coming, &coming].map(|sound| [sound.clone(), sound.clone()]);
        for (microphone, sound) in [(&mut short, &mut one), (&mut long, &mut other)] {
            let [left, right] = sound;
            for (left, right) in left.chunks_mut(4 * BLOCK).zip(right.chunks_mut(4 * BLOCK)) {
                microphone.process([left, right], [&[], &[]]);
            }
        }
        assert!(one == other);
        assert!(one[0] != coming);
        assert_eq!((short.latency(), long.latency()), (BLOCK, BLOCK));
    }
}
