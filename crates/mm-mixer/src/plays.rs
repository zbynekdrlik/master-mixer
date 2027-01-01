//! What surfaces play into strips. A surface sends its sound ahead of when it is heard; it
//! goes on to the sound from here, and the surface is told how far it is.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use mm_sound::{Playhead, ToSound};
use wstack_mixer::PlayEnd;
use wstack_mixer::serve::{Fed, Feed, PlayStep};

use crate::due::Beat;

/// How often it is looked whether something came.
const STEP: Duration = Duration::from_millis(20);
/// It begins when there is this part of a second of it. A player that runs dry waits until
/// it is further ahead than what comes at a time, so a beginning on the first little piece
/// is followed by a gap.
const ENOUGH: u64 = 10;
/// So long after the last of its sound a surface that sends no more loses the strip.
const LATE: Duration = Duration::from_secs(2);
/// 12 dB more than a card can play, which a recording may have. What is louder has its
/// numbers in another scale, and no fader would be low enough for it.
const LOUDEST: f32 = 4.0;

struct Playing {
    feed: Feed,
    way: Way,
}

/// How far one is.
#[derive(Default)]
struct Way {
    /// The sound knows it by this number.
    play: u64,
    /// The number that the surface gives its first frame, once that came.
    first: Option<u64>,
    /// What came before there was enough to begin with.
    waits: Vec<f32>,
    /// How many frames are that.
    enough: u64,
    /// How many frames went to the sound, and how many of them were heard.
    sent: u64,
    heard: u64,
    /// Since when nothing of it is left and nothing came.
    dry: Option<Instant>,
    /// The sound had no room for it.
    is_lost: bool,
}

/// What comes of a look at one.
#[derive(Clone, Debug, PartialEq)]
enum Goes {
    On,
    /// The surface knows it already, or hears it when its feed is dropped.
    Ended,
    /// We end it, and the surface is told so.
    Fails(PlayEnd),
}

fn failed<T>(why: &str) -> (Vec<T>, Goes) {
    (Vec::new(), Goes::Fails(PlayEnd::Failed(why.to_owned())))
}

impl Way {
    /// Takes what came meanwhile, left and right in turn.
    fn take(&mut self, next: impl Fn() -> Fed, now: Instant) -> (Vec<f32>, Goes) {
        if self.is_lost {
            return failed("the sound had no room for it");
        }
        let waited = self.waits.len();
        let end = loop {
            match next() {
                Fed::Sound(sound) => {
                    if sound.samples.iter().any(|sample| sample.abs() > LOUDEST) {
                        return failed("it is louder than sound can be");
                    }
                    self.first.get_or_insert(sound.first);
                    self.enough = u64::from(sound.rate) / ENOUGH;
                    self.waits.extend(sound.samples);
                }
                // What is missing is silence, so the rest comes when it should.
                Fed::Hole(frames) => {
                    let samples = self.waits.len() + 2 * frames as usize;
                    self.waits.resize(samples, 0.0);
                }
                Fed::Nothing => break None,
                Fed::End(end) => break Some(end),
            }
        };
        let has_come = self.waits.len() > waited;
        let frames = self.waits.len() as u64 / 2;
        let is_enough = self.sent > 0 || end.is_some() || frames >= self.enough;
        let samples = if is_enough {
            self.sent += frames;
            std::mem::take(&mut self.waits)
        } else {
            Vec::new()
        };
        let is_dry = self.heard >= self.sent;
        let since = self.dry.filter(|_| !has_come);
        self.dry = is_dry.then(|| since.unwrap_or(now));
        let goes = match end {
            Some(PlayEnd::Finished) if !is_dry => Goes::On,
            Some(_) => Goes::Ended,
            None if self.dry.is_some_and(|since| now >= since + LATE) => Goes::Fails(PlayEnd::Late),
            None => Goes::On,
        };
        (samples, goes)
    }

    /// The sound says how far it is. Comes back with the number of the frame that is
    /// heard next as the surface counts, which is not known before its first one came.
    fn heard(&mut self, head: &Playhead) -> Option<u64> {
        // That of one before it, which is over.
        if head.play != self.play {
            return None;
        }
        self.is_lost = head.frames.is_none();
        self.heard = head.frames?;
        self.first.map(|first| first + self.heard)
    }
}

/// Those that go just now, by the strip.
#[derive(Default)]
pub(crate) struct Plays {
    all: BTreeMap<String, Playing>,
    begun: u64,
    beat: Beat,
}

impl Plays {
    /// Nobody else plays into this strip: one that did has ended.
    pub fn begin(&mut self, step: PlayStep, now: Instant) -> ToSound {
        let (strip, play) = (step.wanted().strip.clone(), self.number());
        let playing = Playing {
            feed: step.started(),
            way: Way {
                play,
                ..Way::default()
            },
        };
        self.all.insert(strip.clone(), playing);
        self.beat.begin(now);
        ToSound::Play { strip, play }
    }

