//! How much processor time the sound processing takes: `cargo run --release --example bench`
use gromko::dsp::{Chain, DspParams, FRAME};
use std::time::Instant;

fn main() {
    let mut chain = Chain::new(&DspParams::default()).unwrap();
    let mut seed = 1u32;
    let mut times: Vec<f64> = (0..3000)
        .map(|_| {
            let mut frame = std::array::from_fn::<f32, FRAME, _>(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.3
            });
            let t = Instant::now();
            chain.process(std::hint::black_box(&mut frame));
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    let avg = times.iter().sum::<f64>() / times.len() as f64;
    times.sort_by(f64::total_cmp);
    println!(
        "10 ms frame: average {avg:.0} us, 99% are faster than {:.0} us",
        times[times.len() * 99 / 100]
    );
    println!("load: {:.2}% of one core", avg / 10_000.0 * 100.0);
}
