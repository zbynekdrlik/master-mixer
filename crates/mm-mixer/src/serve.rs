//! The mixer in the network.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use axum::Router;
use axum::serve::ListenerExt;
use serde::Deserialize;
use tokio::net::TcpListener;
use wstack_mixer::serve::{Keys, WeakKey};

use crate::Mixer;

/// Why nobody can be let in.
#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("{0}: {1}")]
    File(PathBuf, std::io::Error),
    /// Without what is written there: it may be a key.
    #[error(
        "{0} is no {{\"write\": \"a key\", \"read\": \"another\"}}, where read can be left out"
    )]
    NoKeys(PathBuf),
    #[error("{0}: {1}")]
    Weak(PathBuf, WeakKey),
}

/// Why surfaces are not answered any more.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("the mixer itself has ended")]
    Ended,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    /// For whoever may do everything.
    write: String,
    /// For whoever may only look and listen.
    read: Option<String>,
}

/// The keys of the programs that are let in.
///
/// # Errors
///
/// Fails for a file that is not there or has something else in it, and for a key that
/// could be guessed.
pub fn keys(file: &Path) -> Result<Keys, KeyError> {
    let at = || file.to_path_buf();
    let text = std::fs::read_to_string(file).map_err(|error| KeyError::File(at(), error))?;
    let written: Written = serde_json::from_str(&text).map_err(|_| KeyError::NoKeys(at()))?;
    Keys::new(written.write, written.read).map_err(|weak| KeyError::Weak(at(), weak))
}

impl Mixer {
    /// Answers surfaces as long as there is a mixer.
    ///
    /// # Errors
    ///
    /// Says why it ends.
    pub async fn serve(&self, listener: TcpListener, keys: Keys) -> Result<(), ServeError> {
        tracing::info!(address = %listener.local_addr()?, "surfaces are answered");
        let router = self.desk.router(keys, &[], Router::new());
        let service = router.into_make_service_with_connect_info::<SocketAddr>();
        // Else an answer waits until more is to be sent.
        let listener = listener.tap_io(|stream| {
            if let Err(error) = stream.set_nodelay(true) {
                tracing::warn!(%error, "answers may come late");
            }
        });
        let mut runs = self.runs.clone();
        tokio::select! {
            ended = async { axum::serve(listener, service).await } => Ok(ended?),
            // Nothing is ever said there, so this is its end.
            _ = runs.changed() => Err(ServeError::Ended),
        }
    }
}
