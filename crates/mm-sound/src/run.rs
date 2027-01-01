//! From the first line to the last.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dstack_asio::{RunState, Status};
use mm_mix::{Controls, Mixer, Plan, PlanError};
use mm_plugins::PluginError;
use mm_site::{Site, SiteError};

use crate::card::Played;
use crate::hall::Cables;
use crate::wire::{FromSound, Now, Start, ToSound};

/// How often levels are told. Surfaces get them 30 times a second.
const LEVELS: Duration = Duration::from_millis(33);
/// How often it is looked how it stands.
const LOOK: Duration = Duration::from_secs(1);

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
    #[error("{0}")]
    Pipe(#[from] std::io::Error),
    /// Whoever starts it again gets a sound that is whole.
    #[error("the sound broke down in the card's thread")]
    Fault,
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
        Ok(ToSound::Change(_)) => return Err(SoundError::NoStart("it is a change".into())),
        Err(error) => return Err(SoundError::NoStart(error.to_string())),
    };
    let Start {
        set_up,
        settings,
        doors,
        card,
    } = *start;
    let site = Site::parse(&set_up)?;
    let plan = Plan::new(&site, &settings, &[])?;
    let chains = mm_plugins::enter(&plan.chains(), &doors)?;
    let Mixer { sound, controls } = plan.build(chains)?;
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
    match follow(&asks, controls, &site, &played, &mut to) {
        // Nobody listens any more, which may be seen before nobody speaks any more.
        Err(SoundError::Pipe(error)) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
        ended => ended,
    }
}

fn follow(
    asks: &Receiver<String>,
    mut controls: Controls,
    site: &Site,
    played: &Played,
    to: &mut impl Write,
) -> Result<(), SoundError> {
    let mut levels = Instant::now();
    let mut look = Instant::now();
    let mut told = None;
    loop {
        match asks.recv_timeout(levels.saturating_duration_since(Instant::now())) {
            Ok(line) => change(&mut controls, &line),
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let now = Instant::now();
        if levels <= now {
            levels = now + LEVELS;
            tell(to, &FromSound::Levels(heard(&controls, site)))?;
        }
        if look <= now {
            look = now + LOOK;
            let now = Some(stands(&played.status(), controls.broken())?);
            if now != told {
                told.clone_from(&now);
                now.map_or(Ok(()), |now| tell(to, &FromSound::Now(now)))?;
            }
        }
    }
}

/// The server knows what can be, so what cannot is an error of ours. The sound goes
/// on as it is.
fn change(controls: &mut Controls, line: &str) {
    let done = match serde_json::from_str(line) {
        Ok(ToSound::Change(changes)) => controls.change(&changes).map_err(|e| e.to_string()),
        Ok(ToSound::Start(_)) => Err("it plays already".to_owned()),
        Err(error) => Err(error.to_string()),
    };
    if let Err(error) = done {
        tracing::error!(error, "a change was not made");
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

fn stands(status: &Status, broken: Vec<(String, u64)>) -> Result<Now, SoundError> {
    if status.faults > 0 {
        return Err(SoundError::Fault);
    }
    Ok(Now {
        plays: status.state == RunState::Running,
        because: status.reason.as_ref().map(dstack_asio::Reason::text),
        late: status.late_callbacks,
        overloads: status.overloads,
        resets: status.resets,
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
            reason: Some(dstack_asio::Reason::Stalled),
            late_callbacks: 1,
            overloads: 2,
            resets: 3,
            ..Status::default()
        };
        let broken = vec![("voice".to_owned(), 4)];
        let now = stands(&status, broken.clone()).ok();
        let because = Some(dstack_asio::Reason::Stalled.text());
        let wanted = Now {
            plays: false,
            because,
            late: 1,
            overloads: 2,
            resets: 3,
            broken,
        };
        assert_eq!(now, Some(wanted));
        status.faults = 1;
        assert!(matches!(
            stands(&status, Vec::new()),
            Err(SoundError::Fault)
        ));
    }
}
