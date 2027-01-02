//! What dcontroller reads of every program in the rig, beside what this one says of itself: its
//! `docs/rig-service-contract.md`, version 2.

use std::path::Path;
use std::time::SystemTime;

use mm_state::words::{Health, health};
use rig_service::{CONTRACT, MACHINE_FILE, Machine, PowerState, machine_from_json};
use serde::Serialize;

use crate::Status;

/// What stays as long as the program runs.
#[derive(Clone, Debug)]
pub(crate) struct Rig {
    run_id: String,
    machine: Option<Machine>,
}

/// Our own fields stay as they are, for the page, the icon and the surface.
#[derive(Serialize)]
pub(crate) struct Told<'a> {
    #[serde(flatten)]
    status: &'a Status,
    app: &'static str,
    run_id: &'a str,
    health: Health,
    problems: Vec<String>,
    contract: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine: Option<&'a Machine>,
    state: PowerState,
    /// One press on a map must not silence the hall. There and back goes the mixer's own icon.
    switchable: bool,
}

impl Rig {
    /// `file` has the computer's name in the rig and its addresses. The hall is heard without it
    /// too, so what is wrong with it is only told.
    pub fn of(file: &Path) -> Self {
        let text = std::fs::read_to_string(file);
        let machine = text.map_err(|error| error.to_string());
        let machine = machine.and_then(|text| machine_from_json(&text));
        // There it names the file of another computer.
        let machine = machine.map_err(|error| error.replace(&format!("{MACHINE_FILE}: "), ""));
        if let Err(error) = &machine {
            tracing::warn!(file = %file.display(), %error, "nobody is told on which computer this is");
        }
        let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let since = since.map_or(0, |since| since.as_millis());
        Self {
            run_id: format!("{}-{since:x}", std::process::id()),
            machine: machine.ok(),
        }
    }

    pub fn told<'a>(&'a self, status: &'a Status) -> Told<'a> {
        let (health, problems) = health(status);
        Told {
            status,
            app: "master-mixer",
            run_id: &self.run_id,
            health,
            problems,
            contract: CONTRACT,
            machine: self.machine.as_ref(),
            state: if status.on {
                PowerState::On
            } else {
                PowerState::Off
            },
            switchable: false,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use mm_state::because;
    use serde_json::json;

    use super::*;

    /// As it goes out: whoever reads it knows the words of the contract and not ours.
    #[test]
    fn what_is_wrong_is_in_the_answer() {
        let rig = Rig::of(Path::new("no-such-file"));
        let mut status = Status {
            version: "1.2.3".into(),
            on: false,
            plays: false,
            because: Some(because::STUCK.into()),
            passed_by: [].into(),
            unasked: [].into(),
            unset: [].into(),
            unsaved: None,
            unused_network: None,
            settings: crate::Begun::default(),
            crashes: 0,
            counts: None,
        };
        let told = |status: &Status| {
            let told = serde_json::to_value(rig.told(status)).unwrap();
            let problems = told["problems"].as_array().unwrap().len();
            (told["state"].clone(), told["health"].clone(), problems)
        };
        assert_eq!(told(&status), (json!("off"), json!("bad"), 1));
        (status.on, status.plays, status.because) = (true, true, None);
        assert_eq!(told(&status), (json!("on"), json!("ok"), 0));
        status.unsaved = Some("the disk is full".into());
        assert_eq!(told(&status), (json!("on"), json!("warn"), 1));
    }
}
