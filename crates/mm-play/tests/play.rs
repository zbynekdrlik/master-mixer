//! The program with files, and the test plug-in in a process of its own.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use astack_testplug::{CRASH, KEY};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};

const RATE: u32 = 96_000;
/// A voice with two plug-ins, the first of which takes the loudspeakers out, a
/// band, and a player.
const HALL: &str = r#"
name = "Test"
rate = 96000
block = 128
pilot = [1, 2]

[[strip]]
id = "voice"
name = "Voice"
kind = "input"
card = [1]
devices = [
    { id = "filter", plugin = "astack-testplug", key = "hall@after-mute", without_db = -12 },
    { id = "eq", plugin = "astack-testplug", without_db = 0 },
]

[[strip]]
id = "band"
name = "Band"
kind = "input"
card = [3, 4]

[[strip]]
id = "review"
name = "Review"
kind = "input"
player = true

[[strip]]
id = "hall"
name = "Hall"
kind = "bus"
strips = ["voice@after-mute", "band@after-mute", "review@after-mute"]

[[output]]
name = "Loudspeakers"
card = [7, 8]
from = "hall@after-mute"

[[output]]
name = "Voice"
card = [5]
from = "voice@after-mute"
"#;

/// A folder with everything the program needs.
struct Stage {
    folder: tempfile::TempDir,
    plugin: PathBuf,
}

impl Stage {
    /// The two plug-ins have these gains and no delay.
    fn new(filter: f64, eq: f64) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let plugin = astack_testplug::install(folder.path()).unwrap();
        let stage = Self { folder, plugin };
        let state = |gain| {
            let settings = astack_testplug::Settings {
                gain,
                delay: 0,
                ..Default::default()
            };
            serde_json::to_value(mm_settings::PluginState(settings.to_state())).unwrap()
        };
        let strip = |devices: serde_json::Value| {
            serde_json::json!({
                "trim_db": 0.0, "pan": 0.0, "fader_db": 0.0, "muted": false, "devices": devices
            })
        };
        let plugin = |gain| serde_json::json!({ "on": true, "values": { "plugin": state(gain) } });
        let settings = serde_json::json!({ "strips": {
            "voice": strip(serde_json::json!({ "filter": plugin(filter), "eq": plugin(eq) })),
            "band": strip(serde_json::json!({})),
            "review": strip(serde_json::json!({})),
            "hall": strip(serde_json::json!({})),
        }});
        std::fs::write(stage.path("hall.toml"), HALL).unwrap();
        std::fs::write(stage.path("settings.json"), settings.to_string()).unwrap();
        stage
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn wav(&self, name: &str, rate: u32, channels: u16, samples: &[i32]) {
        self.wav_with(name, (rate, channels, 24), samples);
    }

    fn wav_with(&self, name: &str, (rate, channels, bits): (u32, u16, u16), samples: &[i32]) {
        let spec = WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: bits,
            sample_format: SampleFormat::Int,
        };
        let mut file = WavWriter::create(self.path(name), spec).unwrap();
        for sample in samples {
            file.write_sample(*sample).unwrap();
        }
        file.finalize().unwrap();
    }

    /// As fast as it goes.
    fn play(&self, more: &[&str]) -> Output {
        self.play_with(
            &self.plugin,
            "astack-testplug",
            &[&["--fast"], more].concat(),
        )
    }

    /// A file of fractions, which may be louder than full scale.
    fn wav_of(&self, name: &str, samples: impl IntoIterator<Item = f32>) {
        let spec = WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        };
        let mut file = WavWriter::create(self.path(name), spec).unwrap();
        for sample in samples {
            file.write_sample(sample).unwrap();
        }
        file.finalize().unwrap();
    }

    fn play_with(&self, plugin: &Path, name: &str, more: &[&str]) -> Output {
        let mut program = Command::new(env!("CARGO_BIN_EXE_mm-play"));
        program.current_dir(self.folder.path()).env(KEY, "1");
        program.args(["--set-up", "hall.toml", "--settings", "settings.json"]);
        program.arg("--plugin");
        program.arg(format!("{name}={}", plugin.display()));
        program.args(more).output().unwrap()
    }

    /// The samples of a file that was written.
    fn heard(&self, name: &str) -> Vec<f32> {
        self.heard_in("out", name)
    }

    fn heard_in(&self, folder: &str, name: &str) -> Vec<f32> {
        let mut file = WavReader::open(self.path(folder).join(name)).unwrap();
        assert_eq!((file.spec().channels, file.spec().sample_rate), (1, RATE));
        file.samples().map(Result::unwrap).collect()
    }
}

