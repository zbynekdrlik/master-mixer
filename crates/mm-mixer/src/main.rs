//! The mixer of the hall. This file is three programs: the server, the sound and the
//! processes of the plug-ins, which the server starts.

use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use mm_mixer::{Mixer, Setup};
use mm_sound::Card;

const LOG: &str = "info";

#[derive(Parser)]
#[command(version, about, args_conflicts_with_subcommands = true)]
struct Arguments {
    #[command(subcommand)]
    role: Option<Role>,
    #[command(flatten)]
    server: Option<Server>,
}

#[derive(Subcommand)]
enum Role {
    /// The child with the sound, which the server starts
    #[command(hide = true)]
    Sound {
        #[arg(long)]
        log: Option<PathBuf>,
    },
}

#[derive(Args)]
struct Server {
    /// The set-up file
    #[arg(long)]
    set_up: PathBuf,
    /// The settings. They are written there as they change
    #[arg(long)]
    settings: PathBuf,
    /// Where a plug-in is installed, by the name it has in the set-up file
    #[arg(long = "plugin", value_name = "NAME=FILE", value_parser = pair)]
    plugins: Vec<(String, PathBuf)>,
    /// The ASIO driver of the card. Without one a clock calls for the sound, and
    /// nobody hears it
    #[arg(long)]
    card: Option<String>,
    /// What every input hears all the time where there is no card, up to 1
    #[arg(long, default_value_t = 0.0, conflicts_with = "card")]
    hears: f32,
    /// The folder of the logs. Without one they go to the console
    #[arg(long)]
    log: Option<PathBuf>,
}

fn pair(words: &str) -> Result<(String, PathBuf), String> {
    let (name, file) = words.split_once('=').ok_or("there is no = in it")?;
    Ok((name.to_owned(), file.into()))
}

fn main() -> ExitCode {
    if let Some(code) = astack_host::run_if_helper() {
        return code;
    }
    let arguments = Arguments::parse();
    let ended = match (arguments.role, arguments.server) {
        (Some(Role::Sound { log }), _) => sound(log),
        (None, Some(server)) => serve(server),
        (None, None) => Err("nothing was said to play".into()),
    };
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn sound(log: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    let _log = wstack_log::start("sound", env!("CARGO_PKG_VERSION"), log.as_deref(), LOG)?;
    let ended = mm_sound::run(std::io::stdin(), std::io::stdout());
    match &ended {
        Ok(()) => tracing::info!("the server is gone, and the sound ends"),
        Err(error) => tracing::error!(%error, "the sound ends"),
    }
    Ok(ended?)
}

fn serve(server: Server) -> Result<(), Box<dyn Error>> {
    let log = server.log;
    let _log = wstack_log::start("mixer", env!("CARGO_PKG_VERSION"), log.as_deref(), LOG)?;
    let card = match server.card {
        Some(driver) => Card::Asio(driver),
        None => Card::Clock {
            hears: server.hears,
        },
    };
    let setup = Setup {
        program: std::env::current_exe()?,
        set_up: server.set_up,
        settings: server.settings,
        plugins: server.plugins,
        card,
        log,
    };
    let _mixer = Mixer::start(setup).inspect_err(|error| tracing::error!(%error, "no mixer"))?;
    loop {
        std::thread::park();
    }
}
