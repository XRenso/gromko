#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gromko::{tray, ui, update};

/// `--start` turns the sound on at once, `--tray` hides the window. Autostart uses both.
fn main() -> anyhow::Result<()> {
    let has = |flag| std::env::args().any(|a| a == flag);
    if has(tray::WINDOW_FLAG) {
        return ui::run().map_err(|e| anyhow::anyhow!("{e}"));
    }
    let mut args = std::env::args().skip_while(|a| a != update::AFTER_FLAG);
    if let Some(pid) = args.nth(1).and_then(|pid| pid.parse().ok()) {
        update::wait_for(pid);
    }
    tray::run(has("--start"), has("--tray"))
}
