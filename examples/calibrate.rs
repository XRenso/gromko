//! What calibration decides about a recording: `cargo run --release --example calibrate -- voice.wav`
//! The recording: 48 kHz, 16 bit, mono, straight from the microphone.
use gromko::{
    calibrate::tune,
    dsp::{Chain, DspParams, FRAME},
};

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).expect("give a recording");
    let raw: Vec<f32> = hound::WavReader::open(path)?
        .samples::<i16>()
        .map(|s| s.map(|s| f32::from(s) / 32768.0))
        .collect::<Result<_, _>>()?;
    let mut chain = Chain::new(&DspParams::default())?;
    let mut pairs = vec![];
    for frame in raw.as_chunks::<FRAME>().0 {
        let mut out = *frame;
        chain.process(&mut out);
        pairs.extend(frame.iter().zip(chain.clean()).map(|(&a, &b)| [a, b]));
    }
    let tuned = tune(&pairs)?;
    println!("{:#?}\n{:#?}", tuned.voice, tuned.notes);
    Ok(())
}
