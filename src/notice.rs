//! A small dark plate in the corner of the screen: nobody hears the person.
//!
//! It is a bare Windows window, because our own window is a separate heavy process. Clicks go
//! through the plate, and it never takes the focus from a game.

use crate::icon::{self, Look};
use anyhow::{Result, ensure};
use std::{
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT, SIZE},
        Graphics::Gdi::{
            AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER,
            BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, CreateFontW, DIB_RGB_COLORS,
            DeleteDC, DeleteObject, GdiFlush, GetMonitorInfoW, GetTextExtentPoint32W, HBITMAP, HDC,
            HFONT, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow, SelectObject,
            SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow,
                RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, ULW_ALPHA, UpdateLayeredWindow,
                WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    w,
};

/// Long enough to notice and read. The red slime in the tray stays.
const TIME: Duration = Duration::from_secs(6);

// Sizes for a 100% screen scale.
const HEIGHT: f32 = 34.0;
const RADIUS: f32 = 10.0;
const SLIME: f32 = 18.0;
const FONT: f32 = 13.0;
/// The space left of the slime, between the slime and the text, and right of the text.
const SPACE: [f32; 3] = [10.0, 9.0, 14.0];
const FROM_EDGE: f32 = 16.0;

const BACK: [f32; 3] = [24.0, 25.0, 29.0];
const TEXT: [f32; 3] = [232.0, 233.0, 237.0];
const OPACITY: f32 = 0.92;

/// The plate is on the screen until this is dropped.
pub struct Notice {
    window: HWND,
    until: Instant,
}

impl Notice {
    /// Shows the plate on the screen where the person works now.
    pub fn show(text: &str) -> Result<Self> {
        // Without this Windows stretches the plate, and the text is blurry.
        let _sharp = Sharp::new();
        let (corner, scale) = screen()?;
        let plate = Plate::draw(text, scale)?;
        let class = w!("gromko-notice");
        unsafe {
            // The second time this fails, because the class is already there. That is fine.
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                lpszClassName: class,
                ..std::mem::zeroed()
            });
            let window = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                class,
                w!("Gromko"),
                WS_POPUP,
                corner.x,
                corner.y,
                plate.size.cx,
                plate.size.cy,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            ensure!(!window.is_null(), std::io::Error::last_os_error());
            let notice = Self {
                window,
                until: Instant::now() + TIME,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let done = UpdateLayeredWindow(
                window,
                null_mut(),
                &corner,
                &plate.size,
                plate.dc,
                &POINT { x: 0, y: 0 },
                0,
                &blend,
                ULW_ALPHA,
            );
            ensure!(done != 0, std::io::Error::last_os_error());
            ShowWindow(window, SW_SHOWNOACTIVATE);
            Ok(notice)
        }
    }

    pub fn is_over(&self) -> bool {
        Instant::now() >= self.until
    }
}

impl Drop for Notice {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.window) };
    }
}

/// While this lives, the thread works in real pixels of every screen.
struct Sharp(DPI_AWARENESS_CONTEXT);

impl Sharp {
    fn new() -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for Sharp {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

/// Where to put the plate, and the scale of that screen.
fn screen() -> Result<(POINT, f32)> {
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        ensure!(GetMonitorInfoW(monitor, &mut info) != 0, "no screen");
        let (mut dpi, mut same) = (96, 96);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
        let scale = dpi as f32 / 96.0;
        let edge = (FROM_EDGE * scale) as i32;
        let corner = POINT {
            x: info.rcMonitor.left + edge,
            y: info.rcMonitor.top + edge,
        };
        Ok((corner, scale))
    }
}

/// The picture of the plate in the memory of Windows.
struct Plate {
    dc: HDC,
    font: HFONT,
    bitmap: HBITMAP,
    size: SIZE,
    /// Blue, green, red, opacity. The colours are already multiplied by the opacity.
    #[cfg(test)]
    pixels: Vec<[u8; 4]>,
}

impl Plate {
    fn draw(text: &str, scale: f32) -> Result<Self> {
        let text: Vec<u16> = text.encode_utf16().collect();
        let px = |size: f32| (size * scale).round() as i32;
        let [left, gap, right] = SPACE;
        let text_x = px(left + SLIME + gap);
        unsafe {
            let mut plate = Self {
                dc: CreateCompatibleDC(null_mut()),
                font: CreateFontW(
                    -px(FONT),
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    1, // any character set
                    0,
                    0,
                    ANTIALIASED_QUALITY as u32,
                    0,
                    w!("Segoe UI"),
                ),
                bitmap: null_mut(),
                size: SIZE { cx: 0, cy: 0 },
                #[cfg(test)]
                pixels: vec![],
            };
            ensure!(!plate.dc.is_null() && !plate.font.is_null(), "no font");
            SelectObject(plate.dc, plate.font);
            let mut words = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(plate.dc, text.as_ptr(), text.len() as i32, &mut words);
            plate.size = SIZE {
                cx: text_x + words.cx + px(right),
                cy: px(HEIGHT),
            };

            let (w, h) = (plate.size.cx, plate.size.cy);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // rows from top to bottom
                biPlanes: 1,
                biBitCount: 32,
                ..info.bmiHeader
            };
            let mut bits = null_mut();
            plate.bitmap =
                CreateDIBSection(plate.dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            ensure!(!plate.bitmap.is_null() && !bits.is_null(), "no picture");
            SelectObject(plate.dc, plate.bitmap);

            // Windows cannot draw text on a transparent picture. So the text goes white on black
            // first, and its brightness says how much of the text colour a pixel gets.
            SetBkMode(plate.dc, TRANSPARENT as i32);
            SetTextColor(plate.dc, 0x00FF_FFFF);
            let text_y = (h - words.cy) / 2;
            TextOutW(plate.dc, text_x, text_y, text.as_ptr(), text.len() as i32);
            GdiFlush();

            let pixels = std::slice::from_raw_parts_mut(bits.cast::<[u8; 4]>(), (w * h) as usize);
            paint(pixels, w, h, scale);
            #[cfg(test)]
            plate.pixels.extend_from_slice(pixels);
            Ok(plate)
        }
    }
}

impl Drop for Plate {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
            DeleteObject(self.font);
        }
    }
}

