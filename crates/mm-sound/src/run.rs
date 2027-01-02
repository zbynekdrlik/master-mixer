//! From the first line to the last.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dstack_asio::{Reason, RunState, Status};
use mm_dfb::{FilterError, Filters};
use mm_mix::{Controls, Mixer, Plan, PlanError};
use mm_plugins::PluginError;
use mm_settings::What;
use mm_site::{Site, SiteError};

use crate::card::Played;
use crate::ears::Listening;
use crate::fades::{Fade, Fades};
use crate::hall::Cables;
use crate::players::Players;
use crate::wire::{Filtered, FromSound, Now, Start, ToSound};

/// How often what the listeners heard is taken.
const TAKES: Duration = Duration::from_millis(10);
/// How often levels are told, and it is looked whether it plays. Surfaces get them 30 times
/// a second.
const LEVELS: Duration = Duration::from_millis(30);
/// How often the log is told how long the blocks took.
const MINUTE: Duration = Duration::from_secs(60);
/// How often it is told at most that a number went up, and how often what the filters do.
const SECOND: Duration = Duration::from_secs(1);
/// How often the log is told what the filters did. dfb judges itself by looks of this length.
const REPORTS: Duration = Duration::from_secs(10);
/// So long a driver may take for one call. Opening a card takes seconds.
const HANGS: Duration = Duration::from_secs(20);

