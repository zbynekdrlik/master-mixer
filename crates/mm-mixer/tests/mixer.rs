//! The whole mixer without a card: this test as a surface, the mixer, its process
//! with the sound, and that of a plug-in.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::pin::pin;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use astack_dynamics::GateSettings;
use mm_mixer::{Child, Installed, KeyError, Mixer, Setup, Status};
use mm_settings::{DeviceSettings, PluginState, Settings, StripSettings, Values};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::Receiver;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use wstack_mixer::follow::{Live, NotDone, Playing, Surface};
use wstack_mixer::{
    DeviceState, End, Frame, Level, Play, PlayEnd, Reason, Rule, State, Takes, Use, Value, What,
    Wish, Wishes, Write,
};

const PROGRAM: &str = env!("CARGO_BIN_EXE_mm-mixer");
const KEY: &str = "a-key-that-may-do-everything";
const LONG: Duration = Duration::from_secs(30);
/// Every input hears 0.5, and the plug-in makes a quarter of it.
const VOICE: f64 = -18.06;
/// And this is heard when it is not there.
const WITHOUT: f64 = -26.02;
const BAND: f64 = -6.02;
const SILENCE: f64 = f64::NEG_INFINITY;
const COMPUTER_FILE: &str = "site/computer.toml";
const HALL_FILE: &str = "site/hall.toml";
const KEYS: &str = "site/keys.json";
/// As an import out of the set leaves them. The mixer writes its own beside them.
const SETTINGS: &str = "data/settings.json";
const OWN_SETTINGS: &str = concat!("data/settings.", env!("CARGO_PKG_VERSION"), ".json");
const ON: &str = "data/on.json";
const HALL: &str = r#"
name = "Test"
rate = 48000
block = 256

[[strip]]
id = "voice"
name = "Voice"
kind = "input"
card = [1]
devices = [{ id = "gate", own = "gate" }, { id = "eq", plugin = "astack-testplug", without_db = -20 }]

[[strip]]
id = "band"
name = "Band"
kind = "input"
card = [2, 3]
replaces = "old band"

[[strip]]
id = "hall"
name = "Hall"
kind = "bus"
strips = ["voice@after-mute", "band@after-mute"]

[[output]]
name = "Hall"
card = [1, 2]
from = "hall@after-mute"
"#;

/// An installed mixer, switched on.
struct Stage {
    folder: tempfile::TempDir,
}

impl Stage {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let plugin = astack_testplug::install(folder.path()).unwrap();
        let stage = Self { folder };
        for folder in ["site", "data"] {
            std::fs::create_dir(stage.path(folder)).unwrap();
        }
        let state = astack_testplug::Settings {
            gain: 0.25,
            ..astack_testplug::Settings::default()
        };
        // It lets through what is louder than -1 dB, so nothing when it is on.
        let gate = GateSettings {
            threshold_db: -1.0,
            return_db: 0.0,
            attack_ms: 1.0,
            hold_ms: 1.0,
            release_ms: 1.0,
            floor_db: -120.0,
            look_ahead_ms: 0.0,
            flip: false,
            keyed: false,
        };
        let device = |id: &str, on, values| (id.to_owned(), DeviceSettings { on, values });
        let strip = |devices| StripSettings {
            trim_db: 0.0,
            pan: 0.0,
            fader_db: Some(0.0),
            muted: false,
            devices,
        };
        let voice = BTreeMap::from([
            device("gate", false, Values::Gate(gate)),
            device("eq", true, Values::Plugin(PluginState(state.to_state()))),
        ]);
        let strips = [
            ("voice", strip(voice)),
            ("band", strip(BTreeMap::new())),
            ("hall", strip(BTreeMap::new())),
        ];
        let settings = Settings {
            strips: strips.map(|(id, strip)| (id.to_owned(), strip)).into(),
        };
        let plugin = plugin.display();
        let computer = format!(
            "port = 0\ncard = {{ clock = {{ hears = 0.5 }} }}\n\
             [plugins]\nastack-testplug = '{plugin}'\n"
        );
        stage.write(COMPUTER_FILE, &computer);
        stage.write(HALL_FILE, HALL);
        stage.write(SETTINGS, &serde_json::to_string(&settings).unwrap());
        stage.write(KEYS, &format!("{{\"write\": \"{KEY}\"}}"));
        stage.write(ON, "true");
        stage
    }

    /// The same with a strip that a surface can play into.
    fn with_song() -> Self {
        let stage = Self::new();
        let song = "[[strip]]\nid = \"song\"\nname = \"Song\"\nkind = \"input\"\nplayer = true\n";
        stage.write(HALL_FILE, &format!("{HALL}\n{song}"));
        let mut settings = stage.settings();
        let strip = settings.strips["band"].clone();
        settings.strips.insert("song".into(), strip);
        stage.write(SETTINGS, &serde_json::to_string(&settings).unwrap());
        stage
    }

    /// The same with a multiband compressor for the band, which ends at 200 and 9000 Hz.
    fn with_bands() -> Self {
        let stage = Self::new();
        let band = "card = [2, 3]\n";
        let devices = "devices = [{ id = \"bands\", own = \"multiband\" }]\n";
        assert!(HALL.contains(band));
        stage.write(HALL_FILE, &HALL.replace(band, &format!("{band}{devices}")));
        let one = serde_json::json!({
            "above_db": 0, "above_ratio": 0, "below_db": -80, "below_ratio": 0,
            "attack_ms": 30, "release_ms": 300,
        });
        let bands = serde_json::json!({ "on": true, "values": { "multiband": {
            "low_hz": 200, "high_hz": 9000, "low": one, "mid": one, "high": one,
        }}});
        let mut settings = stage.settings();
        let devices = &mut settings.strips.get_mut("band").unwrap().devices;
        devices.insert("bands".into(), serde_json::from_value(bands).unwrap());
        stage.write(SETTINGS, &serde_json::to_string(&settings).unwrap());
        stage
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).unwrap();
    }

    fn setup(&self) -> Setup {
        let installed = Installed::read(self.folder.path(), PROGRAM.into());
        installed.unwrap().setup
    }

    /// What the mixer has written, and until then what there was.
    fn settings(&self) -> Settings {
        let text = std::fs::read(self.path(OWN_SETTINGS));
        let text = text.or_else(|_| std::fs::read(self.path(SETTINGS)));
        serde_json::from_slice(&text.unwrap()).unwrap()
    }

    /// What the mixer or the sound wrote into its log.
    fn log(&self, program: &str) -> String {
        let Ok(files) = std::fs::read_dir(self.path("logs")) else {
            return String::new();
        };
        let files = files.map(|file| file.unwrap());
        let of = files.filter(|file| file.file_name().to_str().unwrap().starts_with(program));
        of.map(|file| std::fs::read_to_string(file.path()).unwrap())
            .collect()
    }
}

/// A surface, and what it drives.
struct Hall {
    mixer: Arc<Mixer>,
    address: String,
    served: JoinHandle<()>,
    hand: Hand,
}

impl Hall {
    async fn new(stage: &Stage) -> Self {
        Self::of(stage.setup(), stage).await
    }

