//! How the window talks to the main process: one JSON line each through stdin and stdout of the window.
//! Every `Request` gets a `Snapshot`. A `Snapshot` also comes by itself after a click in the tray.

use crate::{
    engine::{DeviceInfo, Stats},
    settings::Settings,
    update::Updates,
};
/// What calibration is doing now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Calibration {
    /// The person reads the phrase. How much speech there is so far, 0..1.
    Speak(f32),
    /// Done: what changed, in simple words.
    Done(Vec<String>),
    Failed(String),
}

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{self, BufRead, Write};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Request {
    Poll,
    /// `seq` returns in the snapshot: this tells the window that its edit is applied.
    Settings {
        seq: u64,
        settings: Box<Settings>,
    },
    ToggleSound,
    RescanDevices,
    /// Whether to start with the computer.
    Autostart(bool),
    /// Hear yourself in the headphones.
    Monitor(bool),
    /// Start calibration or clear it (together with the result).
    Calibrate(bool),
    /// Get the version list from GitHub.
    CheckUpdates,
    /// Install this version and restart.
    Install(String),
}

/// Everything the window needs to draw itself.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub seq: u64,
    /// Ask the window to come to the front.
    pub focus: bool,
    pub settings: Settings,
    pub inputs: Vec<DeviceInfo>,
    pub outputs: Vec<DeviceInfo>,
    pub auto_input: Option<String>,
    pub auto_output: Option<String>,
    /// The program makes its own microphone, no cable needed.
    pub own_mic: bool,
    pub auto_monitor: Option<String>,
    /// Windows plays everything into the cable instead of the headphones.
    #[serde(default)]
    pub cable_is_default: bool,
    /// The user turned the sound on. `stats` may still be missing if the sound stopped.
    pub sound_on: bool,
    pub autostart: bool,
    pub stats: Option<Stats>,
    pub monitor: bool,
    pub calibration: Option<Calibration>,
    pub updates: Updates,
    pub error: Option<String>,
}

pub fn send<T: Serialize>(to: &mut impl Write, message: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    to.write_all(&line)?;
    to.flush()
}

/// Reads messages until the other side closes or `handle` returns `false`.
pub fn receive<T: DeserializeOwned>(from: impl BufRead, mut handle: impl FnMut(T) -> bool) {
    for line in from.lines().map_while(Result::ok) {
        if let Ok(message) = serde_json::from_str(&line)
            && !handle(message)
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_pipe() {
        let mut pipe = Vec::new();
        let error = Some("two\nlines".to_owned());
        send(
            &mut pipe,
            &Snapshot {
                seq: 7,
                error: error.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        pipe.extend(b"garbage\n");
        send(
            &mut pipe,
            &Snapshot {
                seq: 8,
                ..Default::default()
            },
        )
        .unwrap();

        let mut got = vec![];
        receive(&pipe[..], |s: Snapshot| {
            got.push(s);
            true
        });
        assert_eq!(got.iter().map(|s| s.seq).collect::<Vec<_>>(), [7, 8]);
        assert_eq!(got[0].error, error);
        assert_eq!(got[0].settings, Settings::default());
    }
}
