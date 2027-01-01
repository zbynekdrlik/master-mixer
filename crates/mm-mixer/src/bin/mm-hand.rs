//! A surface for the command line: it shows how the mixer stands, sets one value, and
//! records the sound at places of the mixer, also where a mute shuts the way out.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use hound::{SampleFormat, WavSpec, WavWriter};
use mm_mixer::Installed;
use mm_site::Tap;
use serde_json::{Map, Value};
use tokio::time::timeout;
use wstack_mixer::follow::{Live, Surface};
use wstack_mixer::{Frame, Given, Moment, Rule, Sound, State, Use, Wanted, Wish, Wishes, Write};

/// So long it waits for the mixer, and for sound.
const PATIENCE: Duration = Duration::from_secs(5);
/// The mixer lets the sound of a place rise from silence, which is over by then.
const RISES_MS: f64 = 100.0;

#[derive(Parser)]
#[command(version, about)]
struct Arguments {
    /// The folder in which the mixer is installed: its port and its key are there
    #[arg(long, default_value = r"C:\ProgramData\master-mixer")]
    root: PathBuf,
    /// Where the mixer answers, when it is not on this computer
    #[arg(long)]
    at: Option<String>,
    #[command(subcommand)]
    what: What,
}

#[derive(Subcommand)]
enum What {
    /// Shows the mixer and how each strip stands
    Show,
    /// Sets one value, in the words of wstack-mixer: `set pa mute=true`, `set cg fader=-6`,
    /// `set hand1 device=gate on=false`
    Set {
        strip: String,
        #[arg(required = true)]
        to: Vec<String>,
    },
    /// Writes the sound at places into a folder, a file for each. All begin at the same
    /// moment, as the mixer tells it: to a few milliseconds. It fails when a sample is missing
    Record {
        #[arg(long)]
        seconds: f64,
        #[arg(long)]
        into: PathBuf,
        /// `hand1@in`, `pa@after-fader`
        #[arg(required = true)]
        places: Vec<Tap>,
    },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run(Arguments::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(Arguments { root, at, what }: Arguments) -> Result<(), Box<dyn Error>> {
    let installed = Installed::read(&root, PathBuf::new())?;
    let key = mm_mixer::write_key(&installed.keys)?;
    let at = at.unwrap_or_else(|| format!("http://127.0.0.1:{}", installed.listen.port()));
    let (surface, live) = Surface::open(&at, &key, "mm-hand")?;
    let state = state(&surface).await?;
    match what {
        What::Show => show(&state)?,
        What::Set { strip, to } => {
            let list = state.mixer.set_up.version;
            let writes = vec![write(strip, &to)?];
            surface.set(list, "mm-hand", Rule::All, writes).await?;
        }
        What::Record {
            seconds,
            into,
            places,
        } => {
            if let Some(why) = &state.mixer.because {
                return Err(why.clone().into());
            }
            record(&surface, live, seconds, &into, &places).await?;
        }
    }
    Ok(())
}

async fn state(surface: &Surface) -> Result<std::sync::Arc<State>, Box<dyn Error>> {
    let mut seen = surface.seen();
    let there = seen.wait_for(|seen| seen.away.is_none() && seen.state.is_some());
    if let Ok(there) = timeout(PATIENCE, there).await
        && let Some(state) = &there?.state
    {
        return Ok(state.clone());
    }
    let away = seen.borrow().away.clone();
    Err(away
        .unwrap_or_else(|| "the mixer does not answer".into())
        .into())
}

fn show(state: &State) -> serde_json::Result<()> {
    println!("{}", serde_json::to_string(&state.mixer)?);
    for strip in &state.strips {
        let now = serde_json::to_string(&state.at.get(&strip.id))?;
        println!("{}: {now}", strip.id);
    }
    Ok(())
}

/// The words are those of a write in JSON. What is no JSON is a text.
fn write(strip: String, to: &[String]) -> Result<Write, Box<dyn Error>> {
    let mut all = Map::from_iter([("strip".to_owned(), Value::String(strip))]);
    for word in to {
        let (name, value) = word.split_once('=').ok_or("it is written name=value")?;
        let value = serde_json::from_str(value).unwrap_or_else(|_| value.into());
        all.insert(name.into(), value);
    }
    Ok(serde_json::from_value(all.into())?)
}

async fn record(
    surface: &Surface,
    mut live: tokio::sync::mpsc::Receiver<Live>,
    seconds: f64,
    into: &Path,
    places: &[Tap],
) -> Result<(), Box<dyn Error>> {
    let wish = |tap: &Tap| {
        let tap = tap.to_string();
        let (strip, place) = tap.split_once('@')?;
        Some(Wish {
            strip: strip.into(),
            place: place.into(),
            to: Use::Recording,
        })
    };
    let sound = places.iter().filter_map(wish).collect();
    surface.wish(Wishes {
        sound,
        ..Wishes::default()
    });
    // The disk may take its time, and the sound is not to wait for it.
    let (to, sounds) = mpsc::channel();
    let (into, names) = (into.to_owned(), places.iter().map(Tap::to_string).collect());
    let writes = std::thread::spawn(move || Recording::new(into, names, seconds).run(&sounds));
    let mut given = Given::default();
    while !writes.is_finished() {
        match timeout(PATIENCE, live.recv()).await? {
            Some(Live::Given(now)) => {
                let failed = now.sound.iter().find_map(|wanted| wanted.failed.as_ref());
                if let Some(why) = failed.or(now.error.as_ref()) {
                    return Err(why.message.clone().into());
                }
                given = now;
            }
            Some(Live::Frame(Frame::Sound(sound))) => {
                let is = |wanted: &Wanted| wanted.number == Some(sound.number);
                if let Some(nth) = given.sound.iter().position(is)
                    && let Some(from) = given.sound[nth].from
                {
                    // It may just have ended.
                    let _ = to.send((nth, from, sound));
                }
            }
            Some(Live::Frame(_)) => {}
            Some(Live::Lost) | None => return Err("the mixer is gone".into()),
        }
    }
    drop(to);
    let written = writes.join().map_err(|_| "the files were not written")?;
    Ok(written?)
}

/// Why a recording is none.
#[derive(Debug, thiserror::Error)]
enum NotWhole {
    #[error("{0}: {1} samples are missing")]
    Hole(String, u64),
    #[error("{0}: {1}")]
    File(PathBuf, hound::Error),
    #[error("the sound ended too soon")]
    Short,
}

/// The sounds of some places, from the first moment on that all of them have in full. Each
/// place has numbers of its own for its samples, and says when one of them was.
struct Recording {
    into: PathBuf,
    names: Vec<String>,
    seconds: f64,
}

struct Track {
    file: WavWriter<BufWriter<File>>,
    path: PathBuf,
    /// The sample that comes next, and where it ends.
    next: u64,
    end: u64,
}

impl Recording {
    fn new(into: PathBuf, names: Vec<String>, seconds: f64) -> Self {
        Self {
            into,
            names,
            seconds,
        }
    }

    fn run(&self, sounds: &mpsc::Receiver<(usize, Moment, Sound)>) -> Result<(), NotWhole> {
        // What came before each place had some.
        let mut before = Vec::new();
        let mut firsts = BTreeMap::new();
        while firsts.len() < self.names.len() {
            let (nth, from, sound) = sounds.recv().map_err(|_| NotWhole::Short)?;
            let first = sound.first as f64 - from.sample as f64;
            let per_ms = f64::from(sound.rate) / 1000.0;
            let begins = from.at_ms as f64 + first / per_ms + RISES_MS;
            firsts
                .entry(nth)
                .or_insert((begins, from, sound.rate, sound.channels));
            before.push((nth, sound));
        }
        let begins = firsts.values().map(|(begins, ..)| *begins);
        let begins = begins.fold(f64::NEG_INFINITY, f64::max);
        let mut tracks = Vec::new();
        for (name, (_, from, rate, channels)) in self.names.iter().zip(firsts.values()) {
            let past = (begins - from.at_ms as f64) * f64::from(*rate) / 1000.0;
            let first = from.sample.saturating_add_signed(past.round() as i64);
            tracks.push(self.track(name, first, *rate, *channels)?);
        }
        let more = std::iter::from_fn(|| sounds.recv().ok());
        let more = more.map(|(nth, _, sound)| (nth, sound));
        for (nth, sound) in before.into_iter().chain(more) {
            tracks[nth].write(&self.names[nth], &sound)?;
            if tracks.iter().all(|track| track.next == track.end) {
                return tracks.into_iter().try_for_each(Track::finish);
            }
        }
        Err(NotWhole::Short)
    }

    fn track(&self, name: &str, first: u64, rate: u32, channels: u8) -> Result<Track, NotWhole> {
        let path = self.into.join(format!("{}.wav", name.replace(' ', "-")));
        let spec = WavSpec {
            channels: channels.into(),
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        };
        // What was recorded before stays.
        let file = File::create_new(&path).map_err(hound::Error::from);
        let file = file.and_then(|file| WavWriter::new(BufWriter::new(file), spec));
        Ok(Track {
            file: file.map_err(|error| NotWhole::File(path.clone(), error))?,
            path,
            next: first,
            end: first + (self.seconds * f64::from(rate)).round() as u64,
        })
    }
}

impl Track {
    fn write(&mut self, name: &str, sound: &Sound) -> Result<(), NotWhole> {
        let channels = usize::from(sound.channels);
        let end = sound.first + (sound.samples.len() / channels) as u64;
        if end <= self.next || self.next == self.end {
            return Ok(());
        }
        if sound.first > self.next {
            return Err(NotWhole::Hole(name.into(), sound.first - self.next));
        }
        let end = end.min(self.end);
        let [from, to] = [self.next, end].map(|at| (at - sound.first) as usize * channels);
        for sample in &sound.samples[from..to] {
            let written = self.file.write_sample(*sample);
            written.map_err(|error| NotWhole::File(self.path.clone(), error))?;
        }
        self.next = end;
        Ok(())
    }

    fn finish(self) -> Result<(), NotWhole> {
        let written = self.file.finalize();
        written.map_err(|error| NotWhole::File(self.path, error))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use hound::WavReader;
    use serde_json::json;

    use super::*;

    /// A hundred in a second, and each sample says which one it is: 7.0 and -7.0.
    fn sound(first: u64, frames: u64) -> Sound {
        let samples = (first..first + frames).flat_map(|at| [at as f32, -(at as f32)]);
        Sound {
            number: 0,
            rate: 100,
            channels: 2,
            first,
            samples: samples.collect(),
        }
    }

    /// Records a tenth of a second of these, each of the first place or of the second one.
    /// Number 1000 of the second place was when number 0 of the first one was.
    fn record(into: &Path, sounds: Vec<(usize, Sound)>) -> Result<[Vec<f32>; 2], String> {
        let (to, from) = mpsc::channel();
        for (nth, sound) in sounds {
            let (sample, at_ms) = [(0, 70_000), (1002, 70_020)][nth];
            to.send((nth, Moment { sample, at_ms }, sound)).unwrap();
        }
        drop(to);
        let names = ["hand1@in", "pa@behind my eq"];
        let recording = Recording::new(into.into(), names.map(str::to_owned).into(), 0.1);
        recording.run(&from).map_err(|why| why.to_string())?;
        Ok(["hand1@in.wav", "pa@behind-my-eq.wav"].map(|name| {
            let mut file = WavReader::open(into.join(name)).unwrap();
            assert_eq!((file.spec().channels, file.spec().sample_rate), (2, 100));
            file.samples().map(Result::unwrap).collect()
        }))
    }

    #[test]
    fn all_begin_with_the_first_moment_that_each_has_in_full() {
        let folder = tempfile::tempdir().unwrap();
        // The second one begins later, and is there in full 10 samples after that.
        let sounds = vec![
            (0, sound(3, 2)),
            (0, sound(5, 12)),
            (1, sound(1006, 11)),
            (1, sound(1017, 8)),
            (0, sound(17, 7)),
            // More than is wanted, and what comes when one is complete.
            (1, sound(1025, 3)),
            (1, sound(1028, 1)),
            (0, sound(24, 5)),
        ];
        let written = record(folder.path(), sounds.clone()).unwrap();
        assert_eq!(written, [16, 1016].map(|first| sound(first, 10).samples));
        let why = record(folder.path(), sounds).unwrap_err();
        assert!(why.contains("hand1@in.wav"), "what is there stays: {why}");
    }

    #[test]
    fn what_has_a_hole_is_no_recording() {
        let all = (0, sound(0, 20));
        for (sounds, why) in [
            (
                vec![all.clone(), (1, sound(1000, 14)), (1, sound(1016, 9))],
                "pa@behind my eq: 2 samples are missing",
            ),
            (vec![all.clone()], "the sound ended too soon"),
            (vec![all, (1, sound(1000, 19))], "the sound ended too soon"),
        ] {
            let folder = tempfile::tempdir().unwrap();
            assert_eq!(record(folder.path(), sounds).unwrap_err(), why);
        }
    }

    #[test]
    fn a_write_is_said_in_words() {
        let words = |to: &str| {
            let to: Vec<_> = to.split(' ').map(str::to_owned).collect();
            write("pa".into(), &to).map_err(|why| why.to_string())
        };
        for (to, wanted) in [
            ("mute=true", json!({"strip": "pa", "mute": true})),
            ("fader=-6.5", json!({"strip": "pa", "fader": -6.5})),
            (
                "device=eq on=false",
                json!({"strip": "pa", "device": "eq", "on": false}),
            ),
        ] {
            let wanted: Write = serde_json::from_value(wanted).unwrap();
            assert_eq!(words(to), Ok(wanted));
        }
        assert_eq!(words("mute"), Err("it is written name=value".into()));
        assert!(words("loud=1").is_err());
    }
}
