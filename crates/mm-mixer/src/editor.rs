//! The window of a plug-in, for a surface that shows it elsewhere and works it: it is
//! opened here, and the surface is told which window it is.

use std::sync::mpsc::Sender;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use mm_plugins::Editor;
use serde::Deserialize;
use tokio::sync::oneshot;

use crate::serve::gone;
use crate::server::Event;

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
}

/// Opening one takes seconds, and nothing else waits for it.
pub(crate) async fn work(events: &Sender<Event>, which: Which, opens: bool) -> Response {
    let (to, found) = oneshot::channel();
    // Without a server its answer never comes, which is an answer too.
    let _ = events.send(Event::Editor(which.clone(), to));
    let editor: Editor = match found.await {
        Ok(Ok(editor)) => editor,
        Ok(Err(why)) => {
            let code = match why {
                NoWindow::Unknown(_) => StatusCode::NOT_FOUND,
                NoWindow::NotLoaded => StatusCode::SERVICE_UNAVAILABLE,
            };
            return (code, why.to_string()).into_response();
        }
        Err(_) => return gone(),
    };
    // In a thread of its own: the program waits for those of its runtime when it ends, and
    // not for this one.
    let (to, done) = oneshot::channel();
    std::thread::spawn(move || to.send(editor.show(opens)));
    match done.await {
        Ok(Ok(window)) => {
            tracing::info!(?which, ?window, "a plug-in's window");
            Json(window).into_response()
        }
        Ok(Err(error)) => {
            tracing::warn!(?which, opens, %error, "a plug-in's window");
            (StatusCode::SERVICE_UNAVAILABLE, error.to_string()).into_response()
        }
        // It broke down, and is in the log.
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
