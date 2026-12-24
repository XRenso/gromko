//! The Gromko slime. Its look says what happens with the sound.
//! `build.rs` uses this file too, to draw the program icon.

const BODY: [f32; 3] = [76.0, 199.0, 100.0];
const DIM: [f32; 3] = [82.0, 150.0, 100.0];
const ASLEEP: [f32; 3] = [122.0, 122.0, 132.0];
const SICK: [f32; 3] = [214.0, 92.0, 80.0];
const FACE: [f32; 3] = [21.0, 48.0, 29.0];

/// A rounded rectangle on a 64×64 field: x, y, width, height, radius.
pub type Shape = [f32; 5];
pub const SLIME: Shape = [4.0, 7.0, 56.0, 51.0, 13.0];
pub const EYES_AND_MOUTH: [Shape; 3] = [
    [15.0, 20.0, 11.0, 11.0, 3.0],
    [38.0, 20.0, 11.0, 11.0, 3.0],
    [21.0, 38.0, 22.0, 12.0, 4.0],
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Look {
    /// People can hear the person.
    Awake,
    /// The program is on, but nothing comes from the microphone: a cross instead of the mouth.
    Silent,
    /// The person turned the sound off.
    Asleep,
    /// The sound must work, but it does not.
    Sick,
}

/// The cross: its middle, how far the lines go to each side, and half of their width.
pub const CROSS: [f32; 4] = [32.0, 44.0, 6.0, 1.8];

fn on_cross(x: f32, y: f32) -> bool {
    let [cx, cy, reach, half] = CROSS;
    let (dx, dy) = (x - cx, y - cy);
    [1.0, -1.0].into_iter().any(|side| {
        // The nearest point of the line that goes through (1, side).
        let along = ((dx + dy * side) / 2.0).clamp(-reach, reach);
        (dx - along).hypot(dy - along * side) <= half
    })
}

fn inside([left, top, w, h, r]: Shape, x: f32, y: f32) -> bool {
    let dx = (x - left - w / 2.0).abs() - (w / 2.0 - r);
    let dy = (y - top - h / 2.0).abs() - (h / 2.0 - r);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) <= r
}

/// A square RGBA image, rows from top to bottom.
pub fn draw(size: u32, look: Look) -> Vec<u8> {
    /// Points per pixel side: this makes the edges smooth.
    const FINE: u32 = 8;
    let body = match look {
        Look::Awake => BODY,
        Look::Silent => DIM,
        Look::Asleep => ASLEEP,
        Look::Sick => SICK,
    };
    let [eye1, eye2, mouth] = EYES_AND_MOUTH;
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
            let lips = match look {
                Look::Silent => on_cross(x, y),
                _ => inside(mouth, x, y),
            };
            let face = lips || inside(eye1, x, y) || inside(eye2, x, y);
            let paint = if face { FACE } else { body };
            color.iter_mut().zip(paint).for_each(|(c, p)| *c += p);
            hits += 1.0;
        }
        rgba.extend(color.map(|c| (c / hits.max(1.0)).round() as u8));
        rgba.push((hits * 255.0 / (FINE * FINE) as f32).round() as u8);
    }
    rgba
}
