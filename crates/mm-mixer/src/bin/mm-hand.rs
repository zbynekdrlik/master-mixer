//! A surface for the command line: it shows how the mixer stands, sets one value, and
//! records the sound at places of the mixer, also where a mute shuts the way out.

use std::collections::{BTreeMap, HashSet};
use std::error::Error;
use std::fs::{File, TryLockError};
use std::io::{BufWriter, ErrorKind};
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
/// A WAV file says in 32 bits how long it is, and has a little before the sound.
const MOST_BYTES: u64 = 4_294_966_400;

#[derive(Parser)]
#[command(version, about)]
struct Arguments {
    /// The folder in which the mixer is installed: its port and its key are there
    #[arg(long, default_value = r"C:\ProgramData\master-mixer")]
    root: PathBuf,
    /// Where the mixer answers on this computer, when it is not as installed
    #[arg(long)]
    port: Option<u16>,
    #[command(subcommand)]
    what: What,
}

#[derive(Subcommand)]
enum What {
    /// Shows the mixer and how each strip stands
    Show,
    /// Sets one value, in the words of wstack-mixer: `set pa mute=true`, `set cg fader=-6`,
    /// `set hand1 device=gate on=false`, `set hand1 device=gate value=threshold_db to=-40`
    Set {
        strip: String,
        #[arg(required = true)]
        to: Vec<String>,
    },
    /// Writes the sound at places into a folder, a file for each. All begin at the same
    /// moment, as the mixer tells it: to a few milliseconds. It fails when a sample is missing,
    /// and leaves `.part` files then
    Record {
        #[arg(long, value_parser = seconds)]
        seconds: f64,
        #[arg(long)]
        into: PathBuf,
        /// `hand1@in`, `pa@after-fader`
        #[arg(required = true)]
        places: Vec<Tap>,
    },
}

fn seconds(text: &str) -> Result<f64, &'static str> {
    let seconds = text.parse().ok();
    let seconds = seconds.filter(|seconds: &f64| seconds.is_finite() && *seconds > 0.0);
    seconds.ok_or("it is a number above 0")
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

async fn run(Arguments { root, port, what }: Arguments) -> Result<(), Box<dyn Error>> {
    let installed = Installed::read(&root, PathBuf::new())?;
    let key = mm_mixer::write_key(&installed.keys)?;
    // To no other computer: the key would be read on the way.
    let port = port.unwrap_or(installed.listen.port());
    let at = format!("http://127.0.0.1:{port}");
    let (surface, live) = Surface::open(&at, &key, "mm-hand")?;
    let state = state(&surface).await?;
    match what {
        What::Show => show(&state)?,
        What::Set { strip, to } => {
            let list = state.mixer.set_up.version;
            let writes = vec![write(strip.clone(), &to)?];
            surface.set(list, "mm-hand", Rule::All, writes).await?;
            let state = self::state(&surface).await?;
            show_strip(&state, &strip)?;
            if let Some(why) = &state.mixer.because {
                println!("nobody hears it: {why}");
            }
        }
        What::Record {
            seconds,
            into,
            places,
        } => {
            if let Some(why) = &state.mixer.because {
                return Err(why.clone().into());
            }
            let mut before = HashSet::new();
            if let Some(twice) = places
                .iter()
                .find(|place| !before.insert(place.to_string()))
            {
                return Err(format!("{twice} is named twice").into());
            }
            record(&surface, live, seconds, &into, &places).await?;
        }
    }
    Ok(())
}

async fn state(surface: &Surface) -> Result<std::sync::Arc<State>, Box<dyn Error>> {
    let mut seen = surface.seen();
    let there = seen.wait_for(|seen| seen.state.is_some());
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
    (state.strips.iter()).try_for_each(|strip| show_strip(state, &strip.id))
}

fn show_strip(state: &State, strip: &str) -> serde_json::Result<()> {
    println!("{strip}: {}", serde_json::to_string(&state.at.get(strip))?);
    Ok(())
}

