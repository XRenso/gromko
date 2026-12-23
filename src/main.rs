#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gromko::{log, tray, ui, update};

/// `--start` turns the sound on at once, `--tray` hides the window. Autostart uses both.
fn main() -> anyhow::Result<()> {
    let window = std::env::args().any(|a| a == tray::WINDOW_FLAG);
    let name = if window { "window" } else { "main process" };
    log::catch_crashes(name);
    run(window).inspect_err(|e| log::write(&format!("The {name} stopped: {e:#}")))
}

fn run(window: bool) -> anyhow::Result<()> {
    let has = |flag| std::env::args().any(|a| a == flag);
    if window {
        return ui::run().map_err(|e| anyhow::anyhow!("{e}"));
    }
    let mut args = std::env::args().skip_while(|a| a != update::AFTER_FLAG);
    if let Some(pid) = args.nth(1).and_then(|pid| pid.parse().ok()) {
        update::wait_for(pid);
    }
    tray::run(has("--start"), has("--tray"))
}
