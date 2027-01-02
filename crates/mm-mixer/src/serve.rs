//! The mixer in the network.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{HOST, ORIGIN};
use axum::http::uri::Authority;
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::serve::ListenerExt;
use axum::{Json, Router};
use serde::Deserialize;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};
use wstack_mixer::serve::{Keys, May, WeakKey};

use crate::editor::{Want, Windows};
use crate::rig::Rig;
use crate::server::Event;
use crate::{Mixer, Status, page};

/// The tunnel writes here whom it speaks for.
const FROM_OUTSIDE: &str = "cf-connecting-ip";

/// What was answered when the mixer ends is sent in this time.
const SENT: Duration = Duration::from_millis(100);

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
    let written = written(file)?;
    Keys::new(written.write, written.read).map_err(|weak| KeyError::Weak(file.into(), weak))
}

/// The key that may do everything, for a program of ours on the same computer.
///
/// # Errors
///
/// Fails for a file that is not there or has something else in it.
pub fn write_key(file: &Path) -> Result<String, KeyError> {
    Ok(written(file)?.write)
}

fn written(file: &Path) -> Result<Written, KeyError> {
    let text = std::fs::read_to_string(file).map_err(|error| KeyError::File(file.into(), error))?;
    serde_json::from_str(&text).map_err(|_| KeyError::NoKeys(file.into()))
}

/// What is asked beside the surfaces: by the installer, and by whoever lets the mixer
/// play in the place of another program or the other way round.
#[derive(Clone)]
struct Beside {
    keys: Keys,
    status: watch::Receiver<Status>,
    events: Sender<Event>,
    windows: Windows,
    rig: Rig,
}

impl Beside {
    fn router(self) -> Router {
        let door = page::door(self.status.clone());
        Router::new()
            .route(
                "/api/on",
                post(async |State(to): State<Self>| to.switch(true).await),
            )
            .route(
                "/api/off",
                post(async |State(to): State<Self>| to.switch(false).await),
            )
            .route("/api/stop", post(async |State(to): State<Self>| to.stop()))
            .route(
                "/api/window/open",
                post(async |State(to): State<Self>, Json(which)| {
                    to.windows.work(which, Want::Open).await
                }),
            )
            .route(
                "/api/window/keep",
                post(async |State(to): State<Self>, Json(which)| {
                    to.windows.work(which, Want::Keep).await
                }),
            )
            .route(
                "/api/window/close",
                post(async |State(to): State<Self>, Json(which)| {
                    to.windows.work(which, Want::Close).await
                }),
            )
            .layer(middleware::from_fn_with_state(self.keys.clone(), only_some))
            .route(
                "/api/status",
                get(async |State(to): State<Self>| to.status()),
            )
            .with_state(self)
            .nest("/status", door)
            .fallback(async |request: Request| page::file(&request))
    }

    fn status(&self) -> Response {
        Json(self.rig.told(&self.status.borrow())).into_response()
    }

    /// Off is answered when the sound has ended and the card is free; on at once.
    async fn switch(&self, on: bool) -> Response {
        let (done, is_done) = oneshot::channel();
        // Without a server its answer never comes, which is an answer too.
        let _ = self.events.send(Event::Switch(on, done));
        match is_done.await {
            Ok(Ok(())) => self.status(),
            Ok(Err(why)) => (StatusCode::INTERNAL_SERVER_ERROR, why).into_response(),
            Err(_) => gone(),
        }
    }

    /// The program ends, as it does when it is told to in its console.
    fn stop(&self) -> Response {
        match self.events.send(Event::End) {
            Ok(()) => self.status(),
            Err(_) => gone(),
        }
    }
}

pub(crate) fn gone() -> Response {
    (StatusCode::SERVICE_UNAVAILABLE, "the mixer ends").into_response()
}

async fn only_some(
    State(keys): State<Keys>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let is_page = request.headers().contains_key(ORIGIN);
    let is_outside = is_outside(request.headers());
    let key = keys.may(&request);
    let what = request.uri().path();
    if !may_switch(key, from.ip(), is_page || is_outside) {
        tracing::warn!(%what, %from, ?key, is_page, is_outside, "refused");
        let why = "this needs the key that may write, or a program on the mixer's own computer";
        return (StatusCode::FORBIDDEN, why).into_response();
    }
    // That comes every few seconds.
    if what == "/api/window/keep" {
        tracing::debug!(%what, %from, ?key, "asked");
    } else {
        tracing::info!(%what, %from, ?key, "asked");
    }
    next.run(request).await
}

