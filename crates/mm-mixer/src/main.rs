//! The mixer of the hall. This file is three programs: the server, the sound and the
//! processes of the plug-ins, which the server starts.

// Its tasks start it where somebody works, and no window comes up for it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use mm_mixer::{Installed, Mixer};
use tokio::net::TcpListener;

const LOG: &str = "info";

#[derive(Parser)]
#[command(version, about, args_conflicts_with_subcommands = true)]
struct Arguments {
    #[command(subcommand)]
    role: Option<Role>,
    /// The folder with what it is made of: site, data and logs
    #[arg(long)]
    root: Option<PathBuf>,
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

fn main() -> ExitCode {
    if let Some(code) = astack_host::run_if_helper() {
        return code;
    }
    let arguments = Arguments::parse();
    let ended = match (arguments.role, arguments.root) {
        (Some(Role::Sound { log }), _) => sound(log),
        (None, Some(root)) => serve(&root),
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

fn serve(root: &Path) -> Result<(), Box<dyn Error>> {
    let log = mm_mixer::logs(root);
    let _log = wstack_log::start("mixer", env!("CARGO_PKG_VERSION"), Some(&log), LOG)?;
    let ended = play(root);
    if let Err(error) = &ended {
        tracing::error!(%error, "the mixer ends");
    }
    ended
}

fn play(root: &Path) -> Result<(), Box<dyn Error>> {
    let installed = Installed::read(root, std::env::current_exe()?)?;
    let keys = mm_mixer::keys(&installed.keys)?;
    let runtime = tokio::runtime::Runtime::new()?;
    // Before the sound: a second mixer must not get as far as the card.
    let listener = runtime.block_on(TcpListener::bind(installed.listen))?;
    // Before anything is there that has to be written or released at the end.
    let told_to_end = runtime.block_on(async { mm_mixer::told_to_end() })?;
    let mixer = Mixer::start(installed.setup)?;
    runtime.block_on(async {
        // The mixer is there until the end of this function, so this is told first.
        tokio::select! {
            ended = mixer.serve(listener, keys) => ended?,
            () = told_to_end => tracing::info!("the mixer is told to end"),
        }
        Ok(())
    })
}