    fn number(&mut self) -> u64 {
        self.begun += 1;
        self.begun
    }

    /// When there is something to do for them again.
    pub fn due(&self) -> Option<Instant> {
        self.beat.next().filter(|_| !self.all.is_empty())
    }

    /// What the sound has to know now, when it is time for it.
    pub fn step(&mut self, now: Instant) -> Vec<ToSound> {
        if !self.beat.is_now(now, STEP) {
            return Vec::new();
        }
        let mut words = Vec::new();
        for (strip, mut playing) in std::mem::take(&mut self.all) {
            let (samples, goes) = playing.way.take(|| playing.feed.take(), now);
            if goes == Goes::On {
                self.all.insert(strip.clone(), playing);
                if !samples.is_empty() {
                    words.push(ToSound::Feed { strip, samples });
                }
                continue;
            }
            if let Goes::Fails(end) = goes {
                tracing::warn!(strip, ?end, "what a surface plays is ended");
                playing.feed.end(end);
            }
            words.push(ToSound::Stop { strip });
        }
        words
    }

    /// The sound says how far they are. One of them may be over already.
    pub fn heard(&mut self, all: &[Playhead]) {
        for head in all {
            if let Some(playing) = self.all.get_mut(&head.strip)
                && let Some(place) = playing.way.heard(head)
            {
                playing.feed.heard(place);
            }
        }
    }

