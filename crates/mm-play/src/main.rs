//! Plays files through the mixer and writes what the hall would hear, one file
//! for each channel of the card. It is the mixer of the hall with its plug-ins,
//! only that it waits for them as long as they need.
//!
//! It takes as long as the sound: dfb looks for the way of the sound through the
//! hall in a thread of its own, which falls behind when blocks come faster than
//! they are heard. Without such a plug-in `--fast` gives the same sound sooner.
//!
//! It fails when a single block went past the plug-ins or came out of a device
//! broken, so that nothing is compared with a sound that is not the mixer's.

#![deny(clippy::indexing_slicing)]

mod files;
mod hosted;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::Parser;
use mm_mix::{Mixer, Plan};
use mm_settings::Settings;
use mm_site::{Site, Source, Tap};

use files::{Recorded, Written};
use hosted::Plugins;

/// A block that is not there by then never comes.
const PATIENCE: Duration = Duration::from_secs(20);
/// So long it plays silence first, which is not written: what fades when a mixer
/// starts has come to rest by then, and the first sound is heard as it is set.
const SILENCE_MS: u64 = 50;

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
    /// The sound of a strip: a WAV file with as many channels as it has
    #[arg(long = "in", value_name = "STRIP=FILE", value_parser = pair, required = true)]
    inputs: Vec<(String, PathBuf)>,
    /// Writes the sound of this place too, as voice@after-fader
    #[arg(long = "at", value_name = "PLACE")]
    places: Vec<Tap>,
    /// So many seconds more than the longest file
    #[arg(long, default_value_t = 1)]
    tail: u32,
    /// As fast as it goes; not with a plug-in that computes beside the sound, as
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
    let settings: Settings = serde_json::from_str(&text(&args.settings)?)?;
    let mut inputs: Vec<Recorded> = Vec::new();
    for (strip, file) in &args.inputs {
        if inputs.iter().any(|input| input.strip == *strip) {
            let file = file.display();
            return Err(format!("{file}: strip {strip} has another file already").into());
        }
        inputs.push(Recorded::open(file, strip, &site)?);
    }
    let plan = Plan::new(&site, &settings, &args.places)?;
    let (chains, plugins) = hosted::open(&plan.chains(), &args.plugins, &site)?;
    let mut mixer = plan.build(chains)?;
    let silent = site.strips.iter().filter(|strip| {
        matches!(strip.source, Source::Card(_))
            && !inputs.iter().any(|input| input.strip == strip.id)
    });
    let silent: Vec<&str> = silent.map(|strip| strip.id.as_str()).collect();
    if !silent.is_empty() {
        println!("no sound was given for {}", silent.join(", "));
    }

    if args.to.exists() {
        return Err(format!("{}: it is there already", args.to.display()).into());
    }
    // It has its name once it is a result.
    let mut part = args.to.clone().into_os_string();
    part.push(".part");
    let part = PathBuf::from(part);
    std::fs::create_dir(&part).map_err(|error| format!("{}: {error}", part.display()))?;
    let mut written = Written::create(&part, &mixer, &args.places, site.rate)?;

    let longest = inputs.iter().map(Recorded::frames).max().unwrap_or(0);
    let blocks = |frames: u64| frames.div_ceil(site.block as u64);
    let silence = blocks(u64::from(site.rate) * SILENCE_MS / 1000);
    let sound = blocks(longest + u64::from(args.tail) * u64::from(site.rate));
    let mut pace = Pace::new(&site, args.fast);
    for block in 0..silence + sound {
        pace.wait();
        let is_sound = block >= silence;
        if is_sound {
            for input in &mut inputs {
                let strip = mixer.strip(&input.strip).ok_or("no such strip")?;
                input.read(mixer.engine.input(strip, site.block))?;
            }
        }
        let start = block * site.block as u64;
        (mixer.engine).process(start, site.block, &[Instant::now() + PATIENCE]);
        if is_sound {
            written.write(&mut mixer, site.block)?;
        }
    }
    written.finish()?;
    check(&mixer, &plugins, silence + sound)?;
    std::fs::rename(&part, &args.to)?;
    println!("{sound} blocks, and every one went through all plug-ins{pace}");
    Ok(())
}

/// Hands out the blocks no faster than they are heard.
struct Pace {
    /// A block's own time; none when nobody waits for it.
    block: Duration,
    due: Instant,
    /// How long after its time a block was begun at most.
    behind: Duration,
}

impl Pace {
    fn new(site: &Site, is_fast: bool) -> Self {
        let block = Duration::from_secs_f64(site.block as f64 / f64::from(site.rate));
        Self {
            block: if is_fast { Duration::ZERO } else { block },
            due: Instant::now(),
            behind: Duration::ZERO,
        }
    }

    fn wait(&mut self) {
        if self.block.is_zero() {
            return;
        }
        std::thread::sleep(self.due.saturating_duration_since(Instant::now()));
        self.behind = self.behind.max(self.due.elapsed());
        self.due += self.block;
    }
}

impl std::fmt::Display for Pace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.block.is_zero() {
            return f.write_str(", faster than it is heard");
        }
        write!(f, ", begun {} ms late at most", self.behind.as_millis())
    }
}

/// Whether what was written is what the mixer makes of the files.
fn check(mixer: &Mixer, plugins: &Plugins, blocks: u64) -> Result<(), Box<dyn Error>> {
    let mut problems = plugins.problems(blocks);
    let broken = mixer.broken().into_iter();
    problems.extend(broken.map(|(name, blocks)| format!("{name}: {blocks} blocks were no sound")));
    if problems.is_empty() {
        return Ok(());
    }
    Err(problems.join("\n").into())
}
