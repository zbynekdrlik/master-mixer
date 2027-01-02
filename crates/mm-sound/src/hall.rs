//! The mixer as the card calls it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use astack_graph::StripId;
use dstack_asio::{Block, Channels, Inputs, Opened, Process};
use mm_mix::{Controls, Sound};
use mm_site::{Site, Source};

use crate::takes::Takes;

/// So long everything is silent after the start and then opens. Our own devices
/// begin switched on and glide to how they are set, and one that is off may be many
/// decibels too loud on its way.
const SHUT_MS: u64 = 10;
const OPENS_MS: u64 = 5;
/// So long it closes at the end, as a fader that is pulled down.
const CLOSES_MS: u64 = 10;
/// When the last plug-ins have to be back, as a part of a block's time, and how much
/// of it each wave behind another one has. On the hall's computer, of 1333 µs, four
/// microphones with dfb and Pro-Q 4 take 1005 at most and a wave of Pro-Q 4 takes 123
/// (#2, 1.1.2027). Here dfb has until 933, Pro-Q 4 behind it until 1067 and the loudspeakers'
/// own until 1200.
const LAST: f64 = 0.9;
const WAVE: f64 = 0.1;

/// Where the sound is while no card plays it.
pub(crate) type Home = Arc<Mutex<Option<Sound>>>;

fn lock(home: &Home) -> MutexGuard<'_, Option<Sound>> {
    home.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The end, as the card's thread and whoever wants it tell each other.
#[derive(Clone, Default)]
pub(crate) struct Curtain(Arc<(AtomicBool, AtomicBool)>);

impl Curtain {
    /// The outputs close from the next block on.
    pub fn close(&self) {
        self.0.0.store(true, Ordering::Relaxed);
    }

    fn closes(&self) -> bool {
        self.0.0.load(Ordering::Relaxed)
    }

    fn fell(&self) {
        self.0.1.store(true, Ordering::Relaxed);
    }

    /// A whole block was silent.
    pub fn is_closed(&self) -> bool {
        self.0.1.load(Ordering::Relaxed)
    }
}

/// Which channels of the card the mixer has, counted from 0, and which strip hears
/// which of them.
#[derive(Clone)]
pub(crate) struct Cables {
    pub channels: Channels,
    /// Left and right, by their place in `channels`.
    strips: Vec<(StripId, [usize; 2])>,
}

impl Cables {
    pub fn new(site: &Site, sound: &Sound, controls: &Controls) -> Self {
        let mut inputs: Vec<u32> = Vec::new();
        let mut strips = Vec::new();
        for strip in &site.strips {
            let (Source::Card(card), Some(id)) = (&strip.source, controls.strip(&strip.id)) else {
                continue;
            };
            // Two strips may hear the same channel, and the card is asked for it once.
            let mut place = |channel: &u16| {
                let channel = u32::from(*channel) - 1;
                let known = inputs.iter().position(|input| *input == channel);
                known.unwrap_or_else(|| {
                    inputs.push(channel);
                    inputs.len() - 1
                })
            };
            if let (Some(left), Some(right)) = (card.first(), card.last()) {
                strips.push((id, [place(left), place(right)]));
            }
        }
        let pilot = sound.pilot.iter().flat_map(|pilot| pilot.card.iter());
        let outputs = (sound.channels.iter().map(|channel| &channel.card)).chain(pilot);
        Self {
            channels: Channels {
                inputs: Inputs::Exact(inputs),
                outputs: outputs.map(|channel| u32::from(*channel) - 1).collect(),
                // The size that a driver prefers may be another one.
                block_frames: u32::try_from(site.block).ok(),
            },
            strips,
        }
    }
}

/// The sound on its way out of a card. It goes home when the card is closed.
pub(crate) struct Hall {
    sound: Option<Sound>,
    home: Home,
    cables: Cables,
    /// Until when each wave of plug-ins is waited for, from a block's beginning.
    waits: Vec<Duration>,
    until: Vec<Instant>,
    /// How many frames were played since the start, and when it opens.
    played: u64,
    shut: u64,
    opens: u64,
    curtain: Curtain,
    takes: Takes,
    /// How many frames it takes to close, and how many of them are left.
    closes: u64,
    left: u64,
}