    /// Nothing is heard any more. Comes back with what the sound has to know, if there
    /// is one still.
    pub fn fail(&mut self, why: &str) -> Vec<ToSound> {
        let all = std::mem::take(&mut self.all).into_iter();
        let stops = all.map(|(strip, playing)| {
            playing.feed.end(PlayEnd::Failed(why.to_owned()));
            ToSound::Stop { strip }
        });
        stops.collect()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use wstack_mixer::Sound;

    use super::*;

    /// At a rate at which one frame is enough to begin with.
    fn sound(first: u64, samples: &[f32]) -> Fed {
        sound_at(10, first, samples)
    }

    fn sound_at(rate: u32, first: u64, samples: &[f32]) -> Fed {
        Fed::Sound(Sound {
            number: 0,
            rate,
            channels: 2,
            first,
            samples: samples.to_vec(),
        })
    }

    fn head(play: u64, frames: Option<u64>) -> Playhead {
        let strip = "song".into();
        Playhead {
            strip,
            play,
            frames,
        }
    }

    /// What `way` makes of these, which are followed by `last` for ever.
    fn take(way: &mut Way, fed: Vec<Fed>, last: &Fed, now: Instant) -> (Vec<f32>, Goes) {
        let fed = RefCell::new(fed.into_iter());
        let last = || match last {
            Fed::End(end) => Fed::End(end.clone()),
            _ => Fed::Nothing,
        };
        way.take(|| fed.borrow_mut().next().unwrap_or_else(last), now)
    }

    #[test]
    fn what_is_missing_is_silence_as_long_as_it() {
        let (mut way, now) = (Way::default(), Instant::now());
        let fed = vec![sound(100, &[0.1; 4]), Fed::Hole(3), sound(105, &[0.2; 2])];
        let (samples, goes) = take(&mut way, fed, &Fed::Nothing, now);
        assert_eq!(samples, [&[0.1; 4][..], &[0.0; 6], &[0.2; 2]].concat());
        assert_eq!((goes, way.first, way.sent), (Goes::On, Some(100), 6));
        // The place of the first one is the place of the whole.
        take(&mut way, vec![sound(106, &[0.3; 2])], &Fed::Nothing, now);
        assert_eq!((way.first, way.sent), (Some(100), 7));
    }

    /// The player would begin with it, run dry and wait for more: a gap right behind the
    /// beginning.
    #[test]
    fn it_begins_only_with_enough_of_it() {
        let now = Instant::now();
        let piece = |nth: u64| sound_at(48_000, nth * 2400, &[0.1; 4800]);
        let look = |way: &mut Way, fed, last| {
            let (samples, goes) = take(way, fed, &last, now);
            (samples.len() / 2, goes)
        };
        let mut way = Way::default();
        assert_eq!(look(&mut way, vec![], Fed::Nothing), (0, Goes::On));
        assert_eq!(look(&mut way, vec![piece(0)], Fed::Nothing), (0, Goes::On));
        assert_eq!(way.heard(&head(0, Some(0))), Some(0));
        let all = look(&mut way, vec![piece(1)], Fed::Nothing);
        assert_eq!((all, way.sent), ((4800, Goes::On), 4800));
        // From then on all goes at once.
        let more = vec![sound_at(48_000, 4800, &[0.1; 2])];
        assert_eq!(look(&mut way, more, Fed::Nothing), (1, Goes::On));
        // So does all of one that is short.
        let end = Fed::End(PlayEnd::Finished);
        let short = look(&mut Way::default(), vec![piece(0)], end);
        assert_eq!(short, (2400, Goes::On));
        // Whoever sends no more loses the strip, also before it began. It has the whole time
        // from the last that came.
        let mut way = Way::default();
        assert_eq!(look(&mut way, vec![], Fed::Nothing), (0, Goes::On));
        let mut at = |fed, at| take(&mut way, fed, &Fed::Nothing, at).1;
        assert_eq!(at(vec![piece(0)], now + LATE), Goes::On);
        let short = Duration::from_millis(1);
        assert_eq!(at(vec![], now + 2 * LATE - short), Goes::On);
        assert_eq!(at(vec![], now + 2 * LATE), Goes::Fails(PlayEnd::Late));
    }

    #[test]
    fn it_goes_on_until_all_of_it_was_heard() {
        let (mut way, now) = (Way::default(), Instant::now());
        let all = Fed::End(PlayEnd::Finished);
        let (samples, goes) = take(&mut way, vec![sound(0, &[0.1; 4])], &all, now);
        assert_eq!((samples.len(), goes), (4, Goes::On));
        way.heard(&head(0, Some(1)));
        assert_eq!(take(&mut way, vec![], &all, now + LATE).1, Goes::On);
        way.heard(&head(0, Some(2)));
        assert_eq!(take(&mut way, vec![], &all, now + LATE).1, Goes::Ended);
    }

    #[test]
    fn a_surface_hears_of_its_place_when_it_is_known() {
        let (mut way, now) = (Way::default(), Instant::now());
        // Else it would be further ahead than it may be, and lose the strip.
        assert_eq!(way.heard(&head(0, Some(0))), None);
        take(&mut way, vec![sound(100, &[0.1; 4])], &Fed::Nothing, now);
        assert_eq!(way.heard(&head(0, Some(1))), Some(101));
        // Of one that is over and was further on. It neither ends this one nor tells it.
        assert_eq!(way.heard(&head(7, Some(2))), None);
        assert_eq!(way.heard(&head(7, None)), None);
        assert_eq!((way.heard, way.is_lost), (1, false));
    }

    #[test]
    fn what_cannot_be_played_ends_it_and_nothing_of_it_is_heard() {
        let (mut way, now) = (Way::default(), Instant::now());
        let loudest = vec![sound(0, &[LOUDEST, -LOUDEST])];
        assert_eq!(take(&mut way, loudest, &Fed::Nothing, now).1, Goes::On);
        for louder in [4.1, -4.1] {
            let fed = vec![sound(1, &[0.1; 2]), sound(2, &[0.1, louder])];
            let ended = take(&mut Way::default(), fed, &Fed::Nothing, now);
            assert_eq!(ended, failed("it is louder than sound can be"));
        }
        assert_eq!(way.heard(&head(0, None)), None);
        let fed = vec![sound(1, &[0.1; 2])];
        let ended = take(&mut way, fed, &Fed::Nothing, now);
        assert_eq!(ended, failed("the sound had no room for it"));
    }

    #[test]
    fn each_playing_has_a_number_of_its_own() {
        let mut plays = Plays::default();
        assert_ne!(plays.number(), plays.number());
    }

    #[test]
    fn another_end_is_one_at_once() {
        let (mut way, now) = (Way::default(), Instant::now());
        let fed = vec![sound(0, &[0.1; 4])];
        let (_, goes) = take(&mut way, fed, &Fed::End(PlayEnd::Gone), now);
        assert_eq!(goes, Goes::Ended);
    }

    #[test]
    fn a_surface_is_late_when_nothing_was_left_for_long_enough() {
        let (mut way, began) = (Way::default(), Instant::now());
        let look = |way: &mut Way, fed, after| {
            let now = began + Duration::from_millis(after);
            take(way, fed, &Fed::Nothing, now).1
        };
        assert_eq!(look(&mut way, vec![], 0), Goes::On);
        assert_eq!(look(&mut way, vec![], 1999), Goes::On);
        // It sends again, and has the whole time again once that was heard.
        assert_eq!(look(&mut way, vec![sound(0, &[0.1; 4])], 1999), Goes::On);
        assert_eq!(look(&mut way, vec![], 9000), Goes::On);
        way.heard(&head(0, Some(2)));
        assert_eq!(look(&mut way, vec![], 9000), Goes::On);
        assert_eq!(look(&mut way, vec![], 10_999), Goes::On);
        assert_eq!(look(&mut way, vec![], 11_000), Goes::Fails(PlayEnd::Late));
    }
}
