//! The windows of the plug-ins, for a surface that shows one elsewhere and works it: it is
//! opened here, and the surface is told which window it is. One is open at a time, and only
//! as long as somebody says that it is still wanted.

use std::fmt::Display;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use astack_host::HostError;
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use mm_plugins::{Editor, Window};
use serde::Deserialize;
use tokio::sync::oneshot;

use crate::serve::gone;
use crate::server::Event;

/// So long a window stays when nobody says that it is still wanted.
const STAYS: Duration = Duration::from_secs(10);

/// Which plug-in.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Which {
    pub strip: String,
    pub device: String,
}

/// Why there is no window.
#[derive(Debug, thiserror::Error)]
pub(crate) enum NoWindow {
    #[error("strip {} has no plug-in {}", .0.strip, .0.device)]
    Unknown(Which),
    #[error("the plug-ins are not loaded")]
    NotLoaded,
    #[error("its window is not open any more")]
    Closed,
    #[error("{0}")]
    Host(#[from] HostError),
}

impl IntoResponse for NoWindow {
    fn into_response(self) -> Response {
        let code = match self {
            Self::Unknown(_) => StatusCode::NOT_FOUND,
            Self::Closed => StatusCode::GONE,
            Self::NotLoaded | Self::Host(_) => StatusCode::SERVICE_UNAVAILABLE,
        };
        (code, self.to_string()).into_response()
    }
}

/// What is to become of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Want {
    Open,
    /// It is still wanted, if it is the one that is open.
    Keep,
    Close,
}

type Shown = Result<Option<Window>, NoWindow>;

struct Ask<T> {
    of: T,
    want: Want,
    answer: oneshot::Sender<Shown>,
}

/// The way to the windows.
#[derive(Clone)]
pub(crate) struct Windows {
    events: Sender<Event>,
    asks: Sender<Ask<Editor>>,
}

impl Windows {
    /// Opening one takes seconds, and nothing else waits for it, also not the end of the
    /// program.
    pub fn new(events: Sender<Event>) -> Self {
        let (asks, asked) = mpsc::channel();
        std::thread::spawn(move || attend(&asked, STAYS, Editor::show, Editor::is_shown));
        Self { events, asks }
    }

