//! dfb's filter on the microphones of the mixer, each in a thread of its own beside the
//! sound. They share the weights of one network, which is why they are no processes.
//!
//! The mixer says which of them it needs ([`Plan::filters`](mm_mix::Plan::filters)), [`open`]
//! makes them, and [`Filters`] is how they are set and looked at from then on. The graph knows
//! nothing of either.

#![cfg_attr(not(test), deny(clippy::indexing_slicing))]

mod file;
mod microphone;
mod wanted;

use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use astack_beside::{Aside, AsideError, Handover, Look, Rank, Relay, Seat};
use dfb_mic::again::Again;
use dfb_mic::beside::Beside;
use dfb_mic::channel::{Channel, UnknownRate};
use dfb_mic::{Network, watch, weights};
use mm_mix::Filter;
use mm_settings::{Change, Values, What};

use file::Networks;
use microphone::Microphone;
use wanted::Wanted;

/// Why there is no filter.
#[derive(Debug, thiserror::Error)]
pub enum FilterError {
    #[error("{0}: {1}")]
    Rate(String, UnknownRate),
    #[error("{0}: {1}")]
    Thread(String, std::io::Error),
    #[error("{0}: {1}")]
    Beside(String, AsideError),
}

/// Looks after the filters; without it they no longer learn the hall.
///
/// One that broke down or hangs is made anew by [`look`](Self::look), and so are all of them
/// when there is another network in the folder. The sound goes on meanwhile: past the filter,
/// and then through the next one.
pub struct Filters {
    all: Vec<Kept>,
    sound: (u32, usize),
    network: Network,
    networks: Networks,
    /// It is another one than the filters have.
    is_new: bool,
    /// Why what lies in the folder now is not that one.
    unused: Option<String>,
    /// The next ones are made in a thread of their own, as that takes its time.
    coming: Option<JoinHandle<Coming>>,
}

/// One for each filter that is replaced, by its place in `all`.
type Coming = Vec<(usize, Result<(Aside, Made), FilterError>)>;

struct Kept {
    /// What it is called in the log.
    name: String,
    /// As it was at the start. How it is set since then is in `wanted`.
    filter: Filter,
    wanted: Arc<Wanted>,
    handover: Handover,
    made: Made,
}

/// What belongs to a filter from when it is made until it is replaced.
struct Made {
    since: Instant,
    does: Arc<watch::Watch>,
    thread: astack_beside::Watch,
    /// How that stood at the last look.
    seen: Look,
    /// Since when it has done nothing although there was sound for it.
    hangs: Option<Instant>,
    again: Again,
    /// It ends with this.
    _search: Beside,
}

/// What a filter does now.
#[derive(Clone, Debug, PartialEq)]
pub struct Does {
    pub strip: String,
    pub device: String,
    /// `off`, `waits` for sound of the loudspeakers, `looks` for the way through the hall, or
    /// `knows` it. Only then it takes something away.
    pub word: String,
    /// How much quieter the microphone goes out than it came in.
    pub takes_db: f32,
    /// Why the sound went past it since the last look, if only for a block.
    pub past: Option<String>,
    /// The sound goes past it all the time.
    pub is_out: bool,
}

/// Makes the filters, with everything set before their first block, which has up to `block`
/// frames. The hall's own network, `voice.dfnn`, may lie in `folder`; without it they have
/// the one that is built in.
///
/// # Errors
///
/// Fails at a rate that dfb does not know, and when there is no thread to be had.
pub fn open(
    filters: &[Filter],
    sound: (u32, usize),
    folder: &Path,
) -> Result<(Vec<Relay>, Option<Filters>), FilterError> {
    if filters.is_empty() {
        return Ok((Vec::new(), None));
    }
    let (found, networks) = file::open(folder);
    let unused = found.as_ref().err().cloned();
    if let Some(why) = &unused {
        tracing::error!(
            why,
            "dfb has its own network, as that of the hall cannot be used"
        );
    }
    let network = found.ok().flatten().unwrap_or_else(|| {
        let (network, which) = weights::network(None);
        tracing::info!(which, "dfb's network");
        network
    });
    let (mut relays, mut all) = (Vec::new(), Vec::new());
    for filter in filters {
        let wanted = Arc::new(Wanted::new(filter));
        let (aside, made) = make(filter, &wanted, sound, &network)?;
        let (relay, handover) = Relay::new(aside);
        relays.push(relay);
        all.push(Kept {
            name: filter.to_string(),
            filter: filter.clone(),
            wanted,
            handover,
            made,
        });
    }
    let filters = Filters {
        all,
        sound,
        network,
        networks,
        is_new: false,
        unused,
        coming: None,
    };
    Ok((relays, Some(filters)))
}

