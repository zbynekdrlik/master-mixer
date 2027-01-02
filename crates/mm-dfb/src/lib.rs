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

use file::File;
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
/// One that broke down is made anew by [`look`](Self::look), and so are all of them when there
/// is another network in the folder. The sound goes on meanwhile: past the filter, and then
/// through the next one.
pub struct Filters {
    all: Vec<Kept>,
    sound: (u32, usize),
    network: Network,
    file: File,
    /// The next ones are made in a thread of their own, as that takes its time.
    coming: Option<JoinHandle<Coming>>,
}

/// The network when it is another one, and what came of each filter that is replaced, by its
/// place in `all`.
type Coming = (
    Option<Network>,
    Vec<(usize, Result<(Aside, Made), FilterError>)>,
);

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
    /// Why the sound went past it since the last look.
    pub past: Option<String>,
    /// It broke down, and the sound goes past it until it is made anew.
    pub is_gone: bool,
}

/// The network in `folder`, or dfb's own when there is none.
fn network(folder: &Path) -> Network {
    let (network, which) = weights::network(Some(folder));
    tracing::info!(which, "dfb's network");
    network
}

/// Makes the filters, with everything set before their first block, which has up to `block`
/// frames. The hall's own network, `voice.dfnn`, may lie in `folder`.
///
/// # Errors
///
/// Fails at a rate that dfb does not know, when there is no thread to be had, and for
/// processors that a thread cannot have.
pub fn open(
    filters: &[Filter],
    sound: (u32, usize),
    folder: &Path,
) -> Result<(Vec<Relay>, Option<Filters>), FilterError> {
    if filters.is_empty() {
        return Ok((Vec::new(), None));
    }
    let file = File::new(folder);
    let network = network(folder);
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
        file,
        coming: None,
    };
    Ok((relays, Some(filters)))
}