/// A fraction of full scale in 24 bits.
fn bits(level: f64) -> i32 {
    (level * f64::from(1 << 23)) as i32
}

fn said(output: &Output) -> String {
    assert!(!output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stderr).trim().to_owned()
}

#[test]
fn what_the_hall_would_hear_is_written() {
    let stage = Stage::new(0.5, 0.5);
    let frames = RATE as usize / 2;
    stage.wav("voice.wav", RATE, 1, &vec![bits(0.5); frames]);
    let band = [bits(0.25), bits(-0.125)].repeat(frames);
    stage.wav("band.wav", RATE, 2, &band);
    let output = stage.play(&[
        "--in",
        "voice=voice.wav",
        "--in",
        "band=band.wav",
        "--at",
        "voice@behind filter",
        "--tail",
        "0",
        "out",
    ]);
    assert!(output.status.success(), "{output:?}");

    let mut files: Vec<String> = std::fs::read_dir(stage.path("out"))
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            "out-01.wav",
            "out-02.wav",
            "out-05.wav",
            "out-07.wav",
            "out-08.wav",
            "voice@behind-filter.left.wav",
            "voice@behind-filter.right.wav",
        ]
    );
    let sounds: Vec<Vec<f32>> = files.iter().map(|file| stage.heard(file)).collect();
    assert!(sounds.iter().all(|sound| sound.len() == frames));
    // It begins as it is set, while the filter hears no loudspeakers yet.
    let begins = [0.0, 0.0, 0.125, 0.375, 0.0, 0.25, 0.25];
    for ((sound, wanted), file) in sounds.iter().zip(begins).zip(&files) {
        assert!(
            (sound[0] - wanted).abs() < 1e-6,
            "{file} begins with {}",
            sound[0]
        );
    }
    let ends: Vec<f32> = sounds.iter().map(|sound| sound[frames - 1]).collect();
    // Of what is heard the filter takes the loudspeakers out, so the voice comes
    // to rest where it is a quarter of itself without them.
    let voice = |band: f64| 0.25 * (0.5 - band) / 1.25;
    let (left, right) = (voice(0.25), voice(-0.125));
    let tone = stage.heard("out-01.wav");
    assert_eq!(tone, stage.heard("out-02.wav"));
    let loudest = tone.iter().copied().fold(0.0, f32::max);
    assert!((loudest - 10f32.powf(-3.5)).abs() < 1e-7, "{loudest}");
    let wanted = [
        0.0,
        0.0,
        f64::midpoint(left, right),
        left + 0.25,
        right - 0.125,
        2.0 * left,
        2.0 * right,
    ];
    // The tone of the pilot is in the first two.
    for ((end, wanted), file) in ends.iter().zip(wanted).zip(&files).skip(2) {
        assert!(
            (f64::from(*end) - wanted).abs() < 1e-6,
            "{file}: {end} and not {wanted}"
        );
    }
}

#[test]
fn a_file_goes_on_for_its_tail() {
    let stage = Stage::new(0.5, 0.5);
    // Three frames less than three blocks.
    stage.wav("voice.wav", RATE, 1, &[bits(0.5); 381]);
    let output = stage.play(&["--in", "voice=voice.wav", "out"]);
    assert!(output.status.success(), "{output:?}");
    let sound = stage.heard("out-05.wav");
    assert_eq!(sound.len(), 384 + RATE as usize);
    assert!(sound[380] > 0.0);
    // Three of its frames more would be as loud as the last one.
    assert!(sound[381..384].iter().all(|sample| *sample <= 0.0));
    // What the filter still hears dies away.
    assert!(sound[10_000..].iter().all(|sample| sample.abs() < 1e-6));
    let output = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.contains("voice: astack-testplug"), "{output}");
    assert!(
        output.contains("753 blocks in ") && output.contains(" s, and every one went through all"),
        "{output}"
    );
    assert!(output.contains("no sound was given for band"), "{output}");
}

