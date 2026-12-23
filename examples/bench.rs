//! Сколько процессора ест обработка: `cargo run --release --example bench`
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
        "кадр 10 мс: в среднем {avg:.0} мкс, 99% быстрее {:.0} мкс",
        times[times.len() * 99 / 100]
    );
    println!("нагрузка: {:.2}% одного ядра", avg / 10_000.0 * 100.0);
}
