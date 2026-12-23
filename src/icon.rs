//! Слизень Gromko: зелёный, когда звук идёт, серый, когда выключен.
//! Этот же файл подключает `build.rs`, чтобы нарисовать значок программы.

const BODY: [f32; 3] = [76.0, 199.0, 100.0];
const ASLEEP: [f32; 3] = [122.0, 122.0, 132.0];
const FACE: [f32; 3] = [21.0, 48.0, 29.0];

/// Скруглённый прямоугольник на поле 64×64: x, y, ширина, высота, радиус.
pub type Shape = [f32; 5];
pub const SLIME: Shape = [4.0, 7.0, 56.0, 51.0, 13.0];
pub const EYES_AND_MOUTH: [Shape; 3] = [
    [15.0, 20.0, 11.0, 11.0, 3.0],
    [38.0, 20.0, 11.0, 11.0, 3.0],
    [21.0, 38.0, 22.0, 12.0, 4.0],
];

fn inside([left, top, w, h, r]: Shape, x: f32, y: f32) -> bool {
    let dx = (x - left - w / 2.0).abs() - (w / 2.0 - r);
    let dy = (y - top - h / 2.0).abs() - (h / 2.0 - r);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) <= r
}

/// Квадратная картинка RGBA, строки сверху вниз.
pub fn draw(size: u32, active: bool) -> Vec<u8> {
    /// Точек на сторону пикселя: края выходят гладкими.
    const FINE: u32 = 8;
    let body = if active { BODY } else { ASLEEP };
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for i in 0..size * size {
        let (mut color, mut hits) = ([0.0f32; 3], 0.0f32);
        for j in 0..FINE * FINE {
            let at = |pixel: u32, part: u32| {
                (pixel as f32 + (part as f32 + 0.5) / FINE as f32) * 64.0 / size as f32
            };
            let (x, y) = (at(i % size, j % FINE), at(i / size, j / FINE));
            if !inside(SLIME, x, y) {
                continue;
            }
            let face = EYES_AND_MOUTH.iter().any(|s| inside(*s, x, y));
            let paint = if face { FACE } else { body };
            color.iter_mut().zip(paint).for_each(|(c, p)| *c += p);
            hits += 1.0;
        }
        rgba.extend(color.map(|c| (c / hits.max(1.0)).round() as u8));
        rgba.push((hits * 255.0 / (FINE * FINE) as f32).round() as u8);
    }
    rgba
}