#[test]
fn sound_that_went_past_the_plug_ins_is_no_result() {
    let stage = Stage::new(0.5, 1.0);
    // In front of it is silence, so that the filter takes nothing out of it.
    let sound = (0..4 * 128).map(|frame| match frame {
        0..128 => 0.0,
        128 => CRASH as f32,
        _ => 0.5,
    });
    stage.wav_of("voice.wav", sound);
    let error = said(&stage.play(&["--in", "voice=voice.wav", "out"]));
    assert!(error.contains("blocks went past them"), "{error}");
    // Nobody takes what was written for a result.
    assert!(!stage.path("out").exists());
    // The voice goes on without them, 12 dB lower.
    let voice = stage.heard_in("out.part", "out-05.wav")[4 * 128 - 1];
    assert!((voice - 0.5 * 10f32.powf(-0.6)).abs() < 1e-6, "{voice}");
}

#[test]
fn files_that_are_not_the_strips_are_refused() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav("slow.wav", 48_000, 1, &[0; 128]);
    // The last frame is another one on the right.
    let mut sides = [7; 256];
    sides[255] = 8;
    stage.wav("stereo.wav", RATE, 2, &sides);
    for (input, problem) in [
        (
            "voice=slow.wav",
            "slow.wav: 1 channels at 48000 Hz, and strip voice has 1 at 96000",
        ),
        (
            "voice=stereo.wav",
            "stereo.wav: its two sides are not the same, and strip voice has one",
        ),
        ("nobody=stereo.wav", "stereo.wav: there is no strip nobody"),
        ("review=stereo.wav", "stereo.wav: strip review has no input"),
        ("hall=stereo.wav", "stereo.wav: strip hall has no input"),
    ] {
        assert_eq!(said(&stage.play(&["--in", input, "out"])), problem);
    }
    let error = said(&stage.play(&["--in", "voice=none.wav", "out"]));
    assert!(error.starts_with("none.wav: "), "{error}");
    assert!(!stage.path("out").exists());
}

/// As `mm-hand record` writes every place with two, and the band has two that differ.
#[test]
fn a_strip_with_one_channel_takes_two_that_are_the_same() {
    let stage = Stage::new(0.5, 0.5);
    let voice = (0..384).map(|frame| bits(f64::from(frame) / 1000.0));
    let voice: Vec<i32> = voice.collect();
    let both: Vec<i32> = voice.iter().flat_map(|sample| [*sample; 2]).collect();
    stage.wav("one.wav", RATE, 1, &voice);
    stage.wav("two.wav", RATE, 2, &both);
    for (input, out) in [("voice=one.wav", "first"), ("voice=two.wav", "second")] {
        let output = stage.play(&["--in", input, out]);
        assert!(output.status.success(), "{output:?}");
    }
    let of = |out| stage.heard_in(out, "out-05.wav");
    assert!(of("first")[383] > 0.0);
    assert_eq!(of("first"), of("second"));
    stage.wav("band.wav", RATE, 1, &voice);
    assert_eq!(
        said(&stage.play(&["--in", "band=band.wav", "out"])),
        "band.wav: 1 channels at 96000 Hz, and strip band has 2 at 96000"
    );
}

#[test]
fn what_was_recorded_behind_the_trim_does_not_get_it_again() {
    let stage = Stage::new(0.5, 0.5);
    stage.wav("voice.wav", RATE, 1, &[bits(0.1); 384]);
    let plays = |input, out| {
        let output = stage.play(&["--in", input, out]);
        assert!(output.status.success(), "{output:?}");
        stage.heard_in(out, "out-05.wav")
    };
    let without = plays("voice=voice.wav", "without");
    let file = stage.path("settings.json");
    let mut settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    settings["strips"]["voice"]["trim_db"] = 20.0.into();
    std::fs::write(&file, settings.to_string()).unwrap();
    let from_the_card = plays("voice=voice.wav", "card")[383];
    assert!((from_the_card - 10.0 * without[383]).abs() < 1e-5);
    assert_eq!(plays("voice@in=voice.wav", "trimmed"), without);
    let error = said(&stage.play(&["--in", "nobody@in=voice.wav", "out"]));
    assert_eq!(error, "voice.wav: there is no strip nobody");
    let error = said(&stage.play(&["--in", "voice@before-fader=voice.wav", "out"]));
    assert_eq!(
        error,
        "voice.wav: nothing can be played into voice@before-fader"
    );
}

