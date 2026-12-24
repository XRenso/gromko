//! Gromko: a denoiser and voice effects for the microphone.
//!
//! Two processes. The main one (`tray` + `app` + `engine` + `dsp`) always runs and holds the sound.
//! The window (`ui`) exists only while it is open and talks to the main process through `protocol`.

pub mod app;
mod autostart;
mod cable;
pub mod calibrate;
pub mod capture;
pub mod dsp;
pub mod engine;
mod fast_output;
mod icon;
pub mod lang;
pub mod log;
mod net;
mod notice;
pub mod profiles;
pub mod protocol;
pub mod settings;
pub mod tray;
pub mod ui;
pub mod update;