    async fn of(setup: Setup, stage: &Stage) -> Self {
        let mixer = Arc::new(Mixer::start(setup).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let keys = mm_mixer::keys(&stage.path(KEYS)).unwrap();
        let serves = Arc::clone(&mixer);
        let served = tokio::spawn(async move { serves.serve(listener, keys).await.unwrap() });
        let hand = Hand::new(&address).await;
        Self {
            mixer,
            address,
            served,
            hand,
        }
    }

    /// Ends the mixer as a program does that is told to.
    async fn end(self) {
        self.served.abort();
        assert!(self.served.await.unwrap_err().is_cancelled());
        drop(Arc::into_inner(self.mixer).unwrap());
    }

    async fn until_child(&self, what: &str, is: impl Fn(Child) -> bool) -> Child {
        let end = Instant::now() + LONG;
        while !is(self.mixer.child()) {
            assert!(Instant::now() < end, "{what}: {:?}", self.mixer.child());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.mixer.child()
    }
}

struct Hand {
    surface: Surface,
    live: Receiver<Live>,
}

impl Hand {
    async fn new(address: &str) -> Self {
        let address = format!("http://{address}");
        let (surface, live) = Surface::open(&address, KEY, "test").unwrap();
        surface.wish(Wishes {
            peaks: true,
            ..Wishes::default()
        });
        let hand = Self { surface, live };
        hand.until("it is there", |_| true).await;
        hand
    }

    async fn until(&self, what: &str, is: impl Fn(&State) -> bool) -> Arc<State> {
        let mut seen = self.surface.seen();
        let is = |state: &Arc<State>| is(state);
        let found = seen.wait_for(|seen| seen.state.as_ref().is_some_and(is));
        let found = timeout(LONG, found).await;
        let found = found.unwrap_or_else(|_| panic!("{what}"));
        found.unwrap().state.clone().unwrap()
    }

    /// Peaks may come a little before the word that it plays.
    async fn until_ready(&self) -> Arc<State> {
        self.until("it is ready", |state| state.mixer.ready).await
    }

    fn state(&self) -> Arc<State> {
        self.surface.seen().borrow().state.clone().unwrap()
    }

    async fn set(&self, rule: Rule, writes: Vec<(&str, What)>) -> Result<Vec<usize>, NotDone> {
        let writes = writes.into_iter().map(|(strip, what)| Write {
            strip: strip.into(),
            what,
        });
        let list = self.state().mixer.set_up.version;
        let left = self
            .surface
            .set(list, "test", rule, writes.collect())
            .await?;
        Ok(left.iter().map(|left| left.write).collect())
    }

    async fn all(&self, writes: Vec<(&str, What)>) {
        assert_eq!(self.set(Rule::All, writes).await, Ok(vec![]));
    }

    /// Waits until voice and band are heard like this, in dB.
    async fn until_heard(&mut self, voice: f64, band: f64) {
        let close = |is: f32, wanted: f64| match wanted {
            SILENCE => is < -90.0,
            _ => (f64::from(is) - wanted).abs() < 0.02,
        };
        let mut last = None;
        let heard = async {
            loop {
                let Some(live) = self.live.recv().await else {
                    panic!("the surface ended")
                };
                if let Live::Frame(Frame::Peaks { peaks, .. }) = live {
                    let wanted = [voice, voice, band, band];
                    if peaks.len() == 6 && { peaks.iter().zip(wanted) }
                        .all(|(is, db)| close(*is, db))
                    {
                        return;
                    }
                    last = Some(peaks);
                }
            }
        };
        let heard = timeout(LONG, heard).await;
        assert!(heard.is_ok(), "{voice} and {band} wanted: {last:?}");
    }
}

impl Hand {
    /// The rate is that of the hall.
    async fn play(&self, from: u64) -> Result<Playing, NotDone> {
        let play = Play {
            set_up: self.state().mixer.set_up.version,
            strip: "song".into(),
            by: "test".into(),
            rate: 48_000,
            channels: 2,
        };
        self.surface.play(play, from).await
    }

    /// Waits until the song is as loud as this, left and right.
    async fn until_song(&mut self, wanted: [f64; 2]) {
        let heard = async {
            while let Some(live) = self.live.recv().await {
                let Live::Frame(Frame::Peaks { peaks, .. }) = live else {
                    continue;
                };
                let is = [peaks[6], peaks[7]].map(f64::from);
                let close = |(is, wanted): (f64, f64)| match wanted {
                    SILENCE => is < -90.0,
                    _ => (is - wanted).abs() < 0.02,
                };
                if is.into_iter().zip(wanted).all(close) {
                    return;
                }
            }
            panic!("the surface ended")
        };
        let heard = timeout(LONG, heard).await;
        assert!(heard.is_ok(), "{wanted:?}");
    }
}

/// So many seconds of a song that is 0.5 left and 0.25 right.
fn song(seconds: f64) -> Vec<f32> {
    [0.5, 0.25].repeat((seconds * 48_000.0) as usize)
}

const SONG: [f64; 2] = [-6.02, -12.04];

#[tokio::test]
async fn a_surface_plays_into_a_strip_and_knows_how_far_it_is() {
    let stage = Stage::with_song();
    let mut hall = Hall::new(&stage).await;
    let state = hall.hand.until_ready().await;
    let can: Vec<_> = state.strips.iter().map(|s| s.can.play.clone()).collect();
    let takes = Takes {
        rates: vec![48_000],
        channels: 2,
    };
    assert_eq!(can, [None, None, None, Some(takes)]);
    hall.hand.until_song([SILENCE; 2]).await;
    // Twice, as the second one has nothing of the first.
    for from in [96_000, 0] {
        let mut playing = hall.hand.play(from).await.unwrap();
        let began = Instant::now();
        let mut head = playing.head();
        assert_eq!(head.borrow().heard, from);
        let sends = async {
            playing.send(&song(1.5)).await.unwrap();
            playing.finish().await
        };
        let (end, ()) = tokio::join!(timeout(LONG, sends), hall.hand.until_song(SONG));
        let end = end.unwrap();
        assert_eq!(end, PlayEnd::Finished);
        // All of it was heard. On a busy computer its clock is behind, and it takes longer.
        let took = began.elapsed().as_secs_f64();
        assert!(took > 1.4, "{took}");
        let ended = head.wait_for(|head| head.end.is_some()).await.unwrap();
        // The last place that is told is a little before the end.
        let heard = ended.heard - from;
        assert!((48_000..=72_000).contains(&heard), "{heard}");
        drop(ended);
        hall.hand.until_song([SILENCE; 2]).await;
    }
}

#[tokio::test]
async fn a_surface_that_stops_is_quiet_and_one_that_sends_nothing_loses_the_strip() {
    let stage = Stage::with_song();
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_ready().await;
    let mut playing = hall.hand.play(0).await.unwrap();
    playing.send(&song(0.4)).await.unwrap();
    hall.hand.until_song(SONG).await;
    assert_eq!(playing.stop().await, PlayEnd::Stopped);
    hall.hand.until_song([SILENCE; 2]).await;

    let mut playing = hall.hand.play(0).await.unwrap();
    playing.send(&song(0.4)).await.unwrap();
    let began = Instant::now();
    let mut head = playing.head();
    let ended = head.wait_for(|head| head.end.is_some());
    let ended = timeout(LONG, ended).await.unwrap().unwrap().clone();
    assert_eq!((ended.end, ended.heard), (Some(PlayEnd::Late), 19_200));
    // All of it was heard, and then it had its time.
    let took = began.elapsed().as_secs_f64();
    assert!(took > 2.3, "{took}");
    hall.hand.play(0).await.unwrap();
}

/// As a program does that forgets what its numbers mean.
#[tokio::test]
async fn what_is_louder_than_sound_can_be_is_not_played() {
    let stage = Stage::with_song();
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_ready().await;
    let mut playing = hall.hand.play(0).await.unwrap();
    playing.send(&song(0.2)).await.unwrap();
    hall.hand.until_song(SONG).await;
    let loud: Vec<f32> = song(0.2).iter().map(|sample| sample * 32_768.0).collect();
    playing.send(&loud).await.unwrap();
    let mut head = playing.head();
    let ended = head.wait_for(|head| head.end.is_some());
    let end = timeout(LONG, ended).await.unwrap().unwrap().end.clone();
    let why = "it is louder than sound can be";
    assert_eq!(end, Some(PlayEnd::Failed(why.into())));
    // Until it is quiet, nothing of it was heard.
    loop {
        let live = timeout(LONG, hall.hand.live.recv()).await.unwrap();
        if let Some(Live::Frame(Frame::Peaks { peaks, .. })) = live {
            assert!(peaks[6] < -6.0, "{peaks:?}");
            if peaks[6] < -90.0 {
                break;
            }
        }
    }
}

#[tokio::test]
async fn a_surface_is_told_that_the_sound_it_plays_into_is_gone() {
    let stage = Stage::with_song();
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_ready().await;
    for is_off in [false, true] {
        let mut playing = hall.hand.play(0).await.unwrap();
        playing.send(&song(0.4)).await.unwrap();
        hall.hand.until_song(SONG).await;
        if is_off {
            assert_eq!(ask(&hall.address, "POST /api/off", "").await.0, 200);
        } else {
            signal(hall.mixer.child().process.unwrap(), "-KILL");
        }
        let mut head = playing.head();
        let ended = head.wait_for(|head| head.end.is_some());
        let end = timeout(LONG, ended).await.unwrap().unwrap().end.clone();
        let why = if is_off {
            "the mixer is switched off"
        } else {
            "the sound ended and is started again"
        };
        assert_eq!(end, Some(PlayEnd::Failed(why.into())));
        if is_off {
            let Err(NotDone::Refused(no)) = hall.hand.play(0).await else {
                panic!("it plays")
            };
            assert_eq!((no.code, no.message.as_str()), (Reason::Unavailable, why));
        } else {
            hall.until_child("another one", |child| child.starts == 2)
                .await;
            hall.hand.until_ready().await;
        }
    }
}

/// As a crash would, or a program that hangs.
fn signal(process: u32, signal: &str) {
    let process = process.to_string();
    #[cfg(unix)]
    let mut command = Command::new("kill");
    #[cfg(unix)]
    command.args([signal, &process]);
    #[cfg(windows)]
    let mut command = Command::new("taskkill");
    #[cfg(windows)]
    command
        .args(["/F", "/PID", &process])
        .stdout(std::process::Stdio::null());
    assert!(command.status().unwrap().success(), "{signal}");
}

fn device(device: &str, on: bool) -> What {
    let device = device.into();
    What::Device { device, on }
}

#[tokio::test]
async fn a_surface_sees_what_there_is_and_how_it_stands() {
    let stage = Stage::new();
    let hall = Hall::new(&stage).await;
    let state = hall.hand.until_ready().await;
    assert_eq!(state.mixer.because, None);
    let about = (
        state.mixer.version.as_str(),
        state.mixer.set_up.name.as_str(),
    );
    assert_eq!(about, (env!("CARGO_PKG_VERSION"), "Test"));
    let strips: Vec<_> = (state.strips.iter())
        .map(|strip| (strip.id.as_str(), strip.name.as_str(), strip.into.join(" ")))
        .collect();
    let strip = |id, name, into: &str| (id, name, into.to_owned());
    assert_eq!(
        strips,
        [
            strip("voice", "Voice", "hall"),
            strip("band", "Band", "hall"),
            strip("hall", "Hall", "")
        ]
    );
    assert_eq!(state.strips[1].replaces, ["old band"]);
    let devices: Vec<_> = { state.strips[0].devices.iter() }
        .map(|device| (device.id.as_str(), device.name.as_str()))
        .collect();
    assert_eq!(devices, [("gate", "Gate"), ("eq", "astack-testplug")]);
    let voice = &state.at["voice"];
    assert_eq!(voice.fader, Some(Value::is(Level::Db(0.0))));
    let on = |id: &str| {
        (
            voice.devices[id].on.clone(),
            voice.devices[id].state.clone(),
        )
    };
    assert_eq!(on("gate"), (Value::is(false), DeviceState::Runs));
    assert_eq!(on("eq"), (Value::is(true), DeviceState::Runs));
}

#[tokio::test]
async fn what_a_surface_writes_is_heard_and_kept() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    let hand = &mut hall.hand;
    hand.until_heard(VOICE, BAND).await;
    hand.all(vec![
        ("voice", What::Trim(3.0)),
        ("voice", What::Fader(Level::Db(-10.0))),
        ("band", What::Mute(true)),
    ])
    .await;
    hand.until_heard(VOICE - 7.0, SILENCE).await;
    let state = hand.state();
    let fader = Some(Value::by(Level::Db(-10.0), "test"));
    assert_eq!(state.at["voice"].fader, fader);
    // A gate that lets nothing through, and out again.
    hand.all(vec![
        ("voice", device("gate", true)),
        ("band", What::Mute(false)),
    ])
    .await;
    hand.until_heard(SILENCE, BAND).await;
    hand.all(vec![
        ("voice", device("gate", false)),
        ("band", What::Fader(Level::Down)),
    ])
    .await;
    hand.until_heard(VOICE - 7.0, SILENCE).await;
    assert_eq!(
        hand.state().at["band"].fader,
        Some(Value::by(Level::Down, "test"))
    );

    hall.end().await;
    let settings = stage.settings();
    let voice = &settings.strips["voice"];
    assert_eq!((voice.trim_db, voice.fader_db), (3.0, Some(-10.0)));
    assert_eq!(settings.strips["band"].fader_db, None);
}

/// The plug-in has its gain at 1 while it is on, and its cut takes all away while the voice
/// is muted.
#[tokio::test]
async fn a_plug_in_hears_of_its_switch_and_of_the_mute() {
    let stage = Stage::new();
    let told = "plugin = \"astack-testplug\", switch = \"Gain\", mute = \"Cut\"";
    // Here the band is what comes out of the plug-in, before the mute.
    let hall = HALL.replace("plugin = \"astack-testplug\"", told);
    let band = "kind = \"input\"\ncard = [2, 3]";
    assert!(hall.contains(told) && hall.contains(band));
    let hall = hall.replace(band, "kind = \"bus\"\nstrips = [\"voice@before-fader\"]");
    stage.write(HALL_FILE, &hall);
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(BAND, BAND).await;
    for _ in 0..2 {
        hall.hand.all(vec![("voice", What::Mute(true))]).await;
        hall.hand.until_heard(SILENCE, SILENCE).await;
        hall.hand.all(vec![("voice", What::Mute(false))]).await;
        hall.hand.until_heard(BAND, BAND).await;
    }
    assert!(hall.mixer.status().unset.is_empty());
    hall.hand.all(vec![("voice", What::Mute(true))]).await;
    hall.end().await;
    // From the beginning.
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(SILENCE, SILENCE).await;
    hall.end().await;

    let text = std::fs::read_to_string(stage.path(HALL_FILE)).unwrap();
    stage.write(HALL_FILE, &text.replace("\"Cut\"", "\"Muted\""));
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(SILENCE, BAND).await;
    let end = Instant::now() + LONG;
    while hall.mixer.status().unset.is_empty() {
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let unset: Vec<_> = hall.mixer.status().unset.into_iter().collect();
    assert!(
        matches!(&unset[..], [it] if it.starts_with("voice: Muted of astack-testplug ")),
        "{unset:?}"
    );
}

#[tokio::test]
async fn a_surface_gets_loudness_and_the_sound_of_a_place() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    let hand = &mut hall.hand;
    hand.until_heard(VOICE, BAND).await;
    let state = hand.state();
    let band = &state.strips[1];
    assert_eq!(band.loudness, ["before-fader", "after-mute"]);
    let places: Vec<&str> = band.sound.iter().map(|place| place.id.as_str()).collect();
    assert_eq!(places, ["in", "before-fader", "after-fader", "after-mute"]);
    hand.all(vec![("band", What::Fader(Level::Db(-20.0)))])
        .await;
    // It glides there.
    hand.until_heard(VOICE, BAND - 20.0).await;
    let wish = |place: &str| Wish {
        strip: "band".into(),
        place: place.into(),
        to: Use::Listening,
    };
    hand.surface.wish(Wishes {
        loudness: true,
        sound: vec![wish("before-fader"), wish("after-fader")],
        ..Wishes::default()
    });
    let (mut numbers, mut from) = (Vec::new(), None);
    let (mut loud, mut heard) = (None, [0, 0]);
    let all = async {
        while loud.is_none() || heard.iter().any(|heard| *heard < 50) {
            match hand.live.recv().await.unwrap() {
                Live::Given(given) => {
                    numbers = given.sound.iter().map(|wanted| wanted.number).collect();
                    from = given.sound[0].from;
                }
                Live::Frame(Frame::Loudness { places, .. }) => {
                    // Of the band before the fader, which the voice does not touch. In
                    // the first three seconds nobody knows, and that is no silence.
                    let band = places.get(2).copied();
                    assert_ne!(band.map(|loud| loud.short), Some(f32::NEG_INFINITY));
                    loud = band.filter(|loud| loud.short.is_finite());
                }
                Live::Frame(Frame::Sound(sound)) => {
                    let nth = numbers
                        .iter()
                        .position(|number| *number == Some(sound.number));
                    let nth = nth.unwrap();
                    assert_eq!((sound.rate, sound.channels), (48_000, 2));
                    let high = [0.5, 0.05][nth];
                    // It comes in from silence, so the first ones are quieter.
                    let is = |sample: &f32| (sample.abs() - high).abs() < 1e-3;
                    assert!(
                        sound
                            .samples
                            .iter()
                            .all(|sample| sample.abs() < high + 1e-3)
                    );
                    heard[nth] += i32::from(sound.samples.iter().all(is));
                }
                _ => {}
            }
        }
    };
    timeout(LONG, all).await.unwrap();
    assert!((loud.unwrap().short - -3.0).abs() < 1.0, "{loud:?}");

    // Whoever comes later is told a later sample, and when that was.
    let mut later = Hand::new(&hall.address).await;
    later.surface.wish(Wishes {
        sound: vec![wish("before-fader")],
        ..Wishes::default()
    });
    let moment = async {
        loop {
            if let Some(Live::Given(given)) = later.live.recv().await
                && let Some(from) = given.sound.first().and_then(|wanted| wanted.from)
            {
                return from;
            }
        }
    };
    let (from, moment) = (from.unwrap(), timeout(LONG, moment).await.unwrap());
    let ms = (moment.sample - from.sample) as f64 / 48.0;
    let by_the_clock = (moment.at_ms - from.at_ms) as f64;
    assert!(
        ms > 0.0 && (ms - by_the_clock).abs() < 100.0,
        "{ms} {by_the_clock}"
    );

    // After a crash it goes on by itself.
    let first = hall.mixer.child();
    signal(first.process.unwrap(), "-KILL");
    hall.until_child("another one", |child| child.starts == 2)
        .await;
    while !hall.hand.state().mixer.ready {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    while hall.hand.live.try_recv().is_ok() {}
    let goes_on = async {
        while !matches!(
            hall.hand.live.recv().await,
            Some(Live::Frame(Frame::Sound(_)))
        ) {}
    };
    timeout(LONG, goes_on).await.unwrap();
}

#[tokio::test]
async fn somebody_at_the_command_line_sets_and_records() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(VOICE, BAND).await;
    let root = stage.folder.path();
    let port = hall.address.split(':').next_back().unwrap().to_owned();
    // What it says, or why it fails.
    let hand = async |words: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mm-hand"));
        command.arg("--root").arg(root).args(["--port", &port]);
        command.current_dir(root).args(words.split(' '));
        let ended = tokio::task::spawn_blocking(move || command.output());
        let ended = ended.await.unwrap().unwrap();
        let text = |said| String::from_utf8(said).unwrap().trim().to_owned();
        if ended.status.success() {
            Ok(text(ended.stdout))
        } else {
            Err(text(ended.stderr))
        }
    };
    let set = hand("set band fader=-20").await.unwrap();
    assert!(set.starts_with("band: ") && set.contains("-20"), "{set}");
    assert_eq!(set.lines().count(), 1, "{set}");
    hand("set hall mute=true").await.unwrap();
    let shown = hand("show").await.unwrap();
    let lines: Vec<_> = shown.lines().collect();
    assert_eq!(lines.len(), 4, "{shown}");
    assert!(lines[0].contains(r#""ready":true"#), "{shown}");
    assert_eq!(lines[2], set);
    // It glides there.
    hall.hand.until_heard(VOICE, BAND - 20.0).await;

    let places = "band@in band@after-fader hall@after-mute";
    // A busy computer holds up the clock that stands in for the card, and then samples are
    // missing. So it is tried again, into another folder, as long as it says that.
    let record = async |seconds: f64, begun: &(dyn Fn() + Sync)| {
        for nth in 1..=10 {
            let into = format!("{seconds}-{nth}");
            std::fs::create_dir(stage.path(&into)).unwrap();
            let words = format!("record --seconds {seconds} --into {into} {places}");
            let file = stage.path(&format!("{into}/band@in.wav.part"));
            let ended = {
                let mut ends = pin!(hand(&words));
                let mut is_begun = false;
                loop {
                    tokio::select! {
                        ended = &mut ends => break ended,
                        () = tokio::time::sleep(Duration::from_millis(5)) => {}
                    }
                    if !is_begun && file.exists() {
                        is_begun = true;
                        begun();
                    }
                }
            };
            if !matches!(&ended, Err(why) if why.contains("samples are missing")) {
                return (ended, into, words);
            }
        }
        panic!("there is a hole in each");
    };
    let (ended, into, words) = record(0.3, &|| {}).await;
    assert_eq!(
        ended,
        Ok(String::new()),
        "{:?} {:?}",
        hall.mixer.child(),
        hall.mixer.status()
    );
    for (place, level) in places.split(' ').zip([0.5, 0.05, 0.0]) {
        let file = stage.path(&format!("{into}/{place}.wav"));
        let mut file = hound::WavReader::open(file).unwrap();
        assert_eq!(file.spec().sample_rate, 48_000);
        let samples: Vec<f32> = file.samples().map(Result::unwrap).collect();
        assert_eq!(samples.len(), 2 * 14_400, "{place}");
        let is = |sample: &f32| (sample.abs() - level).abs() < 1e-3;
        assert!(samples.iter().all(is), "{place}: {:?}", &samples[..4]);
    }

    let fails = async |words: &str, part: &str| {
        let why = hand(words).await.unwrap_err();
        assert!(why.contains(part), "{words}: {why}");
    };
    fails(&words, "band@in.wav").await;
    fails("record --seconds 1 --into . band@in band@in", "named twice").await;
    fails("record --seconds 1 --into . nobody@in", "nobody").await;
    fails("set nobody mute=true", "nobody").await;
    fails("set band loud=1", "loud").await;
    // The sound crashes meanwhile, and the one that comes then counts from 0 again.
    let crash = || signal(hall.mixer.child().process.unwrap(), "-KILL");
    let (ended, into, _) = record(8.0, &crash).await;
    assert!(
        ended.clone().unwrap_err().contains("the mixer began anew"),
        "{ended:?}"
    );
    assert!(!stage.path(&format!("{into}/band@in.wav")).exists());

    assert_eq!(ask(&hall.address, "POST /api/off", "").await.0, 200);
    fails("record --seconds 1 --into . band@in", "switched off").await;
    let set = hand("set band mute=true").await.unwrap();
    assert!(
        set.contains("nobody hears it: the mixer is switched off"),
        "{set}"
    );
    hall.end().await;
    fails("show", "").await;
}

#[tokio::test]
async fn every_place_can_be_heard_at_once() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    let hand = &mut hall.hand;
    hand.until_heard(VOICE, BAND).await;
    let places = (hand.state().strips.iter())
        .flat_map(|strip| {
            strip
                .sound
                .iter()
                .map(|place| (strip.id.clone(), place.id.clone()))
        })
        .collect::<Vec<_>>();
    assert_eq!(places.len(), 12);
    let sound = places.into_iter().map(|(strip, place)| Wish {
        strip,
        place,
        to: Use::Recording,
    });
    hand.surface.wish(Wishes {
        sound: sound.collect(),
        ..Wishes::default()
    });
    let mut heard = std::collections::BTreeSet::new();
    let all = async {
        while heard.len() < 12 {
            if let Live::Frame(Frame::Sound(sound)) = hand.live.recv().await.unwrap() {
                heard.insert(sound.number);
            }
        }
    };
    let all = timeout(LONG, all).await;
    assert!(all.is_ok(), "{heard:?}");
}

fn value(device: &str, value: &str, to: f64) -> What {
    let (device, value) = (device.into(), value.into());
    What::Setting { device, value, to }
}

#[tokio::test]
async fn a_device_of_ours_is_set_while_it_plays_and_stays_so() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    let hand = &mut hall.hand;
    hand.all(vec![("voice", device("gate", true))]).await;
    hand.until_heard(SILENCE, BAND).await;
    let gate = |hand: &Hand| hand.state().at["voice"].devices["gate"].clone();
    let floor = |hand: &Hand| gate(hand).values["floor_db"].clone();
    assert_eq!(floor(hand), Value::is(-120.0));
    // It is not opened so, and lets through a tenth.
    hand.all(vec![
        ("voice", value("gate", "floor_db", -20.0)),
        ("voice", value("gate", "hold_ms", 5.0)),
    ])
    .await;
    assert_eq!(floor(hand), Value::by(-20.0, "test"));
    assert_eq!(gate(hand).on, Value::by(true, "test"));
    hand.until_heard(VOICE - 20.0, BAND).await;
    for (wrong, why) in [
        (value("gate", "floor_db", 1.0), Reason::OutOfRange),
        (value("gate", "look_ahead_ms", 1.0), Reason::Cannot),
        (value("eq", "Gain", 1.0), Reason::Cannot),
    ] {
        let both = vec![
            ("voice", value("gate", "floor_db", -40.0)),
            ("voice", wrong),
        ];
        let Err(NotDone::Refused(no)) = hand.set(Rule::All, both).await else {
            panic!("it was taken")
        };
        assert_eq!(no.code, why);
    }
    assert_eq!(floor(hand), Value::by(-20.0, "test"));
    signal(hall.mixer.child().process.unwrap(), "-KILL");
    hall.until_child("another one", |child| child.starts == 2)
        .await;
    hall.hand.until_heard(VOICE - 20.0, BAND).await;
    hall.end().await;
    let Values::Gate(gate) = stage.settings().strips["voice"].devices["gate"].values else {
        panic!("it is a gate")
    };
    assert_eq!((gate.floor_db, gate.hold_ms), (-20.0, 5.0));
}