#[test]
fn a_plug_in_that_is_not_known_is_refused() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav("voice.wav", RATE, 1, &[0; 128]);
    let more = ["--in", "voice=voice.wav", "out"];
    let error = said(&stage.play_with(&stage.plugin, "another", &more));
    assert_eq!(error, "where is the plug-in astack-testplug?");
    let error = said(&stage.play_with(Path::new("nowhere.vst3"), "astack-testplug", &more));
    assert!(
        error.starts_with("voice: astack-testplug, astack-testplug: "),
        "{error}"
    );
}

#[test]
fn what_was_written_before_stays() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav("voice.wav", RATE, 1, &[0; 128]);
    std::fs::create_dir(stage.path("out")).unwrap();
    let error = said(&stage.play(&["--in", "voice=voice.wav", "out"]));
    assert!(error.starts_with("out: "), "{error}");
}

#[test]
fn what_is_no_sound_is_no_result() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav_of("voice.wav", [f32::NAN; 128]);
    let error = said(&stage.play(&["--in", "voice=voice.wav", "out"]));
    assert_eq!(error, "voice: 1 blocks were no sound");
}

#[test]
fn it_takes_as_long_as_the_sound() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav("voice.wav", RATE, 1, &[0; 9600]);
    let more = ["--in", "voice=voice.wav", "out"];
    let output = stage.play_with(&stage.plugin, "astack-testplug", &more);
    assert!(output.status.success(), "{output:?}");
    let output = String::from_utf8(output.stdout).unwrap();
    // 1.1 s of sound, without the time that the plug-ins take to start.
    let took = output.split_once("825 blocks in ").unwrap().1;
    let took: f64 = took.split_once(" s").unwrap().0.parse().unwrap();
    // It makes up for 10 ms of what its first block was late.
    assert!(took > 1.05, "{output}");
}

#[test]
fn a_file_of_16_bits_is_as_loud_as_one_of_24() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav_with("fine.wav", (RATE, 1, 24), &[bits(0.25); 256]);
    stage.wav_with("coarse.wav", (RATE, 1, 16), &[1 << 13; 256]);
    for name in ["fine", "coarse"] {
        let input = format!("voice={name}.wav");
        let output = stage.play(&["--in", &input, "--tail", "0", name]);
        assert!(output.status.success(), "{output:?}");
    }
    let sound = |name| stage.heard_in(name, "out-05.wav");
    assert!(sound("fine")[0] > 0.0);
    assert_eq!(sound("fine"), sound("coarse"));
}

#[test]
fn more_than_a_file_can_hold_is_refused() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav("voice.wav", RATE, 1, &[0; 128]);
    let error = said(&stage.play(&["--in", "voice=voice.wav", "--tail", "11185", "out"]));
    assert!(error.contains("more than a WAV file holds"), "{error}");
    assert!(!stage.path("out.part").exists());
}

#[test]
fn what_a_failed_run_left_is_told() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav("voice.wav", RATE, 1, &[0; 128]);
    std::fs::create_dir(stage.path("out.part")).unwrap();
    let error = said(&stage.play(&["--in", "voice=voice.wav", "out"]));
    assert_eq!(error, "out.part: it is there already");
    std::fs::remove_dir(stage.path("out.part")).unwrap();
    // A folder may be written with a slash behind it.
    let output = stage.play(&["--in", "voice=voice.wav", "out/"]);
    assert!(output.status.success(), "{output:?}");
    assert!(stage.path("out/out-05.wav").exists());
}

/// The sound would be that of another filter.
#[test]
fn a_setting_that_the_plug_in_does_not_have_is_no_result() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav("voice.wav", RATE, 1, &[0; 128]);
    let plugin = "plugin = \"astack-testplug\"";
    for (title, is_known) in [("Cut", true), ("Muted", false)] {
        let told = format!("{plugin}, mute = \"{title}\"");
        std::fs::write(stage.path("hall.toml"), HALL.replacen(plugin, &told, 1)).unwrap();
        let output = stage.play(&["--in", "voice=voice.wav", title]);
        assert_eq!(output.status.success(), is_known, "{title}");
        assert_eq!(stage.path(title).exists(), is_known, "{title}");
        if !is_known {
            let error = said(&output);
            assert!(error.contains("no setting Muted"), "{error}");
        }
    }
}