    pub async fn work(&self, which: Which, want: Want) -> Response {
        let (to, found) = oneshot::channel();
        // Without a server its answer never comes, which is an answer too.
        let _ = self.events.send(Event::Editor(which, to));
        let of = match found.await {
            Ok(Ok(editor)) => editor,
            Ok(Err(why)) => return why.into_response(),
            Err(_) => return gone(),
        };
        let (answer, done) = oneshot::channel();
        // As above.
        let _ = self.asks.send(Ask { of, want, answer });
        match done.await {
            Ok(Ok(window)) => Json(window).into_response(),
            Ok(Err(why)) => why.into_response(),
            // It broke down, and is in the log.
            Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    }
}

/// Does what is asked, one after the other, so that there are never two windows. One that
/// nobody wanted for so long is closed.
fn attend<T: PartialEq + Display>(
    asks: &Receiver<Ask<T>>,
    stays: Duration,
    show: impl Fn(&T, bool) -> Result<Option<Window>, HostError>,
    is_shown: impl Fn(&T) -> Result<bool, HostError>,
) {
    let close = |of: &T, why| {
        let shown = show(of, false);
        tracing::info!(%of, ?shown, why, "the window of a plug-in is closed");
        Ok(shown?)
    };
    let mut open: Option<(T, Window, Instant)> = None;
    loop {
        let next = match &open {
            Some((.., until)) => asks.recv_timeout(until.saturating_duration_since(Instant::now())),
            None => asks.recv().map_err(RecvTimeoutError::from),
        };
        let Ask { of, want, answer } = match next {
            Ok(ask) => ask,
            Err(RecvTimeoutError::Timeout) => {
                if let Some((of, ..)) = open.take() {
                    drop(close(&of, "nobody wants it any more"));
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // It is put back when it stays.
        let same = open.take_if(|(is, ..)| *is == of);
        let shown: Shown = match want {
            Want::Open => {
                if let Some((other, ..)) = open.take() {
                    drop(close(&other, "another one is wanted"));
                }
                let shown = show(&of, true);
                tracing::info!(%of, ?shown, "the window of a plug-in is opened");
                if let Ok(Some(window)) = shown {
                    open = Some((of, window, Instant::now() + stays));
                }
                shown.map_err(NoWindow::from)
            }
            Want::Keep => match same.map(|(of, window, _)| (is_shown(&of), of, window)) {
                Some((Ok(true), of, window)) => {
                    open = Some((of, window, Instant::now() + stays));
                    Ok(Some(window))
                }
                Some((Err(why), ..)) => Err(why.into()),
                Some((Ok(false), ..)) | None => Err(NoWindow::Closed),
            },
            Want::Close => close(&of, "somebody closes it"),
        };
        // Who asked may be gone.
        drop(answer.send(shown));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    /// What is on a desktop, and what was done there.
    #[derive(Default)]
    struct Desktop {
        open: Vec<u64>,
        done: Vec<(u64, bool)>,
        is_gone: bool,
    }

    impl Desktop {
        /// 0 has no window.
        fn show(&mut self, of: u64, is_open: bool) -> Result<Option<Window>, HostError> {
            self.done.push((of, is_open));
            self.open.retain(|open| *open != of);
            if !is_open {
                return Ok(None);
            }
            if of == 0 {
                return Err(HostError::Down);
            }
            self.open.push(of);
            assert_eq!(self.open.len(), 1, "one at a time");
            let (handle, process) = (of, 1);
            Ok(Some(Window { handle, process }))
        }

        fn is_shown(&self, of: u64) -> Result<bool, HostError> {
            (!self.is_gone)
                .then(|| self.open.contains(&of))
                .ok_or(HostError::Down)
        }
    }

    struct Surface {
        asks: Sender<Ask<u64>>,
        desktop: Arc<Mutex<Desktop>>,
    }

    impl Surface {
        fn new(stays: Duration) -> Self {
            let (asks, asked) = mpsc::channel();
            let desktop = Arc::<Mutex<Desktop>>::default();
            let there = Arc::clone(&desktop);
            std::thread::spawn(move || {
                let show = |of: &u64, is_open| there.lock().unwrap().show(*of, is_open);
                attend(&asked, stays, show, |of| {
                    there.lock().unwrap().is_shown(*of)
                });
            });
            Self { asks, desktop }
        }

        /// The window that it is told, 0 for none, or why there is none.
        fn ask(&self, of: u64, want: Want) -> Result<u64, String> {
            let (answer, done) = oneshot::channel();
            self.asks.send(Ask { of, want, answer }).unwrap();
            let shown = done.blocking_recv().unwrap();
            shown
                .map(|window| window.map_or(0, |window| window.handle))
                .map_err(|why| why.to_string())
        }

        fn open(&self) -> Vec<u64> {
            self.desktop.lock().unwrap().open.clone()
        }

        fn done(&self) -> Vec<(u64, bool)> {
            std::mem::take(&mut self.desktop.lock().unwrap().done)
        }
    }

    #[test]
    fn one_window_is_open_at_a_time() {
        let surface = Surface::new(LONG);
        let closed = Err(NoWindow::Closed.to_string());
        assert_eq!(surface.ask(1, Want::Keep), closed);
        assert_eq!(surface.ask(1, Want::Open), Ok(1));
        // It is found again, and not closed for that.
        assert_eq!(surface.ask(1, Want::Open), Ok(1));
        assert_eq!(surface.done(), [(1, true), (1, true)]);
        assert_eq!(surface.ask(2, Want::Open), Ok(2));
        assert_eq!(surface.done(), [(1, false), (2, true)]);
        // Who had the first one is told, and does not take the place of the second one.
        assert_eq!(surface.ask(1, Want::Keep), closed);
        assert_eq!(surface.ask(1, Want::Close), Ok(0));
        assert_eq!(surface.ask(2, Want::Keep), Ok(2));
        assert_eq!(surface.open(), [2]);
        assert_eq!(surface.ask(2, Want::Close), Ok(0));
        assert_eq!(surface.ask(2, Want::Keep), closed);
        assert_eq!(surface.done(), [(1, false), (2, false)]);
        // Somebody closed it at the computer. It is not open again by itself.
        assert_eq!(surface.ask(1, Want::Open), Ok(1));
        surface.desktop.lock().unwrap().open.clear();
        assert_eq!(surface.ask(1, Want::Keep), closed);
        surface.desktop.lock().unwrap().open.push(1);
        assert_eq!(surface.ask(1, Want::Keep), closed);
        assert_eq!(surface.ask(1, Want::Close), Ok(0));
        // One without a window takes that of the other all the same.
        let down = Err(HostError::Down.to_string());
        surface.done();
        assert_eq!(surface.ask(2, Want::Open), Ok(2));
        assert_eq!(surface.ask(0, Want::Open), down);
        assert_eq!(surface.ask(0, Want::Keep), closed);
        assert_eq!(surface.ask(2, Want::Keep), closed);
        assert_eq!(surface.done(), [(2, true), (2, false), (0, true)]);
        // Its plug-ins ended.
        assert_eq!(surface.ask(2, Want::Open), Ok(2));
        surface.desktop.lock().unwrap().is_gone = true;
        assert_eq!(surface.ask(2, Want::Keep), down);
        assert_eq!(surface.ask(2, Want::Keep), closed);
    }

    #[test]
    fn a_window_that_nobody_wants_any_more_is_closed() {
        let stays = Duration::from_millis(600);
        let surface = Surface::new(stays);
        assert_eq!(surface.ask(1, Want::Open), Ok(1));
        let opened = Instant::now();
        while opened.elapsed() < 2 * stays {
            assert_eq!(surface.ask(1, Want::Keep), Ok(1));
            std::thread::sleep(stays / 20);
        }
        let last = Instant::now();
        assert_eq!(surface.ask(1, Want::Keep), Ok(1));
        while !surface.open().is_empty() {
            assert!(last.elapsed() < LONG, "it stays");
            std::thread::sleep(stays / 50);
        }
        assert!(last.elapsed() >= stays, "{:?}", last.elapsed());
        assert_eq!(surface.done(), [(1, true), (1, false)]);
        assert!(surface.ask(1, Want::Keep).is_err());
    }
}