/// Without the processors it was to have when it cannot have them: the filter is worth more
/// than its place.
fn make(
    filter: &Filter,
    wanted: &Arc<Wanted>,
    sound: (u32, usize),
    network: &Network,
) -> Result<(Aside, Made), FilterError> {
    let processors = (!filter.processors.is_empty()).then(|| filter.processors.clone());
    match make_at(processors, filter, wanted, sound, network) {
        Err(FilterError::Beside(name, AsideError::Seat(error))) => {
            tracing::error!(filter = name, %error, "it runs on any processor");
            make_at(None, filter, wanted, sound, network)
        }
        made => made,
    }
}

fn make_at(
    processors: Option<Vec<u32>>,
    filter: &Filter,
    wanted: &Arc<Wanted>,
    (rate, block): (u32, usize),
    network: &Network,
) -> Result<(Aside, Made), FilterError> {
    let name = || filter.to_string();
    let does = Arc::new(watch::Watch::default());
    let mut channel = Channel::new(rate as f32, network.clone(), Arc::clone(&does))
        .map_err(|error| FilterError::Rate(name(), error))?;
    let search = channel.beside();
    let search = search.map_err(|error| FilterError::Thread(name(), error))?;
    let microphone = Microphone::new(channel, Arc::clone(wanted), filter.without_db, block);
    let seat = Seat {
        processors,
        rank: Rank::Sound,
    };
    let (mut aside, thread) = Aside::new(microphone, rate, block, &seat)
        .map_err(|error| FilterError::Beside(name(), error))?;
    aside.stand_in_at(astack_core::setting::gain(filter.without_db));
    let seen = thread.look();
    if let Some(why) = &seen.refused {
        tracing::warn!(filter = name(), why, "its thread has not the rank of sound");
    }
    let made = Made {
        since: Instant::now(),
        does,
        thread,
        seen,
        hangs: None,
        again: Again::default(),
        _search: search,
    };
    Ok((aside, made))
}

impl Filters {
    /// Takes of these changes what is for a filter: its own settings, and whether its strip
    /// is muted.
    pub fn change(&self, changes: &[Change]) {
        for change in changes {
            let mut of = (self.all.iter()).filter(|kept| kept.filter.strip == change.strip);
            match &change.what {
                What::Muted(is_muted) => of.for_each(|kept| kept.wanted.mute(*is_muted)),
                What::Device { id, set } => {
                    if let (Some(kept), Values::Dfb(values)) =
                        (of.find(|kept| kept.filter.device == *id), &set.values)
                    {
                        kept.wanted.set(values, set.on);
                    }
                }
                _ => {}
            }
        }
    }

    /// What each does, and what it did since the last call. About once a second.
    pub fn look(&mut self) -> Vec<Does> {
        let does = self.all.iter_mut().map(Kept::look).collect();
        self.replace();
        does
    }

    /// Why the filters do not have the network that lies in the folder.
    #[must_use]
    pub fn unused(&self) -> Option<&str> {
        self.unused.as_deref()
    }

    /// Gives the next ones that are made to the sound, and has others made when it is time.
    fn replace(&mut self) {
        for kept in &mut self.all {
            if let Some(old) = kept.handover.take_back() {
                let_go(old);
            }
        }
        for read in self.networks.coming.try_iter() {
            let unused = match read {
                Ok(network) => {
                    // When there is none any more they go on with what they have.
                    if let Some(network) = network {
                        (self.network, self.is_new) = (network, true);
                    }
                    None
                }
                Err(why) => Some(why),
            };
            if unused != self.unused {
                match &unused {
                    Some(why) => tracing::error!(why, "the new network is not used"),
                    None => tracing::info!("there is no network any more that is not used"),
                }
                self.unused = unused;
            }
        }
        if let Some(coming) = self.coming.take_if(|coming| coming.is_finished()) {
            // What it says of a panic is in the log already.
            for (at, made) in coming.join().unwrap_or_default() {
                if let Some(kept) = self.all.get_mut(at) {
                    kept.take(made);
                }
            }
        }
        // While the card stands still nobody takes those that were given.
        let is_waiting = self.all.iter().any(|kept| kept.handover.is_waiting());
        if self.coming.is_some() || is_waiting {
            return;
        }
        let is_new = std::mem::take(&mut self.is_new);
        let meant = self.all.iter().enumerate();
        let meant = meant.filter(|(_, kept)| is_new || kept.is_due());
        let meant: Vec<_> = meant
            .map(|(at, kept)| (at, kept.filter.clone(), Arc::clone(&kept.wanted)))
            .collect();
        if meant.is_empty() {
            return;
        }
        let (sound, network) = (self.sound, self.network.clone());
        self.coming = Some(std::thread::spawn(move || {
            let made = meant
                .iter()
                .map(|(at, filter, wanted)| (*at, make(filter, wanted, sound, &network)));
            made.collect()
        }));
    }

