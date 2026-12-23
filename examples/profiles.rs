//! Runs a voice recording through all standard profiles and saves the results:
//! `cargo run --release --example profiles -- before.wav folder`
use gromko::{
    dsp::{Chain, DspParams, FRAME, Frame},
    profiles::standard,
};
use std::{path::Path, time::Instant};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, dir] = &args[..] else {
        anyhow::bail!("give a 48 kHz recording and a folder");
    };
    let mut wav = hound::WavReader::open(input)?;
    let spec = wav.spec();
    anyhow::ensure!(
        spec.sample_rate == 48_000 && spec.channels == 1,
        "need 48 kHz mono"
    );
    let voice: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => wav.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => wav
            .samples::<i32>()
            .map(|s| s.map(|s| s as f32 / 2f32.powi(i32::from(spec.bits_per_sample) - 1)))
            .collect::<Result<_, _>>()?,
    };
    std::fs::create_dir_all(dir)?;
    let mut all = vec![("No effects".to_owned(), DspParams::default())];
    all.extend(standard().into_iter().map(|p| {
        let params = DspParams {
            effects_on: true,
            effects: p.effects,
            ..Default::default()
        };
        (p.name, params)
    }));
    for (name, params) in all {
        let mut chain = Chain::new(&params)?;
        let started = Instant::now();
        let out: Vec<f32> = voice
            .as_chunks::<FRAME>()
            .0
            .iter()
            .flat_map(|c| {
                let mut f: Frame = *c;
                chain.process(&mut f);
                f
            })
            .collect();
        let load = started.elapsed().as_secs_f32() / (out.len() as f32 / 48_000.0) * 100.0;
        // Speech loudness: the average over the loudest quarter of frames.
        let mut frames: Vec<f32> = out
            .as_chunks::<FRAME>()
            .0
            .iter()
            .map(|f| f.iter().map(|x| x * x).sum::<f32>() / FRAME as f32)
            .collect();
        frames.sort_by(|a, b| b.total_cmp(a));
        let loud = &frames[..(frames.len() / 4).max(1)];
        let level = 10.0
            * (loud.iter().sum::<f32>() / loud.len() as f32)
                .max(1e-10)
                .log10();
        let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        println!("{name}: speech {level:.1} dB, peak {peak:.2}, {load:.1}% of a core");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(Path::new(dir).join(format!("{name}.wav")), spec)?;
        for s in out {
            w.write_sample((s * 32767.0) as i16)?;
        }
        w.finalize()?;
    }
    Ok(())
}
