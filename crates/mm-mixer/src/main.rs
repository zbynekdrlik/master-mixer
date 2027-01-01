//! The mixer of the hall. This file is three programs: the server, the sound and the
//! processes of the plug-ins, which the server starts.

use std::error::Error;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use mm_mixer::{Mixer, Setup};
use mm_sound::Card;
use tokio::net::TcpListener;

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
    /// Where surfaces are answered
    #[arg(long, value_name = "ADDRESS:PORT")]
    listen: SocketAddr,
    /// The file with the keys of those that are let in:
    /// {"write": "a key", "read": "another"}
    #[arg(long, value_name = "FILE")]
    keys: PathBuf,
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
    let ended = mm_sound::run(mm_mixer::input()?, std::io::stdout());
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
    let ended = play(setup, server.listen, &server.keys);
    if let Err(error) = &ended {
        tracing::error!(%error, "the mixer ends");
    }
    ended
}

fn play(setup: Setup, listen: SocketAddr, keys: &Path) -> Result<(), Box<dyn Error>> {
    let keys = mm_mixer::keys(keys)?;
    let runtime = tokio::runtime::Runtime::new()?;
    // Before the sound: a second mixer must not get as far as the card.
    let listener = runtime.block_on(TcpListener::bind(listen))?;
    let mixer = Mixer::start(setup)?;
    runtime.block_on(async {
        tokio::select! {
            ended = mixer.serve(listener, keys) => ended?,
            told = told_to_end() => {
                told?;
                tracing::info!("the mixer is told to end");
            }
        }
        Ok(())
    })
}

#[cfg(unix)]
async fn told_to_end() -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};

    let (mut ends, mut breaks) = (
        signal(SignalKind::terminate())?,
        signal(SignalKind::interrupt())?,
    );
    tokio::select! {
        _ = ends.recv() => {}
        _ = breaks.recv() => {}
    }
    Ok(())
}

/// By its console, or by whoever closes the window of that.
#[cfg(windows)]
async fn told_to_end() -> std::io::Result<()> {
    use tokio::signal::windows::{ctrl_c, ctrl_close};

    let (mut breaks, mut closes) = (ctrl_c()?, ctrl_close()?);
    tokio::select! {
        _ = breaks.recv() => {}
        _ = closes.recv() => {}
    }
    Ok(())
}