    /// What the log is to be told of them since the last time, in dfb's own words, by which
    /// it is judged. About every ten seconds: dfb counts in looks as long as that. Those that
    /// had nothing to do say nothing.
    pub fn report(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        for Kept { name, made, .. } in &mut self.all {
            let report = made.does.read();
            lines.extend((made.again.look(&report)).map(|again| format!("{name}: {again}")));
            let troubles = std::iter::from_fn(|| made.does.take_trouble());
            lines.extend(troubles.map(|trouble| format!("{name}: {trouble}")));
            if report.steps > 0 && report.slept.is_none_or(|share| share < ASLEEP) {
                let Look {
                    blocks,
                    dry,
                    missed,
                    ..
                } = made.thread.look();
                lines.push(format!(
                    "{name}: {report}; of {blocks} blocks since the start {dry} went past it, \
                     {missed} of them as it was late"
                ));
            }
        }
        lines
    }

    /// What kept a filter from being heard in some block since it was made. For those that
    /// are played without a [`look`](Self::look), so that none is replaced.
    #[must_use]
    pub fn problems(&self) -> Vec<String> {
        let all = self.all.iter().filter_map(|kept| {
            let past = past(&Look::default(), &kept.made.thread.look())?;
            Some(format!("{}: {}", kept.name, past.why))
        });
        all.collect()
    }
}

impl Kept {
    fn look(&mut self) -> Does {
        let made = &mut self.made;
        let moment = made.does.moment();
        let before = std::mem::replace(&mut made.seen, made.thread.look());
        if made.seen.panic != before.panic {
            tracing::error!(filter = self.name, panic = made.seen.panic, "it broke down");
        }
        if made.seen.worked != before.worked {
            made.hangs = None;
        } else if made.seen.blocks > before.blocks {
            made.hangs.get_or_insert_with(Instant::now);
        }
        let past = past(&before, &made.seen);
        let is_out = past.as_ref().is_some_and(|past| past.is_out);
        let fault = || (moment.faults > 0).then(|| "it heard or made what is no sound".to_owned());
        Does {
            strip: self.filter.strip.clone(),
            device: self.filter.device.clone(),
            word: moment.state().to_string(),
            takes_db: moment.takes_db(),
            past: past.map(|past| past.why).or_else(fault),
            is_out,
        }
    }

    /// Whether it broke down or hangs. One that does so again and again is not made every
    /// second.
    fn is_due(&self) -> bool {
        let Made {
            since, seen, hangs, ..
        } = &self.made;
        let hangs = hangs.is_some_and(|since| since.elapsed() >= HANGS);
        (seen.panic.is_some() || hangs) && since.elapsed() >= AGAIN
    }

    /// It is the one that plays from the next block on.
    fn take(&mut self, made: Result<(Aside, Made), FilterError>) {
        let name = &self.name;
        match made {
            Ok((aside, made)) => match self.handover.give(aside) {
                Ok(()) => {
                    tracing::info!(filter = name, "it was made anew");
                    let_go(std::mem::replace(&mut self.made, made));
                }
                Err(error) => tracing::error!(filter = name, %error, "it is not made anew"),
            },
            Err(error) => {
                tracing::error!(%error, "it cannot be made anew");
                self.made.since = Instant::now();
            }
        }
    }
}

/// It may have to wait for the end of a thread.
fn let_go(old: impl Send + 'static) {
    std::thread::spawn(move || drop(old));
}

/// How long one that broke down stays as it is when it was made only then.
const AGAIN: Duration = Duration::from_secs(10);

/// One that has done nothing for so long will not do anything more.
const HANGS: Duration = Duration::from_secs(2);

/// Of ten seconds in which this share was slept through there is nothing to tell. One that
/// sleeps wakes for a step of 256.
const ASLEEP: f32 = 0.99;