#[tokio::test]
async fn two_values_of_a_device_that_go_only_together_are_set_together() {
    let stage = Stage::with_bands();
    let hall = Hall::new(&stage).await;
    let hand = &hall.hand;
    hand.until_ready().await;
    let (low, high) = (
        |to| ("band", value("bands", "low_hz", to)),
        |to| ("band", value("bands", "high_hz", to)),
    );
    let ends = || {
        let bands = hand.state().at["band"].devices["bands"].values.clone();
        ["low_hz", "high_hz"].map(|id| match bands[id] {
            Value::Is { is, .. } => is,
            _ => panic!("{id} is not known"),
        })
    };
    // The first one alone would be over the other one.
    hand.all(vec![low(10_000.0), high(12_000.0)]).await;
    assert_eq!(ends(), [10_000.0, 12_000.0]);
    let wrong = || vec![("voice", What::Mute(true)), low(15_000.0), high(11_000.0)];
    let Err(NotDone::Refused(no)) = hand.set(Rule::All, wrong()).await else {
        panic!("it was taken")
    };
    assert_eq!(no.code, Reason::OutOfRange);
    assert!(no.message.contains("write 1"), "{}", no.message);
    assert!(no.message.contains("crossover"), "{}", no.message);
    let muted = || hand.state().at["voice"].mute.clone();
    assert_eq!(
        (ends(), muted()),
        ([10_000.0, 12_000.0], Some(Value::is(false)))
    );
    // What can be done of it is done.
    assert_eq!(hand.set(Rule::Each, wrong()).await, Ok(vec![1]));
    let now = (ends(), muted());
    assert_eq!(now, ([10_000.0, 11_000.0], Some(Value::by(true, "test"))));
    hall.end().await;
    let settings = stage.settings();
    let Values::Multiband(bands) = &settings.strips["band"].devices["bands"].values else {
        panic!("it has other values")
    };
    assert_eq!((bands.low_hz, bands.high_hz), (10_000.0, 11_000.0));
    assert!(settings.strips["voice"].muted);
    // The sound took all that it was told.
    assert!(!stage.log("sound").contains("ERROR"));
}