/// The words are those of a write in JSON. What is no JSON is a text.
fn write(strip: String, to: &[String]) -> Result<Write, Box<dyn Error>> {
    let mut all = Map::from_iter([("strip".to_owned(), Value::String(strip))]);
    for word in to {
        let (name, value) = word.split_once('=').ok_or("it is written name=value")?;
        let value = serde_json::from_str(value).unwrap_or_else(|_| value.into());
        if all.insert(name.into(), value).is_some() {
            return Err(format!("{name} is said twice").into());
        }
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
    let recording = Recording::new(into, names, seconds)?;
    let writes = std::thread::spawn(move || recording.run(&sounds));
    let mut given = Given::default();
    while !writes.is_finished() {
        let next = timeout(PATIENCE, live.recv()).await;
        match next.map_err(|_| format!("no sound came for {PATIENCE:?}"))? {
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
    #[error("{0}: the mixer began anew")]
    Anew(String),
    #[error("{0}: a WAV file does not hold that much")]
    TooLong(String),
    #[error("{0}: {1}")]
    File(PathBuf, hound::Error),
    #[error("the sound ended too soon")]
    Short,
}

/// What came of one place.
struct Heard {
    from: Moment,
    first: u64,
    /// The sample that comes next.
    next: u64,
    rate: u32,
    channels: u8,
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
    lock: File,
    path: PathBuf,
    /// The sample that comes next, and where it ends.
    next: u64,
    end: u64,
}

impl Recording {
    /// What was recorded before stays.
    fn new(into: PathBuf, names: Vec<String>, seconds: f64) -> Result<Self, NotWhole> {
        let recording = Self {
            into,
            names,
            seconds,
        };
        for name in &recording.names {
            let path = recording.path(name);
            is_free(&path).map_err(|error| NotWhole::File(path, error.into()))?;
        }
        Ok(recording)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.into.join(format!("{}.wav", name.replace(' ', "-")))
    }

    fn run(&self, sounds: &mpsc::Receiver<(usize, Moment, Sound)>) -> Result<(), NotWhole> {
        let mut heard = BTreeMap::new();
        // What came before each place had some.
        let mut before = Vec::new();
        while heard.len() < self.names.len() {
            before.push(self.hear(&mut heard, sounds)?);
        }
        let begins = heard.values().map(Heard::is_there_at);
        let begins = begins.fold(f64::NEG_INFINITY, f64::max);
        let mut tracks = Vec::new();
        for (name, heard) in self.names.iter().zip(heard.values()) {
            tracks.push(self.track(name, begins, heard)?);
        }
        let mut before = before.into_iter();
        while tracks.iter().any(|track| track.next < track.end) {
            let (nth, sound) = match before.next() {
                Some(piece) => piece,
                None => self.hear(&mut heard, sounds)?,
            };
            tracks[nth].write(&sound)?;
        }
        // They have their names once all are whole.
        let whole = tracks.into_iter().map(Track::finish);
        for (path, lock) in whole.collect::<Result<Vec<_>, _>>()? {
            let named = std::fs::rename(part(&path), &path);
            named.map_err(|error| NotWhole::File(path, error.into()))?;
            drop(lock);
        }
        Ok(())
    }

    /// The next piece, which goes on where the one before of its place ended.
    fn hear(
        &self,
        heard: &mut BTreeMap<usize, Heard>,
        sounds: &mpsc::Receiver<(usize, Moment, Sound)>,
    ) -> Result<(usize, Sound), NotWhole> {
        let (nth, from, sound) = sounds.recv().map_err(|_| NotWhole::Short)?;
        let (first, rate, channels) = (sound.first, sound.rate, sound.channels);
        let place = heard.entry(nth).or_insert(Heard {
            from,
            first,
            next: first,
            rate,
            channels,
        });
        let name = || self.names[nth].clone();
        if first > place.next {
            return Err(NotWhole::Hole(name(), first - place.next));
        }
        // After a crash the mixer counts from 0 again. It tells another moment for that, as it
        // does after a hole.
        if from != place.from || first < place.next {
            return Err(NotWhole::Anew(name()));
        }
        place.next += (sound.samples.len() / usize::from(channels)) as u64;
        Ok((nth, sound))
    }

    fn track(&self, name: &str, begins: f64, heard: &Heard) -> Result<Track, NotWhole> {
        let path = self.path(name);
        let spec = WavSpec {
            channels: heard.channels.into(),
            sample_rate: heard.rate,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        };
        let frames = (self.seconds * f64::from(heard.rate)).round() as u64;
        let bytes = frames.saturating_mul(4 * u64::from(heard.channels));
        if bytes > MOST_BYTES {
            return Err(NotWhole::TooLong(name.into()));
        }
        let failed = |error| NotWhole::File(path.clone(), error);
        let (file, lock) = take(&path).map_err(|error| failed(error.into()))?;
        let file = WavWriter::new(BufWriter::new(file), spec).map_err(failed)?;
        let next = heard.at(begins);
        Ok(Track {
            file,
            lock,
            path,
            next,
            end: next + frames,
        })
    }
}

fn part(path: &Path) -> PathBuf {
    path.with_added_extension("part")
}

fn is_free(path: &Path) -> std::io::Result<()> {
    if path.exists() {
        return Err(ErrorKind::AlreadyExists.into());
    }
    Ok(())
}

/// The file for what is to have this name once it is whole, without what somebody began and
/// never ended. Nobody else gets it as long as the second of the two is open.
fn take(path: &Path) -> std::io::Result<(File, File)> {
    let mut open = File::options();
    let file = (open.write(true).create(true).truncate(false)).open(part(path))?;
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => std::io::Error::other("somebody records it just now"),
        TryLockError::Error(error) => error,
    })?;
    // Whoever had it may have ended since, and then this is a whole recording.
    is_free(path)?;
    file.set_len(0)?;
    let lock = file.try_clone()?;
    Ok((file, lock))
}

impl Heard {
    /// In ms since 1970.
    fn is_there_at(&self) -> f64 {
        let past = self.first as f64 - self.from.sample as f64;
        self.from.at_ms as f64 + past * 1000.0 / f64::from(self.rate) + RISES_MS
    }

    /// The sample of this moment.
    fn at(&self, ms: f64) -> u64 {
        let past = (ms - self.from.at_ms as f64) * f64::from(self.rate) / 1000.0;
        self.from.sample.saturating_add_signed(past.round() as i64)
    }
}

impl Track {
    /// What is of this recording in a piece that goes on where the one before ended.
    fn write(&mut self, sound: &Sound) -> Result<(), NotWhole> {
        let channels = usize::from(sound.channels);
        for (at, frame) in (sound.first..).zip(sound.samples.chunks_exact(channels)) {
            if at != self.next || at == self.end {
                continue;
            }
            for sample in frame {
                let written = self.file.write_sample(*sample);
                written.map_err(|error| NotWhole::File(self.path.clone(), error))?;
            }
            self.next += 1;
        }
        Ok(())
    }

    /// The path that it is to have. Until then it stays taken.
    fn finish(self) -> Result<(PathBuf, File), NotWhole> {
        match self.file.finalize() {
            Ok(()) => Ok((self.path, self.lock)),
            Err(error) => Err(NotWhole::File(self.path, error)),
        }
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

    const NAMES: [&str; 2] = ["hand1@in", "pa@behind my eq"];
    /// Number 1000 of the second place was when number 0 of the first one was.
    const FROM: [Moment; 2] = [
        Moment {
            sample: 0,
            at_ms: 70_000,
        },
        Moment {
            sample: 1002,
            at_ms: 70_020,
        },
    ];

    /// Records so many seconds of these, each of the first place or of the second one.
    fn record(
        into: &Path,
        seconds: f64,
        sounds: Vec<(usize, Moment, Sound)>,
    ) -> Result<(), String> {
        let (to, from) = mpsc::channel();
        sounds.into_iter().for_each(|sound| to.send(sound).unwrap());
        drop(to);
        let recording = Recording::new(into.into(), NAMES.map(str::to_owned).into(), seconds);
        let done = recording.and_then(|recording| recording.run(&from));
        done.map_err(|why| why.to_string())
    }

    fn pieces<const N: usize>(all: [(usize, u64, u64); N]) -> Vec<(usize, Moment, Sound)> {
        all.map(|(nth, first, frames)| (nth, FROM[nth], sound(first, frames)))
            .into()
    }

    fn files(folder: &Path) -> Vec<String> {
        let all = std::fs::read_dir(folder).unwrap();
        let mut all: Vec<_> = all
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }

    #[test]
    fn all_begin_with_the_first_moment_that_each_has_in_full() {
        let folder = tempfile::tempdir().unwrap();
        // The second one begins later, and is there in full 10 samples after that.
        let sounds = pieces([
            (0, 3, 2),
            (0, 5, 12),
            (1, 1006, 11),
            (1, 1017, 8),
            (0, 17, 7),
            // More than is wanted, and what comes when one is complete.
            (1, 1025, 3),
            (1, 1028, 1),
            (0, 24, 5),
        ]);
        assert_eq!(record(folder.path(), 0.1, sounds.clone()), Ok(()));
        let names = ["hand1@in.wav", "pa@behind-my-eq.wav"];
        assert_eq!(files(folder.path()), names);
        for (name, first) in names.into_iter().zip([16, 1016]) {
            let mut file = WavReader::open(folder.path().join(name)).unwrap();
            assert_eq!((file.spec().channels, file.spec().sample_rate), (2, 100));
            let samples: Vec<f32> = file.samples().map(Result::unwrap).collect();
            assert_eq!(samples, sound(first, 10).samples);
        }
        let why = record(folder.path(), 0.1, sounds).unwrap_err();
        assert!(why.contains("hand1@in.wav"), "what is there stays: {why}");
        assert_eq!(files(folder.path()), names);
    }

    #[test]
    fn what_is_not_whole_has_no_name_of_a_recording() {
        let begin = [(0, 0, 15), (1, 1000, 14)];
        let with = |more: (usize, u64, u64)| pieces([begin[0], begin[1], more]);
        let again = |nth, sample, first| {
            let at_ms = 75_000;
            (nth, Moment { sample, at_ms }, sound(first, 30))
        };
        let anew = "hand1@in: the mixer began anew";
        for (sounds, why) in [
            (with((1, 1016, 9)), "pa@behind my eq: 2 samples are missing"),
            (
                [pieces(begin), vec![again(0, 16, 16)]].concat(),
                "hand1@in: 1 samples are missing",
            ),
            // Also where the numbers would fit again.
            (with((0, 0, 30)), anew),
            ([pieces(begin), vec![again(0, 0, 0)]].concat(), anew),
            ([pieces(begin), vec![again(0, 15, 15)]].concat(), anew),
            (with((0, 15, 5)), "the sound ended too soon"),
            (pieces([begin[0]]), "the sound ended too soon"),
        ] {
            let folder = tempfile::tempdir().unwrap();
            assert_eq!(record(folder.path(), 0.1, sounds), Err(why.into()));
            let files = files(folder.path());
            assert!(files.iter().all(|name| name.ends_with(".wav.part")));
        }
    }

    #[test]
    fn nobody_else_writes_into_a_recording() {
        let folder = tempfile::tempdir().unwrap();
        let sounds = || pieces([(0, 0, 30), (1, 1000, 30)]);
        let begun = folder.path().join("pa@behind-my-eq.wav.part");
        std::fs::write(&begun, [1; 9000]).unwrap();
        let other = File::open(&begun).unwrap();
        other.lock().unwrap();
        let why = record(folder.path(), 0.1, sounds()).unwrap_err();
        assert!(why.ends_with("somebody records it just now"), "{why}");
        assert_eq!(other.metadata().unwrap().len(), 9000);
        // Whoever began it is gone.
        drop(other);
        assert_eq!(record(folder.path(), 0.1, sounds()), Ok(()));
        let whole = folder.path().join("pa@behind-my-eq.wav");
        assert!(whole.metadata().unwrap().len() < 1000);
    }

    /// Somebody opens the file, the recording in it gets its name, and only then is it free.
    #[test]
    fn a_whole_recording_is_never_emptied() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("pa@in.wav");
        for file in [&path, &part(&path)] {
            std::fs::write(file, [1; 90]).unwrap();
        }
        let why = take(&path).unwrap_err();
        assert_eq!(why.kind(), ErrorKind::AlreadyExists);
        assert_eq!(part(&path).metadata().unwrap().len(), 90);
    }

    #[test]
    fn a_recording_fits_into_its_file() {
        // 800 bytes a second.
        let most = 5_368_708.0;
        let why = [
            (most, "the sound ended too soon"),
            (most + 1.0, "hand1@in: a WAV file does not hold that much"),
        ];
        for (seconds, why) in why {
            let folder = tempfile::tempdir().unwrap();
            let sounds = pieces([(0, 0, 1), (1, 1000, 1)]);
            assert_eq!(record(folder.path(), seconds, sounds), Err(why.into()));
        }
        assert_eq!(seconds("0.5"), Ok(0.5));
        for no in ["0", "-1", "NaN", "inf", "long"] {
            assert!(seconds(no).is_err(), "{no}");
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
        for (to, name) in [
            ("mute=true mute=false", "mute"),
            ("mute=true strip=cg", "strip"),
        ] {
            assert_eq!(words(to), Err(format!("{name} is said twice")));
        }
    }
}