struct Past {
    why: String,
    /// For more than half of the time.
    is_out: bool,
}

/// So many blocks are dry after the start and after a replacement, and that is no fault.
const FRESH: u64 = 8;

/// Why the sound went past a filter between two looks. One that was late again and again is
/// left out for up to a second each time, so what it missed says little of what was not heard.
fn past(before: &Look, now: &Look) -> Option<Past> {
    let of = |count: fn(&Look) -> u64| count(now).saturating_sub(count(before));
    let blocks = of(|look| look.blocks);
    let (dry, unusable) = (of(|look| look.dry), of(|look| look.unusable));
    let is_late = dry > FRESH || of(|look| look.missed) > 0;
    let is_out = now.panic.is_some() || (dry > FRESH && 2 * dry > blocks);
    let why = match &now.panic {
        Some(words) => format!("it broke down: {words}"),
        None if unusable > 0 => {
            format!("what came out of it was no sound (blocks: {unusable})")
        }
        None if is_out => format!("it does not keep up (blocks without it: {dry} of {blocks})"),
        None if is_late => format!("it was late (blocks without it: {dry} of {blocks})"),
        None => return None,
    };
    Some(Past { why, is_out })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]
mod tests {
    use astack_core::Beside as _;

    use super::*;

    #[test]
    fn why_the_sound_went_past_it_is_told_once() {
        let before = Look {
            blocks: 100,
            dry: 20,
            missed: 3,
            unusable: 1,
            ..Look::default()
        };
        let told = |now: &Look| past(&before, now).map(|past| (past.why, past.is_out));
        let past = |why: &str, is_out| Some((why.to_owned(), is_out));
        // So are the first ones after it was made.
        let well = Look {
            blocks: 110,
            dry: 28,
            ..before.clone()
        };
        assert_eq!(told(&well), None);
        let late = Look {
            blocks: 200,
            missed: 5,
            dry: 70,
            ..before.clone()
        };
        let why = "it was late (blocks without it: 50 of 100)";
        assert_eq!(told(&late), past(why, false));
        // It missed some before, and rests for that.
        let rested = Look {
            missed: 3,
            ..late.clone()
        };
        assert_eq!(told(&rested), past(why, false));
        let once = Look {
            blocks: 200,
            missed: 4,
            dry: 21,
            ..before.clone()
        };
        let why = "it was late (blocks without it: 1 of 100)";
        assert_eq!(told(&once), past(why, false));
        // It missed no more than that, and is left out for it.
        let rests = Look {
            dry: 71,
            ..late.clone()
        };
        let why = "it does not keep up (blocks without it: 51 of 100)";
        assert_eq!(told(&rests), past(why, true));
        let hangs = Look { missed: 3, ..rests };
        assert_eq!(told(&hangs), past(why, true));
        let broken = Look {
            unusable: 4,
            ..late
        };
        let why = "what came out of it was no sound (blocks: 3)";
        assert_eq!(told(&broken), past(why, false));
        let gone = Look {
            panic: Some("no such bin".into()),
            ..broken
        };
        let why = "it broke down: no such bin";
        assert_eq!(told(&gone), past(why, true));
        // It stays so.
        let still = super::past(&gone, &gone).map(|past| (past.why, past.is_out));
        assert_eq!(still, past(why, true));
    }

    const BLOCK: usize = 128;
    const PATIENCE: Duration = Duration::from_secs(20);

    /// Halves the sound, but for the blocks that `meets` does something else with.
    struct Halves<F>(u64, F);

    impl<F: FnMut(u64) + Send> astack_core::Insert for Halves<F> {
        fn latency(&self) -> usize {
            0
        }
        fn process(&mut self, sound: [&mut [f64]; 2], _: [&[f64]; 2]) {
            (self.1)(self.0);
            self.0 += 1;
            for sample in sound.into_iter().flatten() {
                *sample *= 0.5;
            }
        }
        fn restart(&mut self) {}
    }

    /// A filter that was switched off, in whose place there is this.
    struct Stage {
        relay: Relay,
        filters: Filters,
    }