/// Why it ended by itself.
#[derive(Debug, thiserror::Error)]
pub enum SoundError {
    #[error("the first line is no start: {0}")]
    NoStart(String),
    #[error(transparent)]
    Site(#[from] SiteError),
    #[error(transparent)]
    Plan(#[from] PlanError),
    #[error(transparent)]
    Plugin(#[from] PluginError),
    #[error(transparent)]
    Filter(#[from] FilterError),
    #[error("{0}")]
    Pipe(#[from] std::io::Error),
    /// Whoever starts it again gets a sound that is whole.
    #[error("the sound broke down in the card's thread")]
    Fault,
    /// Only another process can open the card again.
    #[error("the card's driver does not come back: {0}")]
    Driver(String),
}

/// Plays what the first line says until `from` or `to` ends.
///
/// # Errors
///
/// Says why it cannot begin or go on.
pub fn run(from: impl Read + Send + 'static, mut to: impl Write) -> Result<(), SoundError> {
    let mut lines = BufReader::new(from).lines();
    let first = lines
        .next()
        .ok_or_else(|| SoundError::NoStart("nothing came".into()))??;
    let start = match serde_json::from_str(&first) {
        Ok(ToSound::Start(start)) => start,
        Ok(_) => return Err(SoundError::NoStart("it is something else".into())),
        Err(error) => return Err(SoundError::NoStart(error.to_string())),
    };
    let Start {
        set_up,
        settings,
        doors,
        network,
        card,
    } = *start;
    let site = Site::parse(&set_up)?;
    let plan = Plan::new(&site, &settings, &[])?;
    let chains = mm_plugins::enter(&plan.chains(), &doors)?;
    let sound = (site.rate, site.block);
    let (relays, filters) = mm_dfb::open(&plan.filters(), sound, &network)?;
    let Mixer {
        sound,
        controls,
        listeners,
    } = plan.build(chains, relays)?;
    let listening = Listening::new(listeners, site.rate);
    let cables = Cables::new(&site, &sound, &controls);
    let home = Arc::new(Mutex::new(Some(sound)));
    tracing::info!(?card, "the sound begins");
    let played = Played::start(card, &site, cables, home)?;

    let (asked, asks) = mpsc::channel();
    std::thread::Builder::new()
        .name("asked".into())
        .spawn(move || {
            for line in lines.map_while(Result::ok) {
                if asked.send(line).is_err() {
                    return;
                }
            }
        })?;
    let ways = Ways {
        fades: Fades::new(site.rate, site.block),
        players: Players::default(),
        filters,
    };
    match follow(&asks, (controls, listening, ways), &site, &played, &mut to) {
        // Nobody listens any more, which may be seen before nobody speaks any more.
        Err(SoundError::Pipe(error)) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
        ended => ended,
    }
}

fn follow(
    asks: &Receiver<String>,
    (mut controls, mut listening, mut ways): (Controls, Listening, Ways),
    site: &Site,
    played: &Played,
    to: &mut impl Write,
) -> Result<(), SoundError> {
    let mut due = Instant::now();
    let mut levels = due;
    let mut told: Option<(Instant, Now)> = None;
    let (mut logged, mut looked, mut reported) = (due, due, due);
    loop {
        match asks.recv_timeout(due.saturating_duration_since(Instant::now())) {
            Ok(line) => {
                asked(&mut controls, &mut listening, &mut ways, &line);
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let at = Instant::now();
        due = at + TAKES;
        ways.fades.look(&mut controls, at);
        for word in listening.take(&controls, crate::ears::Now::look) {
            tell(to, &word)?;
        }
        if !is_due(&mut levels, at) {
            continue;
        }
        tell(to, &FromSound::Levels(heard(&controls, site)))?;
        let playing = ways.players.heard(&controls);
        if !playing.is_empty() {
            tell(to, &FromSound::Playing(playing))?;
        }
        if let Some(call) = played.hangs(HANGS) {
            return Err(SoundError::Driver(format!("it hangs in {call}")));
        }
        if is_time(&mut logged, at, MINUTE) {
            let took = played.takes.look();
            tracing::info!(?took, "how long the blocks took");
        }
        if is_time(&mut looked, at, SECOND)
            && let Some(filters) = &mut ways.filters
        {
            tell(to, &filtered(filters))?;
        }
        if is_time(&mut reported, at, REPORTS) {
            for line in ways.filters.iter_mut().flat_map(Filters::report) {
                tracing::info!(line, "dfb");
            }
        }
        let longest_us = played.takes.longest_us();
        let now = stands(&played.status(), controls.broken(), longest_us)?;
        if (told.as_ref()).is_none_or(|(before, told)| is_news(told, &now, at - *before)) {
            tell(to, &FromSound::Now(now.clone()))?;
            told = Some((at, now));
        }
    }
}

/// Whether levels are told now, which are `due` then or since. Windows wakes a thread 64
/// times a second, so each time comes late, and what is late is not added up. The looks
/// themselves stay apart, as [`Fades`] takes a few of them without a block for a card that
/// stands still.
fn is_due(due: &mut Instant, at: Instant) -> bool {
    let is = at >= *due;
    if is {
        *due = (*due + LEVELS).max(at);
    }
    is
}

/// Whether `long` is over since the `last` time, which is `at` then.
fn is_time(last: &mut Instant, at: Instant, long: Duration) -> bool {
    let is = at.duration_since(*last) >= long;
    if is {
        *last = at;
    }
    is
}

/// Whether it is told how it stands, so long after it was told the last time.
fn is_news(told: &Now, now: &Now, after: Duration) -> bool {
    let plays = |now: &Now| (now.plays, now.because.clone());
    plays(told) != plays(now) || (told != now && after >= SECOND)
}

/// What goes on by itself once it was asked for, and the filters beside the sound.
struct Ways {
    fades: Fades,
    players: Players,
    filters: Option<Filters>,
}

/// The server knows what can be, so what cannot is an error of ours. The sound goes
/// on as it is.
fn asked(controls: &mut Controls, listening: &mut Listening, ways: &mut Ways, line: &str) {
    let done = match serde_json::from_str(line) {
        Ok(ToSound::Change(changes)) => {
            for change in &changes {
                if let What::FaderDb(_) = change.what {
                    ways.fades.end(&change.strip);
                }
            }
            let done = controls.change(&changes).map_err(|e| e.to_string());
            if let (Ok(()), Some(filters)) = (&done, &ways.filters) {
                filters.change(&changes);
            }
            done
        }
        Ok(ToSound::Listen(places)) => {
            listening.want(controls, &places);
            Ok(())
        }
        Ok(ToSound::Fade {
            strip,
            from,
            to,
            ms,
        }) => {
            let fade = Fade {
                from,
                to,
                long: Duration::from_millis(ms.into()),
                began: Instant::now(),
            };
            ways.fades.begin(strip, fade);
            Ok(())
        }
        Ok(ToSound::Play { strip, play }) => ways.players.play(controls, &strip, play),
        Ok(ToSound::Feed { strip, samples }) => ways.players.feed(controls, &strip, &samples),
        Ok(ToSound::Stop { strip }) => ways.players.stop(controls, &strip),
        Ok(ToSound::Start(_)) => Err("it plays already".to_owned()),
        Err(error) => Err(error.to_string()),
    };
    if let Err(error) = done {
        tracing::error!(error, "what was asked for was not done");
    }
}

fn filtered(filters: &mut Filters) -> FromSound {
    let all = filters.look().into_iter().map(|does| Filtered {
        strip: does.strip,
        device: does.device,
        does: does.word,
        takes_db: does.takes_db,
        past: does.past,
        is_out: does.is_out,
    });
    FromSound::Filters {
        all: all.collect(),
        unused: filters.unused().map(str::to_owned),
    }
}

fn tell(to: &mut impl Write, word: &FromSound) -> std::io::Result<()> {
    let mut line = serde_json::to_string(word)?;
    line.push('\n');
    to.write_all(line.as_bytes())?;
    to.flush()
}

fn heard(controls: &Controls, site: &Site) -> Vec<[f32; 2]> {
    let strips = site
        .strips
        .iter()
        .filter_map(|strip| controls.strip(&strip.id));
    let levels = strips.map(|strip| {
        let level = controls
            .graph
            .level(strip.at(astack_graph::Place::AfterMute));
        level.map(|level| level as f32)
    });
    levels.collect()
}

fn stands(status: &Status, broken: Vec<(String, u64)>, longest_us: u64) -> Result<Now, SoundError> {
    if status.faults > 0 {
        return Err(SoundError::Fault);
    }
    if let Some(reason @ Reason::Parked) = &status.reason {
        return Err(SoundError::Driver(reason.text()));
    }
    Ok(Now {
        plays: status.state == RunState::Running,
        because: status.reason.as_ref().map(Reason::text),
        late: status.late_callbacks,
        overloads: status.overloads,
        resets: status.resets,
        longest_us,
        broken,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_card_says_is_told() {
        let mut status = Status {
            state: RunState::Waiting,
            reason: Some(Reason::Stalled),
            late_callbacks: 1,
            overloads: 2,
            resets: 3,
            ..Status::default()
        };
        let broken = vec![("voice".to_owned(), 4)];
        let now = stands(&status, broken.clone(), 4).ok();
        let because = Some(Reason::Stalled.text());
        let wanted = Now {
            plays: false,
            because,
            late: 1,
            overloads: 2,
            resets: 3,
            longest_us: 4,
            broken,
        };
        assert_eq!(now, Some(wanted));
        let parked = Status {
            reason: Some(Reason::Parked),
            ..Status::default()
        };
        assert!(stands(&parked, Vec::new(), 0).is_err());
        status.faults = 1;
        assert!(matches!(
            stands(&status, Vec::new(), 0),
            Err(SoundError::Fault)
        ));
    }

    #[test]
    fn what_comes_late_is_not_added_up() {
        let begun = Instant::now();
        let mut due = begun;
        // Ten seconds in which Windows wakes it 64 times each.
        let ticks = (0..640).map(|tick| begun + Duration::from_micros(15_625 * tick));
        let told = ticks.filter(|at| is_due(&mut due, *at)).count();
        // With what is late added up it would be 320.
        assert_eq!(told, 333);
        // After a long stop it goes on from now, and it is due at the very moment.
        let at = due + Duration::from_secs(9);
        let next = [Duration::ZERO, Duration::ZERO, LEVELS / 2, LEVELS, LEVELS];
        assert_eq!(
            next.map(|after| is_due(&mut due, at + after)),
            [true, true, false, true, false]
        );
    }

    #[test]
    fn it_is_time_once_in_so_long() {
        let begun = Instant::now();
        let mut last = begun;
        let after = [59, 60, 61, 119, 120].map(Duration::from_secs);
        let is = after.map(|after| is_time(&mut last, begun + after, MINUTE));
        assert_eq!(is, [false, true, false, false, true]);
    }

    #[test]
    fn a_number_waits_and_a_stop_does_not() {
        let plays = Now {
            plays: true,
            ..Now::default()
        };
        let late = Now {
            late: 1,
            ..plays.clone()
        };
        let stops = Now {
            because: Some("the card is gone".into()),
            ..plays.clone()
        };
        assert!(is_news(&plays, &Now::default(), Duration::ZERO));
        assert!(is_news(&plays, &stops, Duration::ZERO));
        assert!(!is_news(&plays, &late, SECOND - TAKES));
        assert!(is_news(&plays, &late, SECOND));
        assert!(!is_news(&plays, &plays, SECOND));
    }
}