fn make(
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
        processors: (!filter.processors.is_empty()).then(|| filter.processors.clone()),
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

    /// Gives the next ones that are made to the sound, and has others made when it is time.
    fn replace(&mut self) {
        for kept in &mut self.all {
            if let Some(old) = kept.handover.take_back() {
                let_go(old);
            }
        }
        if let Some(coming) = self.coming.take_if(|coming| coming.is_finished()) {
            // What it says of a panic is in the log already.
            let (network, made) = coming.join().unwrap_or_default();
            if let Some(network) = network {
                self.network = network;
            }
            for (at, made) in made {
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
        let is_new = self.file.is_new();
        let meant = self.all.iter().enumerate();
        let meant = meant.filter(|(_, kept)| is_new || kept.is_due());
        let meant: Vec<_> = meant
            .map(|(at, kept)| (at, kept.filter.clone(), Arc::clone(&kept.wanted)))
            .collect();
        if meant.is_empty() {
            return;
        }
        let (sound, old) = (self.sound, self.network.clone());
        let folder = is_new.then(|| self.file.folder.clone());
        self.coming = Some(std::thread::spawn(move || {
            let new = match folder.map(|folder| file::check(&folder).map(|()| network(&folder))) {
                Some(Err(why)) => {
                    tracing::error!(why, "the new network is not used");
                    return (None, Vec::new());
                }
                Some(Ok(network)) => Some(network),
                None => None,
            };
            let network = new.as_ref().unwrap_or(&old);
            let made = meant
                .iter()
                .map(|(at, filter, wanted)| (*at, make(filter, wanted, sound, network)))
                .collect();
            (new, made)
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
                } = made.seen;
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
            let why = past(&Look::default(), &kept.made.thread.look())?;
            Some(format!("{}: {why}", kept.name))
        });
        all.collect()
    }
}

impl Kept {
    fn look(&mut self) -> Does {
        let made = &mut self.made;
        let moment = made.does.moment();
        let before = std::mem::replace(&mut made.seen, made.thread.look());
        let past = past(&before, &made.seen);
        if made.seen.panic != before.panic {
            tracing::error!(filter = self.name, panic = made.seen.panic, "it broke down");
        }
        let fault = || (moment.faults > 0).then(|| "it heard or made what is no sound".to_owned());
        Does {
            strip: self.filter.strip.clone(),
            device: self.filter.device.clone(),
            word: moment.state().to_string(),
            takes_db: moment.takes_db(),
            past: past.or_else(fault),
            is_gone: made.seen.panic.is_some(),
        }
    }

    /// Whether it broke down. One that does so again and again is not made every second.
    fn is_due(&self) -> bool {
        self.made.seen.panic.is_some() && self.made.since.elapsed() >= AGAIN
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

/// Of ten seconds in which this share was slept through there is nothing to tell.
const ASLEEP: f32 = 0.999;

/// Why the sound went past a filter between two looks. Blocks after the start and after a
/// switch are dry too, and no fault.
fn past(before: &Look, now: &Look) -> Option<String> {
    let blocks = |now: u64, before: u64| (now > before).then(|| now - before);
    let missed = blocks(now.missed, before.missed);
    let missed = missed.map(|blocks| format!("it was late (blocks: {blocks})"));
    let unusable = || {
        let blocks = blocks(now.unusable, before.unusable)?;
        Some(format!(
            "what came out of it was no sound (blocks: {blocks})"
        ))
    };
    let panic = now
        .panic
        .as_ref()
        .map(|words| format!("it broke down: {words}"));
    panic.or_else(unusable).or(missed)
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
        // After a switch it is dry too.
        let well = Look {
            blocks: 200,
            dry: 30,
            ..before.clone()
        };
        assert_eq!(past(&before, &well), None);
        let late = Look {
            missed: 5,
            ..well.clone()
        };
        let told = |now: &Look| past(&before, now).unwrap_or_default();
        assert_eq!(told(&late), "it was late (blocks: 2)");
        let broken = Look {
            unusable: 4,
            ..late
        };
        assert_eq!(
            told(&broken),
            "what came out of it was no sound (blocks: 3)"
        );
        let gone = Look {
            panic: Some("no such bin".into()),
            ..broken
        };
        assert_eq!(told(&gone), "it broke down: no such bin");
        // It stays so.
        assert_eq!(past(&gone, &gone), Some(told(&gone)));
    }

    struct Falls;

    impl astack_core::Insert for Falls {
        fn latency(&self) -> usize {
            0
        }
        fn process(&mut self, _: [&mut [f64]; 2], _: [&[f64]; 2]) {
            panic!("no such bin");
        }
        fn restart(&mut self) {}
    }

    /// The sound goes past it until the next one is there, which is set as it was.
    #[test]
    fn one_that_breaks_down_is_made_anew() {
        const BLOCK: usize = 128;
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
        let (mut relays, filters) = open(&[filter], (96_000, BLOCK), Path::new("nowhere")).unwrap();
        let mut filters = filters.unwrap();
        let off = mm_settings::DeviceSettings {
            on: false,
            values: Values::Dfb(filters.all[0].filter.set),
        };
        let what = What::Device {
            id: "dfb".into(),
            set: off,
        };
        let strip = "one".into();
        filters.change(&[Change { strip, what }]);
        let mut block = || {
            let sound = [0.5; BLOCK];
            relays[0].hand([&sound, &sound], [&sound, &sound]);
            let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
            let until = Instant::now() + Duration::from_secs(20);
            relays[0].take([&mut left, &mut right], until);
            left[BLOCK - 1]
        };
        let (mut aside, thread) = Aside::new(Falls, 96_000, BLOCK, &Seat::default()).unwrap();
        aside.stand_in_at(0.25);
        let kept = &mut filters.all[0];
        kept.handover.give(aside).unwrap();
        kept.made.seen = thread.look();
        kept.made.thread = thread;
        for _ in 0..4 {
            block();
        }
        assert!((block() - 0.125).abs() < 1e-9);
        let does = filters.look().remove(0);
        assert!(does.is_gone);
        assert_eq!(does.past.unwrap(), "it broke down: no such bin");
        // It is made only now, and one that breaks down at once is not made every second.
        assert!(filters.coming.is_none());
        filters.all[0].made.since = Instant::now().checked_sub(AGAIN).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while filters.look().remove(0).is_gone {
            assert!(Instant::now() < until);
            block();
        }
        for _ in 0..20 {
            block();
        }
        // Off it lets through what comes in.
        assert!((block() - 0.5).abs() < 1e-6);
        assert_eq!(filters.look().remove(0).word, "off");
    }
}
