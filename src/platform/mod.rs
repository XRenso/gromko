//! Everything that depends on the system. Windows and Linux offer the same functions, and the rest
//! of the program does not know where it runs.

#[cfg_attr(windows, path = "windows/mod.rs")]
#[cfg_attr(target_os = "linux", path = "linux/mod.rs")]
mod system;

pub use system::*;