/// Puts the plate and the slime under the text that is already there.
fn paint(pixels: &mut [[u8; 4]], w: i32, h: i32, scale: f32) {
    let side = (SLIME * scale).round() as i32;
    let slime = icon::draw(side as u32, Look::Sick);
    let (slime_x, slime_y) = ((SPACE[0] * scale).round() as i32, (h - side) / 2);
    let radius = RADIUS * scale;
    let mix = |a: [f32; 3], b: [f32; 3], part: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * part);
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = (i as i32 % w, i as i32 / w);
        let word = f32::from(pixel[1]) / 255.0;
        let mut color = mix(BACK, TEXT, word);
        let mut solid = OPACITY.max(word);
        let (sx, sy) = (x - slime_x, y - slime_y);
        if (0..side).contains(&sx) && (0..side).contains(&sy) {
            let at = ((sy * side + sx) * 4) as usize;
            let part = f32::from(slime[at + 3]) / 255.0;
            color = mix(color, [0, 1, 2].map(|c| f32::from(slime[at + c])), part);
            solid = solid.max(part);
        }
        // How far the pixel is outside of the round corner.
        let past = |at: i32, size: i32| {
            let middle = size as f32 / 2.0;
            ((at as f32 + 0.5 - middle).abs() - (middle - radius)).max(0.0)
        };
        let edge = past(x, w).hypot(past(y, h)) - radius;
        let opacity = solid * (0.5 - edge).clamp(0.0, 1.0);
        let [r, g, b] = color.map(|c| (c * opacity).round() as u8);
        *pixel = [b, g, r, (opacity * 255.0).round() as u8];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plate_has_round_corners_a_slime_and_text() {
        for scale in [1.0, 1.25, 2.0] {
            let plate = Plate::draw("Тебя не слышно", scale).unwrap();
            let (w, h) = (plate.size.cx, plate.size.cy);
            let at = |x: i32, y: i32| plate.pixels[(y * w + x) as usize];
            assert_eq!(h, (HEIGHT * scale).round() as i32);
            for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                assert_eq!(at(x, y)[3], 0, "corner {x} {y}");
            }
            let [b, _, r, _] = at(((SPACE[0] + SLIME / 2.0) * scale) as i32, h / 2);
            assert!(r > 150 && b < 120, "the slime is red: {r} {b}");
            assert!(plate.pixels.iter().any(|p| p[1] > 200), "no text");
            let solid = |p: &[u8; 4]| p[..3].iter().all(|c| *c <= p[3]);
            assert!(plate.pixels.iter().all(solid), "colour above the opacity");
            let longer = Plate::draw("Тебя совсем не слышно", scale).unwrap();
            assert!(longer.size.cx > w, "the plate fits the text");
        }
    }

    /// Shows a real plate: `cargo test notice_on_screen -- --ignored`.
    #[test]
    #[ignore]
    fn notice_on_screen() {
        let notice = Notice::show("Тебя не слышно").unwrap();
        std::thread::sleep(Duration::from_secs(4));
        let focus = unsafe { GetForegroundWindow() };
        assert_ne!(focus, notice.window, "took the focus");
    }
}