/// The tunnel ends on the mixer's computer, so whoever comes through it seems to be a program there. It
/// can be told not to say whom it speaks for, but then there is still the name that was asked for.
fn is_outside(headers: &HeaderMap) -> bool {
    let asked = headers.get(HOST).and_then(|host| host.to_str().ok());
    let asked = asked.and_then(|host| host.parse::<Authority>().ok());
    let is_here = asked.is_some_and(|asked| {
        let address = asked.host().trim_matches(['[', ']']).parse::<IpAddr>();
        asked.host() == "localhost" || address.is_ok_and(|address| address.is_loopback())
    });
    !is_here || headers.contains_key(FROM_OUTSIDE)
}

/// Without a key only this computer itself may, as its installer has none: no page that somebody
/// has open on it, and nobody who comes through its tunnel.
fn may_switch(key: Option<May>, from: IpAddr, is_other: bool) -> bool {
    key == Some(May::Write) || !is_other && from.to_canonical().is_loopback()
}

impl Mixer {
    /// Answers surfaces as long as there is a mixer, or until somebody ends it through
    /// the network.
    ///
    /// # Errors
    ///
    /// Says why it ends.
    pub async fn serve(&self, listener: TcpListener, keys: Keys) -> Result<(), ServeError> {
        tracing::info!(address = %listener.local_addr()?, "surfaces are answered");
        let beside = Beside {
            keys: keys.clone(),
            status: self.status.clone(),
            events: self.events.clone(),
            windows: Windows::new(self.events.clone()),
            rig: self.rig.clone(),
        };
        let router = self.desk.router(keys, page::DOMAINS, beside.router());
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
            ended = async { runs.wait_for(|has_ended| *has_ended).await.is_ok() } => {
                if !ended {
                    return Err(ServeError::Ended);
                }
                tokio::time::sleep(SENT).await;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::mpsc;

    use super::*;

    /// Whoever asks just when it ends must not take it for done.
    #[tokio::test]
    async fn a_mixer_that_has_ended_does_nothing_more() {
        let status = Status {
            version: "0.0.0".into(),
            on: true,
            plays: true,
            because: None,
            passed_by: BTreeSet::new(),
            unasked: BTreeSet::new(),
            unset: BTreeSet::new(),
            unsaved: None,
            unused_network: None,
            settings: crate::Begun::default(),
            crashes: 0,
            counts: None,
        };
        let events = mpsc::channel().0;
        let beside = Beside {
            keys: Keys::new("a-key-that-only-this-test-has".into(), None).unwrap(),
            status: watch::channel(status).1,
            windows: Windows::new(events.clone()),
            rig: Rig::of(Path::new("no-such-file")),
            events,
        };
        assert_eq!(beside.stop().status(), StatusCode::SERVICE_UNAVAILABLE);
        for on in [true, false] {
            let answer = beside.switch(on).await;
            assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
        }
    }

    #[test]
    fn what_the_tunnel_brings_is_from_outside() {
        for (host, tells, is) in [
            (Some("127.0.0.1:8500"), false, false),
            (Some("localhost:8500"), false, false),
            (Some("[::1]:8500"), false, false),
            (Some("127.0.0.1:8500"), true, true),
            (Some("mixer.newlevel.media"), false, true),
            (Some("192.0.2.7:8500"), false, true),
            (None, false, true),
        ] {
            let mut headers = HeaderMap::new();
            if let Some(host) = host {
                headers.insert(HOST, host.parse().unwrap());
            }
            if tells {
                headers.insert(FROM_OUTSIDE, "192.0.2.7".parse().unwrap());
            }
            assert_eq!(is_outside(&headers), is, "{host:?} {tells}");
        }
    }

    #[test]
    fn a_program_on_this_computer_or_the_key_may_switch() {
        let (reads, writes) = (Some(May::Read), Some(May::Write));
        for (key, from, is_page, may) in [
            (None, "127.0.0.1", false, true),
            (None, "::1", false, true),
            (None, "::ffff:127.0.0.1", false, true),
            (None, "127.0.0.1", true, false),
            (None, "192.0.2.7", false, false),
            (None, "::ffff:192.0.2.7", false, false),
            (reads, "192.0.2.7", false, false),
            (reads, "127.0.0.1", true, false),
            (writes, "192.0.2.7", false, true),
            (writes, "127.0.0.1", true, true),
        ] {
            let is = may_switch(key, from.parse().unwrap(), is_page);
            assert_eq!(is, may, "{key:?} {from} {is_page}");
        }
    }
}