    impl Stage {
        fn new(meets: impl FnMut(u64) + Send + 'static) -> Self {
            let filter = Filter {
                strip: "one".into(),
                device: "dfb".into(),
                set: mm_settings::DfbSettings {
                    pa_after_ms: 5.0,
                    quieter_there: false,
                },
                on: true,
                is_muted: false,
                without_db: -12.0,
                processors: Vec::new(),
            };
            let values = Values::Dfb(filter.set);
            let opened = open(&[filter], (96_000, BLOCK), Path::new("nowhere"));
            let (mut relays, filters) = opened.unwrap();
            let mut filters = filters.unwrap();
            let set = mm_settings::DeviceSettings { on: false, values };
            let id = "dfb".into();
            filters.change(&[Change {
                strip: "one".into(),
                what: What::Device { id, set },
            }]);
            let (mut aside, thread) =
                Aside::new(Halves(0, meets), 96_000, BLOCK, &Seat::default()).unwrap();
            aside.stand_in_at(0.25);
            let kept = &mut filters.all[0];
            kept.handover.give(aside).unwrap();
            kept.made.seen = thread.look();
            kept.made.thread = thread;
            let relay = relays.remove(0);
            Self { relay, filters }
        }

        /// What comes out of the last of so many blocks, each of which may take so long.
        fn play(&mut self, blocks: usize, long: Duration) -> f64 {
            let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
            for _ in 0..blocks {
                let sound = [0.5; BLOCK];
                self.relay.hand([&sound, &sound], [&sound, &sound]);
                let until = Instant::now() + long;
                self.relay.take([&mut left, &mut right], until);
            }
            left[BLOCK - 1]
        }

        fn look(&mut self) -> Does {
            self.filters.look().remove(0)
        }

        /// The next one is there some time later, and switched off as the first one was: it
        /// lets through what comes in.
        fn is_made_anew(&mut self) {
            let (until, made) = (Instant::now() + PATIENCE, self.filters.all[0].made.since);
            while self.filters.all[0].made.since == made {
                assert!(Instant::now() < until);
                self.look();
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!((self.play(20, PATIENCE) - 0.5).abs() < 1e-6);
            let does = self.look();
            assert_eq!((&*does.word, does.past), ("off", None));
        }

        fn was_made_long_ago(&mut self) {
            let made = &mut self.filters.all[0].made;
            made.since = made.since.checked_sub(AGAIN).unwrap();
        }
    }

    #[test]
    fn one_that_breaks_down_is_made_anew() {
        let mut stage = Stage::new(|block| assert!(block < 10, "no such bin"));
        assert!((stage.play(10, PATIENCE) - 0.25).abs() < 1e-9);
        assert_eq!(stage.look().past, None);
        assert!((stage.play(5, PATIENCE) - 0.125).abs() < 1e-9);
        let does = stage.look();
        assert!(does.is_out);
        assert_eq!(does.past.unwrap(), "it broke down: no such bin");
        // It is made only now, and one that breaks down at once is not made every second.
        assert!(stage.filters.coming.is_none());
        stage.was_made_long_ago();
        stage.is_made_anew();
    }

    #[test]
    fn one_that_hangs_is_made_anew() {
        let (end, ends) = std::sync::mpsc::channel::<()>();
        let mut stage = Stage::new(move |block| {
            if block == 10 {
                let _ = ends.recv();
            }
        });
        stage.play(10, PATIENCE);
        assert_eq!(stage.look().past, None);
        // The first of these may have been begun before.
        stage.play(50, Duration::ZERO);
        stage.look();
        assert!((stage.play(50, Duration::ZERO) - 0.125).abs() < 1e-9);
        let does = stage.look();
        assert!(does.is_out);
        let why = "it does not keep up (blocks without it: 50 of 50)";
        assert_eq!(does.past.unwrap(), why);
        // It may only have a long block.
        stage.was_made_long_ago();
        assert!(!stage.filters.all[0].is_due());
        let hangs = &mut stage.filters.all[0].made.hangs;
        *hangs = hangs.unwrap().checked_sub(HANGS);
        stage.is_made_anew();
        drop(end);
    }

    /// Each time it is left out for longer, and at last there is nothing of it to be heard.
    #[test]
    fn one_that_is_late_now_and_then_is_told_as_out() {
        let long = Duration::from_millis(20);
        let mut stage = Stage::new(move |block| {
            if block % 300 == 299 {
                std::thread::sleep(3 * long);
            }
        });
        stage.play(4_000, long);
        stage.look();
        stage.play(750, long);
        let does = stage.look();
        assert!(does.is_out, "{does:?}");
        // It works, so another one would be no better.
        stage.was_made_long_ago();
        stage.look();
        assert!(stage.filters.coming.is_none());
    }
}
