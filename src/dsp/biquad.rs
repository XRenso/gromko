use super::SAMPLE_RATE;
use std::f32::consts::{FRAC_1_SQRT_2, TAU};

/// Second order filter (formulas from the RBJ Audio EQ Cookbook).
#[derive(Clone, Copy)]
pub struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    pub fn identity() -> Self {
        Self {
            b: [1.0, 0.0, 0.0],
            a: [0.0; 2],
            z: [0.0; 2],
        }
    }

    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    // Tuning changes only the coefficients. The state stays, so sliders do not click.

    pub fn set_low_pass(&mut self, freq: f32) {
        let (cos, alpha) = Self::prewarp(freq, FRAC_1_SQRT_2);
        let k = 1.0 - cos;
        self.set(
            [k / 2.0, k, k / 2.0],
            [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
        );
    }

    pub fn set_high_pass(&mut self, freq: f32) {
        let (cos, alpha) = Self::prewarp(freq, FRAC_1_SQRT_2);
        let k = 1.0 + cos;
        self.set(
            [k / 2.0, -k, k / 2.0],
            [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
        );
    }

    pub fn set_peak(&mut self, freq: f32, q: f32, gain_db: f32) {
        let (cos, alpha) = Self::prewarp(freq, q);
        let g = 10f32.powf(gain_db / 40.0);
        self.set(
            [1.0 + alpha * g, -2.0 * cos, 1.0 - alpha * g],
            [1.0 + alpha / g, -2.0 * cos, 1.0 - alpha / g],
        );
    }

    /// Raises or lowers everything below `freq`.
    pub fn set_low_shelf(&mut self, freq: f32, gain_db: f32) {
        let (cos, alpha) = Self::prewarp(freq, FRAC_1_SQRT_2);
        let a = 10f32.powf(gain_db / 40.0);
        let (up, down, beta) = (a + 1.0, a - 1.0, 2.0 * a.sqrt() * alpha);
        self.set(
            [
                a * (up - down * cos + beta),
                2.0 * a * (down - up * cos),
                a * (up - down * cos - beta),
            ],
            [
                up + down * cos + beta,
                -2.0 * (down + up * cos),
                up + down * cos - beta,
            ],
        );
    }

    fn prewarp(freq: f32, q: f32) -> (f32, f32) {
        let w = TAU * freq.clamp(10.0, SAMPLE_RATE as f32 * 0.45) / SAMPLE_RATE as f32;
        (w.cos(), w.sin() / (2.0 * q))
    }

    fn set(&mut self, b: [f32; 3], a: [f32; 3]) {
        self.b = b.map(|v| v / a[0]);
        self.a = [a[1] / a[0], a[2] / a[0]];
    }
}

/// A band with steep edges, to measure the loudness only inside it.
pub struct BandPass([Biquad; 4]);

impl BandPass {
    pub fn new(from: f32, to: f32) -> Self {
        let mut filters = [Biquad::identity(); 4];
        let (low, high) = filters.split_at_mut(2);
        low.iter_mut().for_each(|f| f.set_high_pass(from));
        high.iter_mut().for_each(|f| f.set_low_pass(to));
        Self(filters)
    }

    pub fn process(&mut self, x: f32) -> f32 {
        self.0.iter_mut().fold(x, |x, f| f.process(x))
    }
}