#[test]
fn another_plug_in_in_the_file_is_told() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav("voice.wav", RATE, 1, &[0; 128]);
    // A part of its name is not its name.
    let hall = HALL.replace("\"astack-testplug\"", "\"astack\"");
    std::fs::write(stage.path("hall.toml"), hall).unwrap();
    let more = ["--in", "voice=voice.wav", "out"];
    let error = said(&stage.play_with(&stage.plugin, "astack", &more));
    let is_told = error.starts_with("voice: astack, astack: the plug-in in ")
        && error.ends_with(" is astack-testplug, not astack");
    assert!(is_told, "{error}");
}

#[test]
fn a_file_without_sound_and_a_strip_with_two_are_refused() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav("voice.wav", RATE, 1, &[0; 128]);
    stage.wav("empty.wav", RATE, 1, &[]);
    let error = said(&stage.play(&["--in", "voice=empty.wav", "out"]));
    assert_eq!(error, "empty.wav: there is no sound in it");
    let two = ["--in", "voice=voice.wav", "--in", "voice=voice.wav", "out"];
    assert_eq!(
        said(&stage.play(&two)),
        "voice.wav: strip voice has another file already"
    );
}

#[test]
fn a_file_that_ends_too_soon_is_told_with_its_name() {
    let stage = Stage::new(0.5, 1.0);
    stage.wav("voice.wav", RATE, 1, &[0; 12_800]);
    let whole = std::fs::read(stage.path("voice.wav")).unwrap();
    std::fs::write(stage.path("voice.wav"), &whole[..whole.len() / 2]).unwrap();
    let error = said(&stage.play(&["--in", "voice=voice.wav", "out"]));
    assert!(error.starts_with("voice.wav: "), "{error}");
}

/// dfb on the voice in place of the two plug-ins. It takes as long as the sound.
#[test]
fn dfb_is_played_as_it_is_heard_and_tells_what_it_did() {
    let stage = Stage::new(1.0, 1.0);
    let set_up = HALL.replace(
        "{ id = \"filter\", plugin = \"astack-testplug\", key = \"hall@after-mute\", without_db = -12 }",
        "{ id = \"dfb\", own = \"dfb\", key = \"hall@after-mute\", without_db = -12 }",
    );
    assert_ne!(set_up, HALL);
    std::fs::write(stage.path("hall.toml"), set_up).unwrap();
    let settings = std::fs::read_to_string(stage.path("settings.json")).unwrap();
    let mut settings: serde_json::Value = serde_json::from_str(&settings).unwrap();
    let devices = (settings["strips"]["voice"]["devices"].as_object_mut()).unwrap();
    devices.remove("filter");
    let dfb = serde_json::json!({ "pa_after_ms": 5.0, "quieter_there": false });
    let dfb = serde_json::json!({ "on": true, "values": { "dfb": dfb } });
    devices.insert("dfb".into(), dfb);
    std::fs::write(stage.path("settings.json"), settings.to_string()).unwrap();

    let sine = |frame: i32| 0.25 * (f64::from(frame) * 0.02).sin();
    let sound: Vec<i32> = (0..RATE as i32).map(|frame| bits(sine(frame))).collect();
    stage.wav("voice.wav", RATE, 1, &sound);
    let args = ["--in", "voice=voice.wav", "--tail", "0", "out"];
    let error = said(&stage.play(&args));
    assert!(error.starts_with("--fast: dfb falls behind"), "{error}");
    // With dfb's own network it would be another filter than the hall's.
    std::fs::write(stage.path("voice.dfnn"), b"it is none").unwrap();
    let error = said(&stage.play_with(&stage.plugin, "astack-testplug", &args));
    let why = "dfb would not sound as it does in the hall: ";
    assert!(error.contains(why), "{error}");
    std::fs::remove_file(stage.path("voice.dfnn")).unwrap();
    assert!(!stage.path("out.part").exists());
    let output = stage.play_with(&stage.plugin, "astack-testplug", &args);
    assert!(output.status.success(), "{output:?}");
    let told = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(told.contains("voice: dfb: "), "{told}");
    // Of what it played and not of nothing.
    let of = told.split(" blocks since the start").next().unwrap();
    let blocks: u64 = of.rsplit("of ").next().unwrap().parse().unwrap();
    assert!(blocks >= 750, "{told}");
    let voice = stage.heard("out-05.wav");
    let loudest = voice
        .iter()
        .fold(0.0_f32, |most, sample| most.max(sample.abs()));
    assert!(loudest > 0.05, "{loudest}");
}
