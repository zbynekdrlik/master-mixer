//! Plays files through the mixer and writes what the hall would hear, one file
//! for each channel of the card. It is the mixer of the hall with its plug-ins,
//! only that it waits for them as long as they need.
//!
//! It takes as long as the sound: dfb looks for the way of the sound through the
//! hall in a thread of its own, which falls behind when blocks come faster than
//! they are heard. Without it `--fast` gives the same sound sooner.
//!
//! It fails when a single block went past the plug-ins or came out of a device
//! broken, so that nothing is compared with a sound that is not the mixer's.

#![deny(clippy::indexing_slicing)]

mod files;
mod length;
mod pace;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::Parser;
use mm_dfb::Filters;
use mm_mix::{Mixer, Plan};
use mm_plugins::Plugins;
use mm_settings::Settings;
use mm_site::{Site, Source, Tap};

use files::{Recorded, Written};
use length::Length;
use pace::Pace;

/// A block that is not there by then never comes.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// The set-up file
    #[arg(long)]
    set_up: PathBuf,
    /// The settings, as mm-import writes them
    #[arg(long)]
    settings: PathBuf,
    /// Where a plug-in is installed, by the name it has in the set-up file
    #[arg(long = "plugin", value_name = "NAME=FILE", value_parser = pair)]
    plugins: Vec<(String, PathBuf)>,
    /// What comes into a strip from the card: a WAV file with as many channels as it has, or
    /// with two that are the same. As voice@in what was recorded there, which has the trim
    /// already
    #[arg(long = "in", value_name = "STRIP[@in]=FILE", value_parser = pair, required = true)]
    inputs: Vec<(String, PathBuf)>,
    /// Writes the sound of this place too, as voice@after-fader
    #[arg(long = "at", value_name = "PLACE")]
    places: Vec<Tap>,
    /// So many seconds more than the longest file
    #[arg(long, default_value_t = 1)]
    tail: u32,
    /// As fast as it goes; not with a device that computes beside the sound, as
    /// dfb does
    #[arg(long)]
    fast: bool,
    /// A folder that is not there yet
    to: PathBuf,
}

fn pair(words: &str) -> Result<(String, PathBuf), String> {
    let (name, file) = words.split_once('=').ok_or("there is no = in it")?;
    Ok((name.to_owned(), file.into()))
}

fn main() -> ExitCode {
    // The process of a chain of plug-ins is this program once more.
    if let Some(code) = astack_host::run_if_helper() {
        return code;
    }
    match run(&Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn text(file: &Path) -> Result<String, String> {
    std::fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))
}

fn run(args: &Args) -> Result<(), Box<dyn Error>> {
    let site = Site::parse(&text(&args.set_up)?)?;
    let mut settings: Settings = serde_json::from_str(&text(&args.settings)?)?;
    // It has its name once it is a result.
    let name = args.to.file_name().ok_or("the folder needs a name")?;
    let part = (args.to).with_file_name(format!("{}.part", name.display()));
    for folder in [&args.to, &part] {
        if folder.exists() {
            return Err(format!("{}: it is there already", folder.display()).into());
        }
    }
    let mut inputs: Vec<Recorded> = Vec::new();
    for (place, file) in &args.inputs {
        let strip = match place.split_once('@') {
            Some((strip, "in")) => {
                if let Some(settings) = settings.strips.get_mut(strip) {
                    settings.trim_db = 0.0;
                }
                strip
            }
            Some(_) => {
                let file = file.display();
                return Err(format!("{file}: nothing can be played into {place}").into());
            }
            None => place,
        };
        if inputs.iter().any(|input| input.strip == strip) {
            let file = file.display();
            return Err(format!("{file}: strip {strip} has another file already").into());
        }
        inputs.push(Recorded::open(file, strip, &site)?);
    }
    let longest = inputs.iter().map(Recorded::frames).max().unwrap_or(0);
    let length = Length::new(site.rate, site.block, longest, args.tail)
        .ok_or("that is more than a WAV file holds")?;
    let plan = Plan::new(&site, &settings, &args.places)?;
    let filters = plan.filters();
    if args.fast && filters.iter().any(|filter| filter.on) {
        return Err("--fast: dfb falls behind, and would not sound as it does in the hall".into());
    }
    let chains = plan.chains();
    let program = std::env::current_exe()?;
    let mut plugins = mm_plugins::open(&program, &chains, &args.plugins, &site)?;
    plugins.wait()?;
    for (strip, names) in plugins.names() {
        println!("{strip}: {}", names.join(", "));
    }
    let sound = (site.rate, site.block);
    let folder = args.set_up.parent().unwrap_or(Path::new(""));
    let (relays, mut filters) = mm_dfb::open(&filters, sound, folder)?;
    if let Some(why) = filters.as_ref().and_then(Filters::unused) {
        return Err(format!("dfb would not sound as it does in the hall: {why}").into());
    }
    let mut mixer = plan.build(mm_plugins::enter(&chains, &plugins.doors())?, relays)?;
    let silent = site.strips.iter().filter(|strip| {
        matches!(strip.source, Source::Card(_))
            && !inputs.iter().any(|input| input.strip == strip.id)
    });
    let silent: Vec<&str> = silent.map(|strip| strip.id.as_str()).collect();
    if !silent.is_empty() {
        println!("no sound was given for {}", silent.join(", "));
    }

    std::fs::create_dir(&part).map_err(|error| format!("{}: {error}", part.display()))?;
    let mut written = Written::create(&part, &mixer, &args.places, site.rate)?;

    let time = length::time(site.rate, site.block);
    let mut pace = Pace::new(if args.fast { Duration::ZERO } else { time });
    let mut began = Instant::now();
    for block in 0..length.all() {
        pace.wait();
        let is_sound = block >= length.silence;
        if block == length.silence {
            began = Instant::now();
        }
        if is_sound {
            for input in &mut inputs {
                let strip = mixer.controls.strip(&input.strip).ok_or("no such strip")?;
                input.read(mixer.sound.engine.input(strip, site.block))?;
            }
        }
        let start = block * site.block as u64;
        (mixer.sound.engine).process(start, site.block, &[Instant::now() + PATIENCE]);
        if is_sound {
            written.write(&mut mixer, site.block)?;
        }
    }
    // The last block is heard out too.
    pace.wait();
    let took = began.elapsed().as_secs_f64();
    written.finish()?;
    for line in filters.iter_mut().flat_map(Filters::report) {
        println!("{line}");
    }
    check(&mixer, &mut plugins, filters.as_ref(), length.all())?;
    std::fs::rename(&part, &args.to)
        .map_err(|error| format!("{} is whole, but keeps its name: {error}", part.display()))?;
    let blocks = length.sound;
    println!("{blocks} blocks in {took:.2} s, and every one went through all plug-ins");
    Ok(())
}

/// Whether what was written is what the mixer makes of the files.
fn check(
    mixer: &Mixer,
    plugins: &mut Plugins,
    filters: Option<&Filters>,
    blocks: u64,
) -> Result<(), Box<dyn Error>> {
    let mut problems = plugins.problems(blocks);
    problems.extend(filters.into_iter().flat_map(Filters::problems));
    let broken = mixer.controls.broken().into_iter();
    problems.extend(broken.map(|(name, blocks)| format!("{name}: {blocks} blocks were no sound")));
    if problems.is_empty() {
        return Ok(());
    }
    Err(problems.join("\n").into())
}
