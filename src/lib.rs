//! Gromko: шумодав и эффекты голоса для микрофона.
//!
//! Два процесса. Основной (`tray` + `app` + `engine` + `dsp`) живёт всегда и держит звук.
//! Окно (`ui`) существует, только пока открыто, и говорит с основным через `protocol`.

pub mod app;
mod autostart;
pub mod calibrate;
pub mod capture;
pub mod dsp;
pub mod engine;
mod fast_output;
mod icon;
pub mod profiles;
pub mod protocol;
pub mod settings;
pub mod tray;
pub mod ui;
pub mod update;
