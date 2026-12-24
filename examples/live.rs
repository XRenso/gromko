//! A live check without the window: `cargo run --release --example live -- "part of output name" 15 clean`
//! Second argument: reserve in ms. Third: `clean` (no effects) or `mute` (silent output).
//! Fourth: part of the microphone name. Fifth: part of the headphones name for "Hear myself".
use gromko::{
    dsp::DspParams,
    engine::{Devices, Engine, EngineConfig},
};
use std::{thread::sleep, time::Duration};

fn main() -> anyhow::Result<()> {
    let devices = Devices::scan()?;
    println!("microphones:");
    devices.inputs.iter().for_each(|d| println!("  {}", d.name));
    println!("outputs:");
    devices
        .outputs
        .iter()
        .for_each(|d| println!("  {}", d.name));

    let input = match std::env::args().nth(4) {
        Some(name) => devices.inputs.iter().find(|d| d.name.contains(&name)),
        None => devices.auto_input(),
    }
    .ok_or_else(|| anyhow::anyhow!("no microphone"))?;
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
    println!("{} → {}", input.name, output.map_or("nowhere", |d| &d.name));
    let mut engine = Engine::start(&EngineConfig {
        input: input.id.clone(),
        output: output.map(|d| d.id.clone()),
        buffer_ms,
        dsp,
    })?;
    if let Some(name) = std::env::args().nth(5) {
        let monitor = devices.outputs.iter().find(|d| d.name.contains(&name));
        let monitor = monitor.ok_or_else(|| anyhow::anyhow!("no headphones"))?;
        // Turn on, off and on again: no queue may get lost.
        for device in [Some(monitor.id.as_str()), None, Some(monitor.id.as_str())] {
            engine.set_monitor(device, buffer_ms)?;
            sleep(Duration::from_millis(500));
        }
        println!("hear myself: {}", monitor.name);
    }
    for _ in 0..5 {
        sleep(Duration::from_secs(3));
        let s = engine.stats();
        println!(
            "in {:.4} out {:.4} | {:.2}% of a core | latency {:.0?} {:.1?} ms | glitches {} | silent {} | {:?}",
            s.peak_in,
            s.peak_out,
            s.load * 100.0,
            s.latency_ms,
            s.latency_parts,
            s.glitches,
            s.mic_silent,
            engine.failure().or(engine.monitor_failure())
        );
    }
    Ok(())
}