impl Hall {
    /// Takes the sound from home, for a card that was opened so.
    pub fn leave(
        home: &Home,
        cables: &Cables,
        site: &Site,
        card: &Opened,
        (curtain, takes): (&Curtain, &Takes),
    ) -> Result<Self, String> {
        let has = (card.rate.round() as u32, card.buffer_frames as usize);
        if has != (site.rate, site.block) {
            return Err(format!(
                "the card has blocks of {} at {} Hz, and the mixer is made for {} at {}",
                has.1, has.0, site.block, site.rate
            ));
        }
        let sound = lock(home).take().ok_or("another card has the sound")?;
        let waits = waits(sound.engine.waves(), site.rate, site.block);
        let frames = |ms| u64::from(site.rate) * ms / 1000;
        Ok(Self {
            until: Vec::with_capacity(waits.len()),
            sound: Some(sound),
            home: Arc::clone(home),
            cables: cables.clone(),
            waits,
            played: 0,
            shut: frames(SHUT_MS),
            opens: frames(OPENS_MS),
            curtain: curtain.clone(),
            takes: takes.clone(),
            closes: frames(CLOSES_MS),
            left: frames(CLOSES_MS),
        })
    }

    /// How far it is open at a frame since the start, out of `opens`.
    fn opening(&self, frame: u64) -> u64 {
        frame.saturating_sub(self.shut).min(self.opens)
    }
}

impl Hall {
    fn close(&mut self, block: &mut Block<'_>) {
        if self.left == 0 {
            self.curtain.fell();
        }
        for nth in 0..block.outputs() {
            for (gone, sample) in (1..).zip(block.output(nth)) {
                *sample *= self.left.saturating_sub(gone) as f64 / self.closes as f64;
            }
        }
        self.left = self.left.saturating_sub(block.frames() as u64);
    }
}

fn waits(waves: usize, rate: u32, block: usize) -> Vec<Duration> {
    let block = block as f64 / f64::from(rate);
    let behind = (0..waves).rev();
    let part = behind.map(|behind| (LAST - WAVE * behind as f64).max(0.0));
    part.map(|part| Duration::from_secs_f64(part * block))
        .collect()
}

impl Process for Hall {
    fn process(&mut self, block: &mut Block<'_>) {
        let now = Instant::now();
        self.until.clear();
        self.until.extend(self.waits.iter().map(|wait| now + *wait));
        let frames = block.frames();
        let Some(sound) = &mut self.sound else {
            return block.zero_outputs();
        };
        for (strip, [left, right]) in &self.cables.strips {
            let [to_left, to_right] = sound.engine.input(*strip, frames);
            to_left.copy_from_slice(block.input(*left));
            to_right.copy_from_slice(block.input(*right));
        }
        sound.engine.process(self.played, frames, &self.until);
        for (nth, channel) in sound.channels.iter().enumerate() {
            channel.read(&sound.engine, block.output(nth));
        }
        let mut rest = sound.channels.len()..block.outputs();
        if let (Some(pilot), Some(first)) = (&mut sound.pilot, rest.next()) {
            pilot.play(block.output(first));
            rest.for_each(|nth| pilot.again(block.output(nth)));
        }
        let played = self.played;
        self.played += frames as u64;
        if self.opening(played) != self.opens {
            for nth in 0..block.outputs() {
                for (frame, sample) in (played..).zip(block.output(nth)) {
                    *sample *= self.opening(frame) as f64 / self.opens as f64;
                }
            }
        }
        if self.curtain.closes() {
            self.close(block);
        }
        self.takes.took(now.elapsed());
    }
}