#[tokio::test]
async fn a_plug_in_is_switched_while_it_plays_and_stays_so() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    let hand = &mut hall.hand;
    hand.until_heard(VOICE, BAND).await;
    // Both at once, and the answer says how it is then.
    hand.all(vec![
        ("band", What::Mute(true)),
        ("voice", device("eq", false)),
    ])
    .await;
    let eq = |hand: &Hand| {
        let eq = hand.state().at["voice"].devices["eq"].clone();
        (eq.on, eq.state)
    };
    assert_eq!(eq(hand), (Value::by(false, "test"), DeviceState::Runs));
    // It makes a quarter of it.
    hand.until_heard(BAND, SILENCE).await;
    signal(hall.mixer.child().process.unwrap(), "-KILL");
    hall.until_child("another one", |child| child.starts == 2)
        .await;
    hall.hand.until_heard(BAND, SILENCE).await;
    hall.end().await;
    assert!(!stage.settings().strips["voice"].devices["eq"].on);

    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(BAND, SILENCE).await;
    hall.hand.all(vec![("voice", device("eq", true))]).await;
    hall.hand.until_heard(VOICE, SILENCE).await;
}

#[tokio::test]
async fn a_ramp_goes_there_in_its_time_and_a_finger_ends_it() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    let hand = &mut hall.hand;
    hand.until_heard(VOICE, BAND).await;
    let list = hand.state().mixer.set_up.version;
    let ramp = |strip, to, ms| hand.surface.ramp(list, "scene", strip, to, ms);
    let began = Instant::now();
    ramp("band", Level::Db(-20.0), 600).await.unwrap();
    ramp("voice", Level::Down, 60_000).await.unwrap();
    let on_its_way = |state: &State| {
        let fader = state.at["band"].fader.as_ref().and_then(Value::get);
        matches!(fader, Some(Level::Db(db)) if (-19.0..-1.0).contains(db))
    };
    hand.until("it is on its way", on_its_way).await;
    let end = |strip: &'static str| {
        move |state: &State| {
            let ramp = state.at[strip].ramp.as_ref();
            ramp.is_some_and(|ramp| ramp.end.is_some())
        }
    };
    let state = hand.until("its end", end("band")).await;
    assert!(began.elapsed() >= Duration::from_millis(590));
    let band = &state.at["band"];
    assert_eq!(band.fader, Some(Value::by(Level::Db(-20.0), "scene")));
    assert_eq!(band.ramp.as_ref().unwrap().end, Some(End::Reached));

    // A mute is no finger on the fader.
    let fader = |state: &State, strip: &str| {
        let fader = state.at[strip].fader.as_ref().and_then(Value::get);
        fader.copied().unwrap()
    };
    hand.all(vec![
        ("voice", What::Mute(true)),
        ("voice", What::Mute(false)),
    ])
    .await;
    let before = fader(&hand.state(), "voice");
    hand.until("it goes on", |state| fader(state, "voice") != before)
        .await;
    hand.all(vec![("voice", What::Fader(Level::Db(-3.0)))])
        .await;
    let voice = &hand.state().at["voice"];
    let ended = Some(End::Ended("test".into()));
    assert_eq!(voice.ramp.as_ref().unwrap().end, ended);
    hand.until_heard(VOICE - 3.0, BAND - 20.0).await;
    // It stays there.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let stays = Some(Value::by(Level::Db(-3.0), "test"));
    assert_eq!(hand.state().at["voice"].fader, stays);
    // The next one begins where the fader is, and where it ends is kept too.
    let ramp = hand
        .surface
        .ramp(list, "scene", "band", Level::Db(-40.0), 400);
    ramp.await.unwrap();
    let moves = |state: &State| fader(state, "band") != Level::Db(-20.0);
    let state = hand.until("it moves", moves).await;
    let first = fader(&state, "band");
    assert!(
        matches!(first, Level::Db(db) if (-40.0..-20.0).contains(&db)),
        "{first:?}"
    );
    hand.until("its end", |state| fader(state, "band") == Level::Db(-40.0))
        .await;
    hall.end().await;
    assert_eq!(stage.settings().strips["band"].fader_db, Some(-40.0));
}

#[tokio::test]
async fn a_ramp_goes_on_where_it_is_when_the_sound_comes_back() {
    let stage = Stage::new();
    let mut setup = stage.setup();
    // As long as a card may take, which is much longer than the words to the sound.
    setup.card = mm_sound::Card::Clock {
        hears: 0.5,
        opens_ms: 500,
    };
    let mut hall = Hall::of(setup, &stage).await;
    let hand = &mut hall.hand;
    hand.until_heard(VOICE, BAND).await;
    hand.all(vec![("band", What::Fader(Level::Db(-60.0)))])
        .await;
    hand.until_heard(VOICE, BAND - 60.0).await;
    let list = hand.state().mixer.set_up.version;
    // 15 dB in a second.
    let began = Instant::now();
    let ramp = hand
        .surface
        .ramp(list, "scene", "band", Level::Db(0.0), 4000);
    ramp.await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    signal(hall.mixer.child().process.unwrap(), "-KILL");
    hall.until_child("another one", |child| child.starts == 2)
        .await;
    // It is never louder than the fader is just then, and gets there in time.
    let (mut heard, mut most) = (0, -60.0);
    while most < -0.5 {
        let live = timeout(LONG, hall.hand.live.recv()).await.unwrap();
        let Some(Live::Frame(Frame::Peaks { peaks, .. })) = live else {
            continue;
        };
        let is = f64::from(peaks[2]) - BAND;
        let now = (-60.0 + 15.0 * began.elapsed().as_secs_f64()).min(0.0);
        assert!(is < now + 0.5, "{is} and not {now}");
        heard += usize::from(is > most);
        most = is.max(most);
    }
    assert!(heard > 10, "{heard}");
    assert!(began.elapsed() < Duration::from_secs(6));
}

#[tokio::test]
async fn a_crash_of_the_sound_costs_a_moment_and_no_setting() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(VOICE, BAND).await;
    hall.hand.until_ready().await;
    let first = hall.mixer.child();
    assert_eq!(first.starts, 1);
    hall.hand
        .all(vec![("voice", What::Fader(Level::Db(6.0)))])
        .await;

    signal(first.process.unwrap(), "-KILL");
    hall.until_child("its end", |child| child.process != first.process)
        .await;
    // Nobody waits for it with a change.
    hall.hand.all(vec![("band", What::Mute(true))]).await;
    hall.hand.until_heard(VOICE + 6.0, SILENCE).await;
    let second = hall.mixer.child();
    assert_eq!(second.starts, 2);
    assert!(second.process.is_some() && second.process != first.process);
    hall.hand
        .until("it is ready again", |state| state.mixer.ready)
        .await;
}

