//! Живая проверка без окна: `cargo run --release --example live -- "часть имени выхода" 15 clean`
//! Второй аргумент: запас в мс, третий: `clean` (без эффектов) или `mute` (тишина на выходе).
//! Четвёртый: часть имени микрофона. Пятый: часть имени наушников для «Слышать себя».
use gromko::{
    dsp::DspParams,
    engine::{Devices, Engine, EngineConfig},
};
use std::{thread::sleep, time::Duration};

fn main() -> anyhow::Result<()> {
    let devices = Devices::scan()?;
    println!("микрофоны:");
    devices.inputs.iter().for_each(|d| println!("  {}", d.name));
    println!("выходы:");
    devices
        .outputs
        .iter()
        .for_each(|d| println!("  {}", d.name));

    let input = match std::env::args().nth(4) {
        Some(name) => devices.inputs.iter().find(|d| d.name.contains(&name)),
        None => devices.auto_input(),
    }
    .ok_or_else(|| anyhow::anyhow!("нет микрофона"))?;
    let output = match std::env::args().nth(1) {
        Some(name) => devices.outputs.iter().find(|d| d.name.contains(&name)),
        None => devices.auto_output(),
    };
    let buffer_ms = std::env::args().nth(2).map_or(Ok(15.0), |s| s.parse())?;
    let mut dsp = DspParams::default();
    match std::env::args().nth(3).as_deref() {
        Some("mute") => {
            dsp.effects_on = true;
            dsp.effects.voice.volume_db = -200.0;
        }
        Some("clean") => {}
        _ => {
            dsp.effects_on = true;
            dsp.effects.headset.enabled = true;
        }
    }
    println!("{} → {}", input.name, output.map_or("никуда", |d| &d.name));
    let mut engine = Engine::start(&EngineConfig {
        input: input.id.clone(),
        output: output.map(|d| d.id.clone()),
        buffer_ms,
        dsp,
    })?;
    if let Some(name) = std::env::args().nth(5) {
        let monitor = devices.outputs.iter().find(|d| d.name.contains(&name));
        let monitor = monitor.ok_or_else(|| anyhow::anyhow!("нет наушников"))?;
        // Включить, выключить и включить снова: очереди не должны теряться.
        for device in [Some(monitor.id.as_str()), None, Some(monitor.id.as_str())] {
            engine.set_monitor(device, buffer_ms)?;
            sleep(Duration::from_millis(500));
        }
        println!("слышать себя: {}", monitor.name);
    }
    for _ in 0..5 {
        sleep(Duration::from_secs(3));
        let s = engine.stats();
        println!(
            "вход {:.4} выход {:.4} | {:.2}% ядра | задержка {:.0?} {:.1?} мс | сбоев {} | {:?}",
            s.peak_in,
            s.peak_out,
            s.load * 100.0,
            s.latency_ms,
            s.latency_parts,
            s.glitches,
            engine.failure().or(engine.monitor_failure())
        );
    }
    Ok(())
}