impl Drop for Hall {
    fn drop(&mut self) {
        *lock(&self.home) = self.sound.take();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use dstack_asio::{BlockSizes, Sample};
    use mm_mix::{Mixer, Plan};
    use mm_settings::{Settings, StripSettings};

    use super::*;

    const BLOCK: usize = 128;

    fn site() -> Site {
        Site::parse(
            r#"
            name = "Test"
            rate = 96000
            block = 128
            pilot = [7, 8]

            [[strip]]
            id = "voice"
            name = "Voice"
            kind = "input"
            card = [4]

            [[strip]]
            id = "band"
            name = "Band"
            kind = "input"
            card = [2, 4]

            [[output]]
            name = "Band"
            card = [5, 6]
            from = "band@after-mute"

            [[output]]
            name = "Voice"
            card = [3]
            from = "voice@after-mute"
            "#,
        )
        .unwrap()
    }

    fn opened(cables: &Cables) -> Opened {
        let Inputs::Exact(inputs) = cables.channels.inputs.clone() else {
            unreachable!("it asks for each")
        };
        Opened {
            rate: 96_000.0,
            buffer_frames: BLOCK as u32,
            offers: BlockSizes::only(BLOCK as i32),
            driver_inputs: 8,
            driver_outputs: 8,
            inputs,
            outputs: cables.channels.outputs.clone(),
            input_sample: Some(Sample::Float32),
            output_sample: Sample::Float32,
        }
    }

    fn takes() -> Takes {
        Takes::new(96_000, BLOCK)
    }

    fn start() -> (Site, Home, Cables) {
        let site = site();
        let strips = site.strips.iter().map(|strip| {
            let settings = StripSettings {
                trim_db: 0.0,
                pan: 0.0,
                fader_db: Some(0.0),
                muted: false,
                devices: std::collections::BTreeMap::new(),
            };
            (strip.id.clone(), settings)
        });
        let settings = Settings {
            strips: strips.collect(),
        };
        let plan = Plan::new(&site, &settings, &[]).unwrap();
        let none = Vec::<astack_host::DirectChain>::new;
        let Mixer {
            sound, controls, ..
        } = plan.build(none(), none()).unwrap();
        let cables = Cables::new(&site, &sound, &controls);
        (site, Arc::new(Mutex::new(Some(sound))), cables)
    }

    #[test]
    fn each_channel_of_the_card_is_asked_for_once() {
        let (_, _, cables) = start();
        assert_eq!(cables.channels.inputs, Inputs::Exact(vec![3, 1]));
        assert_eq!(cables.channels.outputs, [4, 5, 2, 6, 7]);
    }

    /// Plays blocks in which the fourth channel of the card has 0.5 and the second 0.25.
    fn play(hall: &mut Hall, blocks: usize) -> Vec<Vec<f64>> {
        let input = [[0.5; BLOCK], [0.25; BLOCK]].concat();
        let mut heard = vec![Vec::new(); 5];
        for _ in 0..blocks {
            let mut output = [9.0; 5 * BLOCK];
            hall.process(&mut Block::new(BLOCK, &input, &mut output));
            for (heard, output) in heard.iter_mut().zip(output.chunks(BLOCK)) {
                heard.extend(output);
            }
        }
        heard
    }

    #[test]
    fn it_is_shut_at_first_and_then_plays_what_the_strips_hear() {
        let (site, home, cables) = start();
        let mut hall = Hall::leave(
            &home,
            &cables,
            &site,
            &opened(&cables),
            (&Curtain::default(), &takes()),
        )
        .unwrap();
        let heard = play(&mut hall, 20);
        let [left, right, voice, pilot, again] = &heard[..] else {
            unreachable!("five channels")
        };
        assert!(heard.iter().all(|sound| sound[..=960] == [0.0; 961]));
        // The middle of the 5 ms in which it opens, and its end.
        assert!((left[960 + 240] - 0.125).abs() < 1e-9, "{}", left[1200]);
        assert!(left[960 + 479] < 0.25);
        for (sound, wanted) in [(left, 0.25), (right, 0.5), (voice, 0.5)] {
            let is_there = |sample: &f64| (sample - wanted).abs() < 1e-9;
            assert!(sound[960 + 480..].iter().all(is_there), "{wanted}");
        }
        assert_eq!(pilot, again);
        let loudest = pilot[1440..].iter().copied().fold(0.0, f64::max);
        assert!((loudest - 10f64.powf(-3.5)).abs() < 1e-6, "{loudest}");
    }

    #[test]
    fn at_the_end_it_closes_as_a_fader_does() {
        let (site, home, cables) = start();
        let (curtain, takes) = (Curtain::default(), takes());
        let mut hall =
            Hall::leave(&home, &cables, &site, &opened(&cables), (&curtain, &takes)).unwrap();
        let before = play(&mut hall, 20);
        let took = takes.look();
        assert!(took.blocks == 20 && took.longest_us > 0, "{took:?}");
        assert!((before[1][20 * BLOCK - 1] - 0.5).abs() < 1e-9);
        curtain.close();
        // 960 frames, which end in the eighth block.
        let heard = play(&mut hall, 8);
        assert!(!curtain.is_closed(), "nothing of it was silent");
        for sound in &heard {
            assert_eq!(sound[959..], [0.0; 65]);
        }
        assert!((heard[1][479] - 0.25).abs() < 1e-9, "{}", heard[1][479]);
        let steps = heard[1].windows(2).map(|pair| pair[0] - pair[1]);
        let largest = steps.fold(0.5 - heard[1][0], f64::max);
        assert!(largest < 0.001, "{largest}");
        assert!(
            play(&mut hall, 1)
                .iter()
                .all(|sound| *sound == [0.0; BLOCK])
        );
        assert!(curtain.is_closed());
    }

    #[test]
    fn the_sound_goes_from_one_card_to_the_next() {
        let (site, home, cables) = start();
        let card = opened(&cables);
        let first = Hall::leave(
            &home,
            &cables,
            &site,
            &card,
            (&Curtain::default(), &takes()),
        )
        .unwrap();
        let why = Hall::leave(
            &home,
            &cables,
            &site,
            &card,
            (&Curtain::default(), &takes()),
        )
        .err()
        .unwrap();
        assert_eq!(why, "another card has the sound");
        drop(first);
        let mut second = Hall::leave(
            &home,
            &cables,
            &site,
            &card,
            (&Curtain::default(), &takes()),
        )
        .unwrap();
        assert!(play(&mut second, 20)[0][1900] > 0.24);
    }

    #[test]
    fn plug_ins_are_waited_for_from_the_beginning_of_a_block() {
        let (site, home, cables) = start();
        let mut hall = Hall::leave(
            &home,
            &cables,
            &site,
            &opened(&cables),
            (&Curtain::default(), &takes()),
        )
        .unwrap();
        hall.waits = vec![Duration::from_secs(100), Duration::from_secs(200)];
        let now = Instant::now();
        play(&mut hall, 2);
        let waits = hall.until.iter().map(|until| (*until - now).as_secs());
        assert_eq!(waits.collect::<Vec<_>>(), [100, 200]);
    }

    #[test]
    fn a_card_that_runs_otherwise_is_refused() {
        let (site, home, cables) = start();
        // It is asked for the right one.
        assert_eq!(cables.channels.block_frames, Some(128));
        for (rate, buffer_frames, told) in [
            (48_000.0, 128, "the card has blocks of 128 at 48000 Hz"),
            (96_000.0, 64, "the card has blocks of 64 at 96000 Hz"),
        ] {
            let card = Opened {
                rate,
                buffer_frames,
                ..opened(&cables)
            };
            let why = Hall::leave(
                &home,
                &cables,
                &site,
                &card,
                (&Curtain::default(), &takes()),
            )
            .err()
            .unwrap();
            assert_eq!(
                why,
                format!("{told}, and the mixer is made for 128 at 96000")
            );
        }
        // It stayed at home.
        Hall::leave(
            &home,
            &cables,
            &site,
            &opened(&cables),
            (&Curtain::default(), &takes()),
        )
        .unwrap();
    }

    #[test]
    fn whoever_drops_the_card_gets_the_sound_back() {
        let (site, home, cables) = start();
        let card = crate::wire::Card::Clock {
            hears: 0.5,
            opens_ms: 0,
        };
        let played = crate::card::Played::start(card, &site, cables, Arc::clone(&home)).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while lock(&home).is_some() {
            assert!(Instant::now() < until, "the card does not take it");
            std::thread::sleep(Duration::from_millis(1));
        }
        let curtain = played.curtain.clone();
        drop(played);
        assert!(lock(&home).is_some());
        assert!(curtain.is_closed(), "it was heard until the last moment");
    }

    #[test]
    fn the_last_plug_ins_have_the_longest() {
        let ms = |waves| -> Vec<f64> {
            let waits = waits(waves, 1000, 100).into_iter();
            waits
                .map(|wait| (wait.as_secs_f64() * 1e3).round())
                .collect()
        };
        assert_eq!(ms(3), [70.0, 80.0, 90.0]);
        assert_eq!(ms(0), [0.0; 0]);
        assert_eq!(ms(11)[0], 0.0);
    }
}
