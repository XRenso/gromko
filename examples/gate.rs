//! Проверка ворот: что остаётся от шума в паузах и не режутся ли начала слов.
//! `cargo run --example gate -- голос.wav [слова.wav]`, всё 48 кГц, 16 бит, моно.
//! Первые 2 секунды голоса подстраивают громкость. Слова: через паузы около секунды.
use gromko::dsp::{BandPass, Chain, DspParams, FRAME, Frame};
use std::f32::consts::{PI, TAU};

const RATE: usize = 48_000;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let voice = load(&args.next().expect("нужна запись голоса"))?;
    let voice = &voice[..2 * RATE];

    for (name, noise) in [
        ("щелчок пальцами", snap as fn(f32, f32) -> f32),
        ("клавиша", key),
        ("дыхание", breath),
    ] {
        for amp in [0.03, 0.1, 0.4] {
            let mut air = BandPass::new(400.0, 7000.0);
            let mut rnd = random();
            // Глухой фон, как от вентилятора.
            let mut fan = 0.0;
            let noise = (0..6 * RATE).map(|i| {
                let t = (i % RATE) as f32 / RATE as f32;
                let hiss = air.process(rnd());
                fan += (rnd() - fan) * 0.1;
                amp * noise(t, hiss) + 0.002 * fan
            });
            let sound: Vec<f32> = voice.iter().copied().chain(noise).collect();
            let loudest = |gate| {
                let frames = run(&sound, gate)?;
                anyhow::Ok(frames.into_iter().skip(250).fold(-100.0, f32::max))
            };
            let (without, with) = (loudest(false)?, loudest(true)?);
            println!("{name} {amp}: самое громкое {without:.0} → {with:.0} дБ");
        }
    }

    if let Some(path) = args.next() {
        let words = load(&path)?;
        let sound: Vec<f32> = voice.iter().chain(&words).copied().collect();
        let (without, with) = (run(&sound, false)?, run(&sound, true)?);
        let (mut heard, mut lost) = (0, 0);
        for (a, b) in without.iter().zip(&with).skip(210) {
            if *a > -40.0 {
                heard += 1;
                lost += usize::from(*b < a - 6.0);
            }
        }
        println!("срезано {} мс речи из {}", lost * 10, heard * 10);
    }
    Ok(())
}

/// Громкость каждого кадра на выходе, дБ.
fn run(sound: &[f32], gate: bool) -> anyhow::Result<Vec<f32>> {
    let mut params = DspParams::default();
    params.denoise.gate = gate;
    let mut chain = Chain::new(&params)?;
    let frames = sound.as_chunks::<FRAME>().0.iter();
    Ok(frames
        .map(|f| {
            let mut f: Frame = *f;
            chain.process(&mut f);
            let power = f.iter().map(|x| x * x).sum::<f32>() / FRAME as f32;
            10.0 * power.max(1e-10).log10()
        })
        .collect())
}

fn snap(t: f32, hiss: f32) -> f32 {
    0.6 * (TAU * 2200.0 * t).sin() * (-t / 0.006).exp()
        + hiss * ((-t / 0.004).exp() + 0.1 * (-t / 0.05).exp())
}

fn key(t: f32, hiss: f32) -> f32 {
    0.5 * (TAU * 3100.0 * t).sin() * (-t / 0.004).exp()
        + 0.4 * (TAU * 140.0 * t).sin() * (-t / 0.012).exp()
        + 0.5 * hiss * (-t / 0.002).exp()
}

fn breath(t: f32, hiss: f32) -> f32 {
    0.4 * hiss * (PI * (t / 0.5).min(1.0)).sin().powi(2)
}

fn random() -> impl FnMut() -> f32 {
    let mut seed = 7u32;
    move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

fn load(path: &str) -> anyhow::Result<Vec<f32>> {
    let samples = hound::WavReader::open(path)?.into_samples::<i16>();
    Ok(samples
        .map(|s| s.map(|s| f32::from(s) / 32768.0))
        .collect::<Result<_, _>>()?)
}