#[tokio::test]
async fn settings_are_kept_while_it_plays_and_it_comes_back_with_them() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(VOICE, BAND).await;
    hall.hand.all(vec![("band", What::Mute(true))]).await;
    let changed = Instant::now();
    while !stage.settings().strips["band"].muted {
        assert!(changed.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    hall.end().await;
    let ended = "the server is gone, and the sound ends";
    assert!(stage.log("sound").contains(ended));
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(VOICE, SILENCE).await;
}

/// The version after this one has written something that this one does not know.
#[tokio::test]
async fn an_update_that_is_taken_back_leaves_settings_to_play_with() {
    let stage = Stage::new();
    let before = std::fs::read_to_string(stage.path(SETTINGS)).unwrap();
    let newer = "data/settings.99.0.0.json";
    let unknown = before.replacen("{", "{\"new\":1,", 1);
    stage.write(newer, &unknown);
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(VOICE, BAND).await;
    // The hall sounds as it did before the update.
    let begun = hall.mixer.status().settings;
    let why = begun.newer.unwrap();
    assert!(why.contains("settings.99.0.0.json: "), "{why}");
    assert_eq!((&*begun.file, begun.own), ("settings.json", None));
    hall.hand.all(vec![("band", What::Mute(true))]).await;
    hall.end().await;
    assert!(stage.settings().strips["band"].muted);
    let text = |file| std::fs::read_to_string(stage.path(file)).unwrap();
    assert_eq!((text(SETTINGS), text(newer)), (before, unknown));
    // From now on its own ones are the last.
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(VOICE, SILENCE).await;
    let begun = hall.mixer.status().settings;
    let own = OWN_SETTINGS.trim_start_matches("data/");
    assert_eq!((&*begun.file, begun.newer), (own, None));
    hall.end().await;
    // And when another one that it can read has written since, something may be missing in that.
    stage.write(newer, &text(SETTINGS));
    let hall = Hall::new(&stage).await;
    let begun = hall.mixer.status().settings;
    assert_eq!(begun.file, "settings.99.0.0.json");
    assert_eq!(begun.own.as_deref(), Some(own));
}

/// It reads, but the version after this one allows more.
#[test]
fn settings_that_do_not_fit_are_passed_by() {
    let stage = Stage::new();
    let mut settings = stage.settings();
    settings.strips.get_mut("band").unwrap().fader_db = Some(99.0);
    let newer = "data/settings.99.0.0.json";
    stage.write(newer, &serde_json::to_string(&settings).unwrap());
    let begun = Mixer::start(stage.setup()).unwrap().status().settings;
    assert_eq!(begun.file, "settings.json");
    let why = begun.newer.unwrap();
    assert!(
        why.starts_with("settings.99.0.0.json: ") && why.contains("99 dB"),
        "{why}"
    );
}

/// Somebody has changed the set-up file. What is heard then is for them to say, and not
/// what there was some time ago.
#[test]
fn settings_of_another_set_up_are_told_and_not_passed_by() {
    let stage = Stage::new();
    let mut settings = stage.settings();
    settings.strips.remove("band").unwrap();
    stage.write(OWN_SETTINGS, &serde_json::to_string(&settings).unwrap());
    let told = Mixer::start(stage.setup()).err().unwrap().to_string();
    assert!(told.contains("strip band is not set"), "{told}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_sound_that_hangs_is_started_again() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(VOICE, BAND).await;
    hall.hand.until_ready().await;
    signal(hall.mixer.child().process.unwrap(), "-STOP");
    let gone = |state: &State| !state.mixer.ready;
    let state = hall.hand.until("it is not ready", gone).await;
    let because = state.mixer.because.as_deref();
    assert_eq!(because, Some("the sound ended and is started again"));
    hall.until_child("another one", |child| child.starts == 2)
        .await;
    hall.hand.until_heard(VOICE, BAND).await;
}

#[test]
fn a_sound_that_ends_at_once_is_not_started_all_the_time() {
    let stage = Stage::new();
    let mut setup = stage.setup();
    // The plug-ins want the program itself, so this has none.
    stage.write(HALL_FILE, "name = \"T\"\nrate = 96000\nblock = 128\n");
    stage.write(SETTINGS, "{\"strips\":{}}");
    setup.program = if cfg!(windows) { "whoami" } else { "true" }.into();
    let mixer = Mixer::start(setup).unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    let starts = mixer.child().starts;
    assert!((2..=3).contains(&starts), "{starts}");
}

#[test]
fn what_is_missing_is_told() {
    let why = |stage: &Stage| Mixer::start(stage.setup()).err().unwrap().to_string();
    let stage = Stage::new();
    stage.write(SETTINGS, "{");
    // At every start, as it stays where it is.
    for _ in 0..2 {
        let told = why(&stage);
        assert!(
            told.contains("no settings that can be used")
                && told.contains("settings.json: it ends"),
            "{told}"
        );
    }
    let stage = Stage::new();
    std::fs::remove_file(stage.path(SETTINGS)).unwrap();
    let told = why(&stage);
    assert!(
        told.contains("settings.json: there are no settings"),
        "{told}"
    );
    std::fs::write(stage.path(SETTINGS), "{\"strips\":{}}").unwrap();
    stage.write(HALL_FILE, "name = \"T\"\nrate = 96000\nblock = 128\n");
    // A virus scanner may hold it for a moment. That is not one that nobody has switched
    // on: the mixer ends, and is started again.
    std::fs::remove_file(stage.path(ON)).unwrap();
    std::fs::create_dir(stage.path(ON)).unwrap();
    let told = why(&stage);
    assert!(told.contains("on.json: "), "{told}");
    std::fs::remove_file(stage.path(HALL_FILE)).unwrap();
    let told = why(&stage);
    assert!(told.contains("hall.toml: "), "{told}");
}

#[tokio::test]
async fn a_plug_in_that_cannot_be_loaded_is_told() {
    let stage = Stage::new();
    stage.write(
        COMPUTER_FILE,
        "port = 0\ncard = { clock = { hears = 0.5 } }\n",
    );
    let hall = Hall::new(&stage).await;
    let why = |state: &State| {
        let because = state.mixer.because.clone().unwrap_or_default();
        because.starts_with("the plug-ins cannot be loaded: ") && because.contains("testplug")
    };
    hall.hand.until("it is told", why).await;
    assert_eq!(hall.mixer.child(), Child::default());
    let status = hall.mixer.status();
    assert!(status.on && !status.plays, "{status:?}");
}

/// The others are heard, and it as soon as it is there.
#[tokio::test]
async fn one_plug_in_that_cannot_be_loaded_silences_only_itself() {
    let stage = Stage::new();
    let computer = std::fs::read_to_string(stage.path(COMPUTER_FILE)).unwrap();
    let file = computer.rsplit('\'').nth(1).unwrap();
    let away = format!("{file}-away");
    std::fs::rename(file, &away).unwrap();
    let mut hall = Hall::new(&stage).await;
    // The voice at the level that the set-up file has for that.
    hall.hand.until_heard(WITHOUT, BAND).await;
    let eq = |state: &State| state.at["voice"].devices["eq"].state.clone();
    let why = |state: &State| match eq(state) {
        DeviceState::PassedBy(why) => why.starts_with("they cannot be loaded: "),
        _ => false,
    };
    hall.hand.until("it is told", why).await;
    assert_eq!(
        status(&hall.address).await["passed_by"],
        serde_json::json!(["voice"])
    );
    std::fs::rename(&away, file).unwrap();
    hall.hand
        .until("it runs", |state| eq(state) == DeviceState::Runs)
        .await;
    hall.hand.until_heard(VOICE, BAND).await;
    assert_eq!(
        status(&hall.address).await["passed_by"],
        serde_json::json!([])
    );
}

#[tokio::test]
async fn it_has_nothing_until_it_is_switched_on() {
    let stage = Stage::new();
    std::fs::remove_file(stage.path(ON)).unwrap();
    let mut hall = Hall::new(&stage).await;
    let because = || Some("the mixer is switched off".to_owned());
    let state = hall.hand.state();
    assert!(!state.mixer.ready && state.mixer.because == because());
    let eq = |state: &State| state.at["voice"].devices["eq"].state.clone();
    let off = DeviceState::PassedBy("the mixer is switched off".into());
    assert_eq!(eq(&state), off);
    // It can be set all the same.
    hall.hand
        .all(vec![
            ("band", What::Mute(true)),
            ("voice", device("eq", false)),
        ])
        .await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(hall.mixer.child(), Child::default());

    let answer = ask(&hall.address, "POST /api/on", "").await;
    assert_eq!(answer.0, 200, "{}", answer.1);
    hall.hand.until_heard(BAND, SILENCE).await;
    hall.hand
        .until("the plug-in runs", |state| eq(state) == DeviceState::Runs)
        .await;
    hall.hand.until_ready().await;
    // What dcontroller reads beside it is in a test of its own.
    let status: Status = serde_json::from_value(status(&hall.address).await).unwrap();
    let mut status = serde_json::to_value(status).unwrap();
    // A computer with much to do may be late.
    let counts = status.as_object_mut().unwrap().remove("counts").unwrap();
    assert!(counts["late"].is_u64(), "{counts}");
    let written = status["settings"].as_object_mut().unwrap();
    let written = written.remove("written").unwrap();
    // Down to the second, as 2027-01-01T20:44:10Z.
    let written = written.as_str().unwrap();
    assert!(
        written.starts_with("20") && written.len() == 20,
        "{written}"
    );
    let wanted = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"), "on": true, "plays": true, "because": null,
        "passed_by": [], "unasked": [], "unset": [], "unsaved": null,
        "unused_network": null, "crashes": 0,
        "settings": {"file": "settings.json", "newer": null, "own": null},
    });
    assert_eq!(status, wanted);
    // Once more changes nothing.
    let plays = hall.mixer.child();
    assert_eq!(ask(&hall.address, "POST /api/on", "").await.0, 200);
    assert!(plays.starts == 1 && plays.process.is_some());
    assert_eq!(hall.mixer.child(), plays);
    hall.end().await;

    // It stays so, and off too.
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(BAND, SILENCE).await;
    assert_eq!(ask(&hall.address, "POST /api/off", "").await.0, 200);
    assert_eq!(hall.mixer.child().process, None);
    // Once more changes nothing here either.
    assert_eq!(ask(&hall.address, "POST /api/off", "").await.0, 200);
    let status = hall.mixer.status();
    assert!(!status.on && !status.plays && status.because == because());
    assert_eq!((status.crashes, status.counts), (0, None));
    let state = hall.hand.until("it is told", |state| !state.mixer.ready);
    assert_eq!(eq(&*state.await), off);
    hall.end().await;
    let hall = Hall::new(&stage).await;
    assert!(!hall.mixer.status().on);
}

