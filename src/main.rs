#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gromko::{tray, ui};

/// `--start` сразу включает звук, `--tray` прячет окно. Вместе удобны для автозагрузки.
fn main() -> anyhow::Result<()> {
    let has = |flag| std::env::args().any(|a| a == flag);
    if has(tray::WINDOW_FLAG) {
        return ui::run().map_err(|e| anyhow::anyhow!("{e}"));
    }
    tray::run(has("--start"), has("--tray"))
}
