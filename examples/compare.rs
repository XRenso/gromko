//! Compares the denoisers on speech with key clicks: `cargo run --release --example compare -- speech.wav`
//! The speech: mono, 48 kHz, 16 bit. Saves the results nearby, so that you can listen.
use gromko::dsp::{Chain, DenoiseModel, DspParams, FRAME, Frame};
use std::{f32::consts::TAU, path::Path, time::Instant};

const RATE: f32 = 48_000.0;

fn main() -> anyhow::Result<()> {
    let path = std::env::args()
        .nth(1)
        .expect("give a path to a wav with speech");
    let mut speech: Vec<f32> = hound::WavReader::open(&path)?
        .samples::<i16>()
        .map(|s| s.map(|s| s as f32 / 32768.0))
        .collect::<Result<_, _>>()?;
    speech.resize(speech.len() / FRAME * FRAME, 0.0);
    let peak = speech.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    speech.iter_mut().for_each(|x| *x *= 0.4 / peak);
    let clicks = keyboard(speech.len());
    let noisy: Vec<f32> = speech.iter().zip(&clicks).map(|(a, b)| a + b).collect();
    let dir = Path::new(&path).parent().unwrap();
    save(&dir.join("noisy.wav"), &noisy)?;

    for model in [DenoiseModel::Light, DenoiseModel::Strong] {
        let mut p = DspParams::default();
        p.level.enabled = false; // or a comparison with the original speech makes no sense
        p.denoise.model = model;
        let started = Instant::now();
        let mut chain = Chain::new(&p)?;
        let load = started.elapsed();
        let delay = chain.delay();
        let mut times = vec![];
        let mut run = |x: &[f32]| -> Vec<f32> {
            x.as_chunks::<FRAME>()
                .0
                .iter()
                .flat_map(|c| {
                    let mut f: Frame = *c;
                    let t = Instant::now();
                    chain.process(&mut f);
                    times.push(t.elapsed().as_secs_f32() * 1e6);
                    f
                })
                .skip(delay)
                .collect()
        };
        let out = run(&noisy);
        times.sort_by(f32::total_cmp);
        let avg = times.iter().sum::<f32>() / times.len() as f32;

        // 20 ms windows with a click: separately where somebody speaks and where it is quiet.
        let (mut voice, mut pause) = ([0.0f64; 3], [0.0f64; 3]);
        for i in (4800..out.len() - 960).step_by(960) {
            let e =
                |f: &dyn Fn(usize) -> f32| (i..i + 960).map(|j| (f(j) as f64).powi(2)).sum::<f64>();
            let (s, c) = (e(&|j| speech[j]), e(&|j| clicks[j]));
            if c < 960.0 * 1e-6 {
                continue;
            }
            let acc = if s > 960.0 * 1e-4 {
                &mut voice
            } else {
                &mut pause
            };
            acc[0] += s;
            acc[1] += c;
            acc[2] += e(&|j| out[j] - speech[j]);
        }
        let db = |a: f64, b: f64| 10.0 * (a / b.max(1e-12)).log10();
        println!(
            "{model:?}: clicks in pauses {:+.1} dB | in speech: clarity {:.1} → {:.1} dB | {avg:.0} us per frame (99%: {:.0}, max {:.0}) | latency {} ms | loading {load:.0?}",
            db(pause[2], pause[1]),
            db(voice[0], voice[1]),
            db(voice[0], voice[2]),
            times[times.len() * 99 / 100],
            times[times.len() - 1],
            delay * 1000 / 48_000
        );
        save(&dir.join(format!("{model:?}.wav")), &out)?;
    }
    Ok(())
}

/// A key press and release: short ringing clicks and a dull knock on the desk.
fn keyboard(len: usize) -> Vec<f32> {
    let mut out = vec![0.0; len];
    let mut seed = 7u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32
    };
    let mut at = 0.1;
    while ((at + 0.3) * RATE) as usize + 1 < len {
        for (offset, amp) in [(0.0, 0.25), (0.05 + 0.05 * rnd(), 0.12)] {
            let start = ((at + offset) * RATE) as usize;
            let (f1, f2) = (1800.0 + 1500.0 * rnd(), 4000.0 + 3000.0 * rnd());
            let amp = amp * (0.6 + 0.6 * rnd());
            for i in 0..2400 {
                let t = i as f32 / RATE;
                let ring = 0.35 * (TAU * f1 * t).sin() + 0.25 * (TAU * f2 * t).sin();
                let hiss = (rnd() * 2.0 - 1.0) * (-t / 0.002).exp();
                let thump = 0.4 * (TAU * 140.0 * t).sin() * (-t / 0.012).exp();
                out[start + i] += amp * (ring * (-t / 0.004).exp() + hiss + thump);
            }
        }
        at += 0.12 + 0.2 * rnd();
    }
    out
}

fn save(path: &Path, x: &[f32]) -> anyhow::Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    for s in x {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16)?;
    }
    Ok(w.finalize()?)
}