/// A full disk, or a file that somebody holds.
#[tokio::test]
async fn what_cannot_be_written_is_told_and_tried_again() {
    let stage = Stage::new();
    std::fs::remove_file(stage.path(ON)).unwrap();
    let hall = Hall::new(&stage).await;
    let unsaved = || async { status(&hall.address).await["unsaved"].clone() };
    assert!(unsaved().await.is_null());
    let (data, away) = (stage.path("data"), stage.path("away"));
    std::fs::rename(&data, &away).unwrap();
    // It is on all the same, and would not be after a crash.
    let (number, now) = ask(&hall.address, "POST /api/on", "").await;
    assert_eq!(number, 200, "{now}");
    let now: serde_json::Value = serde_json::from_str(&now).unwrap();
    assert!(now["unsaved"].as_str().unwrap().contains("on.json"));
    hall.hand.all(vec![("band", What::Mute(true))]).await;
    let until = async |is: &dyn Fn(&serde_json::Value) -> bool| {
        let end = Instant::now() + LONG;
        loop {
            let now = unsaved().await;
            if is(&now) {
                return;
            }
            assert!(Instant::now() < end, "{now}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    until(&|now| {
        let now = now.as_str().unwrap();
        now.contains("the settings: ") && now.contains("on.json")
    })
    .await;
    std::fs::rename(&away, &data).unwrap();
    until(&serde_json::Value::is_null).await;
    assert_eq!(std::fs::read_to_string(stage.path(ON)).unwrap(), "true");
    assert!(stage.settings().strips["band"].muted);
}

/// Somebody has written it by hand, or a computer lost its power.
#[tokio::test]
async fn a_switch_that_does_not_read_is_off_and_told() {
    let stage = Stage::new();
    stage.write(ON, "maybe");
    let hall = Hall::new(&stage).await;
    let now = hall.mixer.status();
    let why = now.unsaved.unwrap();
    assert!(!now.on && why.contains("on.json"), "{why}");
    // Something else is written meanwhile, and it is told all the same. Before the second one is
    // written, what there is to tell of the first one was told.
    for muted in [true, false] {
        hall.hand.all(vec![("band", What::Mute(muted))]).await;
        let end = Instant::now() + LONG;
        while stage.settings().strips["band"].muted != muted {
            assert!(Instant::now() < end, "it is not written");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    assert_eq!(hall.mixer.status().unsaved.unwrap(), why);
    assert_eq!(ask(&hall.address, "POST /api/on", "").await.0, 200);
    let now = hall.mixer.status();
    assert!(now.on && now.unsaved.is_none(), "{now:?}");
}

/// By whom it was done is in the log.
#[tokio::test]
async fn whoever_switches_it_is_told_in_the_log() {
    let stage = Stage::new();
    let _child = Program(program(&stage).spawn().unwrap());
    let address = address(&stage);
    let key = format!("Authorization: Bearer {KEY}\r\n");
    assert_eq!(ask(&address, "POST /api/off", "").await.0, 200);
    assert!(says(&stage, "asked what=/api/off ").starts_with("from=127.0.0.1:"));
    assert_eq!(ask(&address, "POST /api/stop", &key).await.0, 200);
    let who = says(&stage, "asked what=/api/stop ");
    assert!(who.contains("key=Some(Write)"), "{who}");
}

#[tokio::test]
async fn it_is_switched_while_the_plug_ins_are_loaded() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    for what in ["off", "on", "off", "on"] {
        let answer = ask(&hall.address, &format!("POST /api/{what}"), "").await;
        assert_eq!(answer.0, 200, "{}", answer.1);
    }
    // Also a plug-in.
    hall.hand.all(vec![("voice", device("eq", false))]).await;
    hall.hand.until_heard(BAND, BAND).await;
    hall.hand.until_ready().await;
}

#[tokio::test]
async fn no_page_in_a_browser_switches_it_without_the_key() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(VOICE, BAND).await;
    hall.hand.until_ready().await;
    // Somewhere else, and the mixer's own.
    let own = format!("Origin: http://{}\r\n", hall.address);
    for page in ["Origin: http://somewhere.example\r\n", &own] {
        for what in ["off", "stop", "on"] {
            let answer = ask(&hall.address, &format!("POST /api/{what}"), page).await;
            assert_eq!(answer.0, 403, "{what}: {}", answer.1);
        }
    }
    let status = hall.mixer.status();
    assert!(status.on && status.plays, "{status:?}");
    // One that has the key does.
    let with = format!("{own}Authorization: Bearer {KEY}\r\n");
    assert_eq!(ask(&hall.address, "POST /api/off", &with).await.0, 200);
    assert!(!hall.mixer.status().on);
}

/// The page has a name of ours in the internet, through a tunnel that ends on the mixer's computer.
#[tokio::test]
async fn the_page_is_there_under_its_public_name() {
    let stage = Stage::new();
    let hall = Hall::new(&stage).await;
    let door = format!("GET {}/state", mm_state::DOOR);
    for (name, number) in [
        ("mixer.newlevel.media", 200),
        ("newlevel.media.somewhere.example", 403),
    ] {
        let page = format!("Origin: https://{name}\r\nCf-Connecting-Ip: 192.0.2.7\r\n");
        // wstack's own, so it is there when the page was not built.
        for what in ["GET /wstack-load.js", "GET /api/status", &door] {
            let answer = say_to(&hall.address, name, what, &page, "").await;
            assert_eq!(answer.0, number, "{name} {what}: {}", answer.1);
        }
    }
    hall.end().await;
}

/// Who comes through the tunnel comes from the mixer's own computer, and is no program on it.
#[tokio::test]
async fn nobody_from_outside_switches_it_without_the_key() {
    let stage = Stage::new();
    let mut hall = Hall::new(&stage).await;
    hall.hand.until_heard(VOICE, BAND).await;
    let outside = "Cf-Connecting-Ip: 192.0.2.7\r\n";
    for what in [
        "off",
        "stop",
        "on",
        "window/open",
        "window/keep",
        "window/close",
    ] {
        let what = format!("POST /api/{what}");
        let answer = ask(&hall.address, &what, outside).await;
        assert_eq!(answer.0, 403, "{what}: {}", answer.1);
        // Also when the tunnel does not say whom it speaks for.
        let name = "mixer.newlevel.media";
        let answer = say_to(&hall.address, name, &what, "", "").await;
        assert_eq!(answer.0, 403, "{name} {what}: {}", answer.1);
    }
    assert!(hall.mixer.status().on);
    let with = format!("{outside}Authorization: Bearer {KEY}\r\n");
    assert_eq!(ask(&hall.address, "POST /api/off", &with).await.0, 200);
    hall.end().await;
}

/// Opens the window of a device of the voice, or closes it.
async fn window(address: &str, what: &str, device: &str) -> (u16, String) {
    window_of(address, what, "voice", device).await
}

async fn window_of(address: &str, what: &str, strip: &str, device: &str) -> (u16, String) {
    let words = format!(r#"{{"strip": "{strip}", "device": "{device}"}}"#);
    let what = format!("POST /api/window/{what}");
    say(address, &what, "Content-Type: application/json\r\n", &words).await
}

#[tokio::test]
async fn whoever_wants_a_window_that_is_not_there_is_told() {
    let stage = Stage::new();
    let hall = Hall::new(&stage).await;
    hall.hand.until_ready().await;
    for what in ["open", "keep", "close"] {
        // One that is no plug-in.
        for device in ["gate", "nothing"] {
            let wanted = (404, format!("strip voice has no plug-in {device}"));
            assert_eq!(window(&hall.address, what, device).await, wanted);
        }
    }
    assert_eq!(window(&hall.address, "close", "eq").await.0, 200);
    // The plug-in for tests has none as it is here.
    let answer = window(&hall.address, "open", "eq").await;
    assert!(answer.0 == 503 && !answer.1.is_empty(), "{answer:?}");
    let closed = (410, "its window is not open any more".to_owned());
    assert_eq!(window(&hall.address, "keep", "eq").await, closed);
    assert_eq!(ask(&hall.address, "POST /api/off", "").await.0, 200);
    let wanted = (503, "the plug-ins are not loaded".to_owned());
    assert_eq!(window(&hall.address, "open", "eq").await, wanted);
}

/// The programs with the plug-ins of a mixer.
#[cfg(target_os = "linux")]
fn to_hosts(mixer: u32, signal: &str) {
    let hosts = Command::new("pgrep")
        .args(["-P", &mixer.to_string(), "-f", " host "])
        .output();
    for host in String::from_utf8(hosts.unwrap().stdout).unwrap().lines() {
        // It may have gone just now.
        drop(Command::new("kill").args([signal, host]).output());
    }
}

/// A mixer with a plug-in that hangs when its window is wanted, and who waits for that.
/// Without a desktop its process is stopped, and does not answer at all.
#[cfg(any(target_os = "linux", windows))]
async fn hanging(stage: &Stage) -> (Program, String, JoinHandle<(u16, String)>) {
    let opening = stage.path("opening");
    std::fs::write(&opening, "").unwrap();
    let mut program = program(stage);
    program.env(astack_testplug::WINDOW, "");
    program.env(astack_testplug::OPENING, &opening);
    let child = Program(program.spawn().unwrap());
    let address = address(stage);
    Hand::new(&address).await.until_ready().await;
    #[cfg(target_os = "linux")]
    to_hosts(child.0.id(), "-STOP");
    let opens = address.clone();
    let opened = tokio::spawn(async move { window(&opens, "open", "eq").await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    // One that is stopped is not waited for longer than a second.
    #[cfg(windows)]
    assert!(!opened.is_finished());
    (child, address, opened)
}

#[cfg(any(target_os = "linux", windows))]
#[tokio::test]
async fn it_can_be_ended_while_a_window_is_opened() {
    let stage = Stage::new();
    let (mut child, address, _opened) = hanging(&stage).await;
    let told = Instant::now();
    assert_eq!(ask(&address, "POST /api/stop", "").await.0, 200);
    assert!(child.0.wait().unwrap().success());
    assert!(told.elapsed() < Duration::from_secs(5), "{told:?}");
}

#[cfg(any(target_os = "linux", windows))]
#[tokio::test]
async fn a_window_of_plug_ins_that_are_gone_is_none() {
    let stage = Stage::new();
    let (_child, address, opened) = hanging(&stage).await;
    let told = Instant::now();
    assert_eq!(ask(&address, "POST /api/off", "").await.0, 200);
    assert!(told.elapsed() < Duration::from_secs(5), "{told:?}");
    let (number, why) = opened.await.unwrap();
    assert_eq!(number, 503, "{why}");
    let why_not = if cfg!(windows) {
        "the plug-ins do not run just now"
    } else {
        "a dialog"
    };
    assert!(why.contains(why_not), "{why}");
}

/// With the desktop of the computer that tests it.
#[cfg(windows)]
#[tokio::test]
async fn a_surface_is_told_which_window_was_opened() {
    let stage = Stage::new();
    // A second strip with the plug-in.
    let second = HALL.replace("\"voice\"", "\"second\"");
    let (second, _) = second.split_once("[[strip]]\nid = \"band\"").unwrap();
    let second = &second[second.find("[[strip]]").unwrap()..];
    stage.write(HALL_FILE, &format!("{HALL}\n{second}"));
    let mut settings = stage.settings();
    let strip = settings.strips["voice"].clone();
    settings.strips.insert("second".into(), strip);
    stage.write(SETTINGS, &serde_json::to_string(&settings).unwrap());
    let mut program = program(&stage);
    program.env(astack_testplug::WINDOW, "");
    let _child = Program(program.spawn().unwrap());
    let address = address(&stage);
    Hand::new(&address).await.until_ready().await;
    // The process that it is said to be of, and its number.
    let opened = async |strip: &str| {
        let (number, opened) = window_of(&address, "open", strip, "eq").await;
        assert_eq!(number, 200, "{opened}");
        let kept = window_of(&address, "keep", strip, "eq").await;
        assert_eq!(kept, (200, opened.clone()));
        let opened: serde_json::Value = serde_json::from_str(&opened).unwrap();
        let handle = opened["handle"].as_u64().unwrap();
        assert_eq!(opened["process"], process_of(handle));
        assert_ne!(process_of(handle), 0);
        handle
    };
    let closed = (410, "its window is not open any more".to_owned());
    // Another one takes its place.
    let first = opened("voice").await;
    // Somebody minimises it at the computer, and then a surface opens it.
    minimise(first);
    assert_eq!(opened("voice").await, first);
    assert!(!is_minimised(first));
    let second = opened("second").await;
    assert_eq!(process_of(first), 0);
    assert_eq!(window(&address, "keep", "eq").await, closed);
    // Nobody says that it is still wanted.
    let end = Instant::now() + LONG;
    while process_of(second) != 0 {
        assert!(Instant::now() < end, "it stays");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let kept = window_of(&address, "keep", "second", "eq").await;
    assert_eq!(kept, closed);
    let again = opened("voice").await;
    assert_eq!(window(&address, "close", "eq").await, (200, "null".into()));
    assert_eq!(process_of(again), 0);
}

/// Opens the window of a plug-in that has a slider over 200 pixels for its gain, and
/// presses there. Gives the process of the plug-in.
#[cfg(windows)]
async fn press(address: &str, x: i32) -> u32 {
    use astack_window::{Hand, Input, Spot, Window};
    let (number, opened) = window(address, "open", "eq").await;
    assert_eq!(number, 200, "{opened}");
    let opened: serde_json::Value = serde_json::from_str(&opened).unwrap();
    let handle = opened["handle"].as_u64().unwrap();
    let process = process_of(handle);
    let mut hand = Hand::new(Window { handle, process }).unwrap();
    let there = Spot { x, y: 10 };
    for input in [Input::Press(there), Input::Release(there)] {
        hand.act(&input).unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    process
}

/// Nobody but the plug-in knows of it. It is there again when the plug-ins crashed after
/// the window was closed, and when the mixer was switched off or ended while it was open.
#[cfg(windows)]
#[tokio::test]
async fn what_is_turned_in_its_window_stays() {
    let stage = Stage::new();
    let start = || {
        let mut program = program(&stage);
        program.env(astack_testplug::WINDOW, "");
        Program(program.spawn().unwrap())
    };
    // Each time another surface: what one hears may be from before.
    let heard = async |address: &str, voice: f64| {
        Hand::new(address).await.until_heard(voice, BAND).await;
    };
    let mut child = start();
    let at = address(&stage);
    // The gain was a quarter.
    heard(&at, VOICE).await;
    let (half, more) = (VOICE + 6.02, VOICE + 9.54);
    let process = press(&at, 100).await;
    heard(&at, half).await;
    assert_eq!(window(&at, "close", "eq").await, (200, "null".into()));
    says(&stage, "its window was open, and what it is set to is kept");
    signal(process, "-KILL");
    says(&stage, r#"the plug-ins strip="voice" event=back"#);
    heard(&at, half).await;

    // Also when they crash while it is open, once the plug-in was asked.
    let process = press(&at, 150).await;
    heard(&at, more).await;
    let end = Instant::now() + LONG;
    let gain = || {
        let Values::Plugin(state) = &stage.settings().strips["voice"].devices["eq"].values else {
            panic!("it is a plug-in")
        };
        astack_testplug::Settings::from_state(&state.0)
            .unwrap()
            .gain
    };
    while (gain() - 0.75).abs() > 0.02 {
        // It is asked while it is open, and not because that is over.
        assert_eq!(window(&at, "keep", "eq").await.0, 200);
        assert!(Instant::now() < end, "{}", gain());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(window(&at, "keep", "eq").await.0, 200);
    signal(process, "-KILL");
    let end = Instant::now() + LONG;
    while stage.log("mixer").matches("event=back").count() < 2 {
        assert!(Instant::now() < end, "it is not back");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    heard(&at, more).await;

    press(&at, 150).await;
    for what in ["POST /api/off", "POST /api/on"] {
        assert_eq!(ask(&at, what, "").await.0, 200);
    }
    heard(&at, more).await;

    press(&at, 100).await;
    heard(&at, half).await;
    assert_eq!(ask(&at, "POST /api/stop", "").await.0, 200);
    assert!(child.0.wait().unwrap().success());
    // It says its address anew.
    std::fs::remove_dir_all(stage.path("logs")).unwrap();
    let _child = start();
    heard(&address(&stage), half).await;
}

#[cfg(windows)]
fn minimise(window: u64) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWMINNOACTIVE, ShowWindow};
    // SAFETY: a handle that is none shows nothing.
    #[allow(unsafe_code, reason = "Windows has no other way")]
    unsafe {
        ShowWindow(window as usize as _, SW_SHOWMINNOACTIVE);
    }
    assert!(is_minimised(window));
}

#[cfg(windows)]
fn is_minimised(window: u64) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsIconic;
    // SAFETY: a handle that is none is not minimised.
    #[allow(unsafe_code, reason = "Windows has no other way to ask")]
    unsafe {
        IsIconic(window as usize as _) != 0
    }
}

/// 0 when there is no such window.
#[cfg(windows)]
fn process_of(window: u64) -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut process = 0;
    // SAFETY: a handle that is none gives no process.
    #[allow(unsafe_code, reason = "Windows has no other way to ask")]
    unsafe {
        GetWindowThreadProcessId(window as usize as _, &raw mut process);
    }
    process
}

#[tokio::test]
async fn the_installer_ends_the_program_as_it_should() {
    let stage = Stage::new();
    let mut child = Program(program(&stage).spawn().unwrap());
    let address = address(&stage);
    let mut hand = Hand::new(&address).await;
    hand.until_heard(VOICE, BAND).await;
    hand.all(vec![("band", What::Mute(true))]).await;
    assert_eq!(ask(&address, "POST /api/stop", "").await.0, 200);
    let end = Instant::now() + LONG;
    let ended = loop {
        if let Some(ended) = child.0.try_wait().unwrap() {
            break ended;
        }
        assert!(Instant::now() < end, "it goes on");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(ended.success(), "{ended}");
    assert!(stage.settings().strips["band"].muted);
    assert_eq!(std::fs::read_to_string(stage.path(ON)).unwrap(), "true");
    let log = stage.log("sound");
    assert!(log.contains("the server is gone, and the sound ends"));
}

#[test]
fn a_file_without_keys_is_told_and_never_shown() {
    let stage = Stage::new();
    let file = stage.path(KEYS);
    let why = || mm_mixer::keys(&file).err().unwrap();
    for text in ["my secret", r#"{"write": "my secret", "raed": ""}"#] {
        stage.write(KEYS, text);
        let error = why();
        assert!(matches!(error, KeyError::NoKeys(_)));
        assert!(
            !format!("{error} {error:?}").contains("my secret"),
            "{error}"
        );
    }
    stage.write(KEYS, r#"{"write": "short"}"#);
    assert!(matches!(why(), KeyError::Weak(..)));
    std::fs::remove_file(&file).unwrap();
    assert!(matches!(why(), KeyError::File(..)));
}

/// The program as its task starts it.
fn program(stage: &Stage) -> Command {
    let mut program = Command::new(PROGRAM);
    program.arg("--root").arg(stage.folder.path());
    program
}

/// Where the program is found on this computer.
fn address(stage: &Stage) -> String {
    let address = says(stage, "surfaces are answered address=");
    let (_, port) = address.rsplit_once(':').unwrap();
    format!("127.0.0.1:{port}")
}

/// What a program gets that has no key: the number of the answer and what it says.
async fn ask(address: &str, what: &str, more: &str) -> (u16, String) {
    say(address, what, more, "").await
}

/// The same with something in it.
async fn say(address: &str, what: &str, more: &str, words: &str) -> (u16, String) {
    say_to(address, address, what, more, words).await
}

/// The same under a name that somebody has the mixer under.
async fn say_to(address: &str, name: &str, what: &str, more: &str, words: &str) -> (u16, String) {
    let mut door = TcpStream::connect(address).await.unwrap();
    let asked = format!(
        "{what} HTTP/1.1\r\nHost: {name}\r\nConnection: close\r\n\
         Content-Length: {}\r\n{more}\r\n{words}",
        words.len()
    );
    door.write_all(asked.as_bytes()).await.unwrap();
    let mut answer = String::new();
    let read = door.read_to_string(&mut answer);
    timeout(LONG, read).await.unwrap().unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head[9..12].parse().unwrap(), body.to_owned())
}

/// What the program says of itself.
async fn status(address: &str) -> serde_json::Value {
    let (number, status) = ask(address, "GET /api/status", "").await;
    assert_eq!(number, 200, "{status}");
    serde_json::from_str(&status).unwrap()
}

/// dcontroller watches every program of the rig, and reads of each the same fields. Ours stay beside
/// them.
#[tokio::test]
async fn the_rig_reads_how_the_mixer_is() {
    let stage = Stage::new();
    let machine =
        r#"{"name": "a-computer", "venue": "x", "addresses": ["192.0.2.7", "127.0.0.1"]}"#;
    stage.write("site/machine.json", machine);
    let hall = Hall::new(&stage).await;
    hall.hand.until_ready().await;
    let says = status(&hall.address).await;
    let text = |field: &str| says[field].as_str().unwrap().to_owned();
    assert_eq!(text("app"), "master-mixer");
    assert_eq!(text("version"), env!("CARGO_PKG_VERSION"));
    assert_eq!((text("state"), text("health")), ("on".into(), "ok".into()));
    assert_eq!(says["problems"], serde_json::json!([]));
    assert_eq!(
        (&says["contract"], &says["switchable"]),
        (&2.into(), &false.into())
    );
    let machine = serde_json::json!({"name": "a-computer", "addresses": ["192.0.2.7"]});
    assert_eq!(says["machine"], machine);
    assert_eq!((&says["on"], &says["plays"]), (&true.into(), &true.into()));
    let same: Status = serde_json::from_value(says.clone()).unwrap();
    assert_eq!(same.version, text("version"));

    let (number, off) = ask(&hall.address, "POST /api/off", "").await;
    assert_eq!(number, 200, "{off}");
    let off = status(&hall.address).await;
    assert_eq!(
        (&off["state"], &off["health"]),
        (&"off".into(), &"ok".into())
    );
    let run = text("run_id");
    assert_eq!(off["run_id"].as_str(), Some(&*run), "it is the same run");
    hall.end().await;

    // Without the file the hall is heard as well, and the next run is another one.
    std::fs::remove_file(stage.path("site/machine.json")).unwrap();
    let hall = Hall::new(&stage).await;
    let says = status(&hall.address).await;
    assert_eq!(says.get("machine"), None);
    assert_ne!(says["run_id"].as_str(), Some(&*run));
    hall.end().await;
}

/// The page that is open reads it there, and needs no key for it.
#[tokio::test]
async fn the_page_reads_what_everybody_may() {
    let stage = Stage::new();
    let hall = Hall::new(&stage).await;
    hall.hand.until_ready().await;
    let door = format!("GET {}/state", mm_state::DOOR);
    let (number, now) = ask(&hall.address, &door, "").await;
    assert_eq!(number, 200, "{now}");
    let now: mm_state::Now = serde_json::from_str(&now).unwrap();
    assert!(now.status.on && now.status.plays, "{now:?}");
    let (number, _) = ask(&hall.address, "GET /no-such-file", "").await;
    assert_eq!(number, 404);
    hall.end().await;
}

/// Nothing of it is left behind when a test fails.
struct Program(std::process::Child);

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What stands behind `words` in the logs, as soon as they are there.
fn says(stage: &Stage, words: &str) -> String {
    let end = Instant::now() + LONG;
    loop {
        let log = stage.log("mixer") + &stage.log("sound");
        if let Some((_, behind)) = log.split_once(words) {
            return behind.lines().next().unwrap().to_owned();
        }
        assert!(Instant::now() < end, "{words}: {log}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test]
async fn the_second_key_sees_everything_and_sets_nothing() {
    let stage = Stage::new();
    let may_read = "a-key-for-whoever-only-looks";
    let keys = format!("{{\"write\": \"{KEY}\", \"read\": \"{may_read}\"}}");
    stage.write(KEYS, &keys);
    let hall = Hall::new(&stage).await;
    let list = hall.hand.state().mixer.set_up.version;
    let address = format!("http://{}", hall.address);
    let (looks, _live) = Surface::open(&address, may_read, "looks").unwrap();
    let mut seen = looks.seen();
    let there = timeout(LONG, seen.wait_for(|seen| seen.state.is_some())).await;
    drop(there.unwrap().unwrap());
    let write = Write {
        strip: "band".into(),
        what: What::Mute(true),
    };
    let answer = looks.set(list, "looks", Rule::All, vec![write]).await;
    assert!(answer.is_err(), "{answer:?}");
    assert_eq!(hall.hand.state().at["band"].mute, Some(Value::is(false)));
}

#[tokio::test]
async fn the_program_runs_until_it_is_ended_and_its_sound_ends_with_it() {
    let stage = Stage::new();
    let mut child = Program(program(&stage).spawn().unwrap());
    let says = |words: &str| says(&stage, words);
    let address = address(&stage);
    let mut hand = Hand::new(&address).await;
    hand.until_heard(VOICE, BAND).await;
    hand.all(vec![("band", What::Mute(true))]).await;
    says(r#"set by="test" strip="band" what=Muted(true)"#);
    assert!(child.0.try_wait().unwrap().is_none());

    // The sound is killed, and it is told how it ended.
    let number = |words: &str| -> u32 { words.split(' ').next().unwrap().parse().unwrap() };
    let sound = number(&says("the sound was started process="));
    // Whoever ends the server from its console does not end the sound with it.
    #[cfg(target_os = "linux")]
    {
        let group = Command::new("ps")
            .args(["-o", "pgid=", "-p", &sound.to_string()])
            .output();
        let group = String::from_utf8(group.unwrap().stdout).unwrap();
        assert_eq!(group.trim(), sound.to_string());
    }
    signal(sound, "-KILL");
    let how = says("the sound ended and is started again how=");
    let told = if cfg!(unix) {
        "signal: 9"
    } else {
        "exit code: 1"
    };
    assert!(how.contains(told), "{how}");
    hand.until_heard(VOICE, SILENCE).await;
    // A plug-in that dies as often as it comes is left out for a while.
    #[cfg(target_os = "linux")]
    {
        let state = |state: &State| state.at["voice"].devices["eq"].state.clone();
        let again = DeviceState::PassedBy("their process is started again".into());
        let mixer = child.0.id();
        assert_eq!(state(&hand.state()), DeviceState::Runs);
        // One that hangs is there again soon, and it is told all the same.
        to_hosts(mixer, "-STOP");
        hand.until("it is told", |now| state(now) == again).await;
        hand.until("it runs again", |now| state(now) == DeviceState::Runs)
            .await;
        hand.until_heard(VOICE, SILENCE).await;
        let end = Instant::now() + LONG;
        while state(&hand.state()) == DeviceState::Runs {
            assert!(Instant::now() < end, "it is not told");
            to_hosts(mixer, "-KILL");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // While it runs or while it is loaded again, whenever it was killed the last time.
        let now = state(&hand.state());
        assert!(matches!(now, DeviceState::PassedBy(_)), "{now:?}");
        hand.until_heard(VOICE - 7.96, SILENCE).await;
        says(r#"the plug-ins strip="voice" event=crashed"#);
    }
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    says("the server is gone, and the sound ends");
}

#[cfg(unix)]
#[tokio::test]
async fn a_server_that_stands_still_ends_no_sound_and_writes_what_was_set_before_it_ends() {
    let stage = Stage::new();
    let mut child = Program(program(&stage).spawn().unwrap());
    let mut hand = Hand::new(&address(&stage)).await;
    hand.until_heard(VOICE, BAND).await;
    signal(child.0.id(), "-STOP");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut seen = hand.surface.seen();
    let gone = timeout(LONG, seen.wait_for(|seen| seen.away.is_some())).await;
    drop(gone.unwrap().unwrap());
    signal(child.0.id(), "-CONT");
    let back = timeout(LONG, seen.wait_for(|seen| seen.away.is_none())).await;
    drop(back.unwrap().unwrap());
    hand.all(vec![("band", What::Mute(true))]).await;
    hand.until_heard(VOICE, SILENCE).await;
    assert!(!stage.log("mixer").contains("starts=2"));

    hand.all(vec![("voice", What::Mute(true))]).await;
    signal(child.0.id(), "-TERM");
    assert!(child.0.wait().unwrap().success());
    assert!(stage.settings().strips["voice"].muted);
    says(&stage, "the server is gone, and the sound ends");
}

#[cfg(unix)]
#[tokio::test]
async fn whoever_closes_its_console_loses_no_setting() {
    let stage = Stage::new();
    let mut child = Program(program(&stage).spawn().unwrap());
    let hand = Hand::new(&says(&stage, "surfaces are answered address=")).await;
    hand.all(vec![("voice", What::Mute(true))]).await;
    signal(child.0.id(), "-HUP");
    assert!(child.0.wait().unwrap().success());
    assert!(stage.settings().strips["voice"].muted);
}

/// Nothing has to be written or released then.
#[cfg(unix)]
#[test]
fn it_can_be_ended_while_a_plug_in_hangs_that_is_loaded() {
    let stage = Stage::new();
    // As long as this file is there, the plug-in hangs when it is asked for its settings.
    let silent = stage.path("silent");
    std::fs::write(&silent, "").unwrap();
    let mut program = program(&stage);
    program.env(astack_testplug::SILENT, &silent);
    let mut child = Program(program.spawn().unwrap());
    std::thread::sleep(Duration::from_secs(1));
    signal(child.0.id(), "-TERM");
    let told = Instant::now();
    assert!(child.0.wait().unwrap().success());
    assert!(told.elapsed() < Duration::from_secs(5), "{told:?}");
}

/// Else nobody knows why it ended when it was killed on the way.
#[cfg(unix)]
#[test]
fn it_says_that_it_was_told_to_end_before_it_does() {
    let stage = Stage::new();
    let mut child = Program(program(&stage).spawn().unwrap());
    let sound = says(&stage, "the sound was started process=");
    let sound = sound.split(' ').next().unwrap().parse().unwrap();
    says(&stage, "surfaces are answered address=");
    // It is waited for, for as long as a card may take.
    signal(sound, "-STOP");
    signal(child.0.id(), "-TERM");
    says(&stage, "the mixer is told to end");
    assert!(child.0.try_wait().unwrap().is_none());
    signal(sound, "-KILL");
    assert!(child.0.wait().unwrap().success());
}

#[cfg(unix)]
#[tokio::test]
async fn whoever_starts_it_with_nohup_may_close_the_console() {
    let stage = Stage::new();
    let program = program(&stage);
    let mut without = Command::new("sh");
    without.args(["-c", r#"trap "" HUP; exec "$0" "$@""#]);
    without.arg(program.get_program()).args(program.get_args());
    let mut child = Program(without.spawn().unwrap());
    says(&stage, "surfaces are answered address=");
    signal(child.0.id(), "-HUP");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(child.0.try_wait().unwrap().is_none());
    signal(child.0.id(), "-TERM");
    assert!(child.0.wait().unwrap().success());
}
