//! The protection banner: a few numbers drawn on Brim's own background, the orange gradient of the
//! dashboard with four-point stars and the Brim mascot (`assets/banner/protection-mascot.png`, the
//! "on guard" pose). The text is near-black and sits on the lighter left part, so it reads on the
//! whole banner. Plain ASCII only (the font has no more).
use crate::captcha::{blend, FONT};
use ab_glyph::{Font, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};

static MASCOT: &[u8] = include_bytes!("../../../assets/banner/protection-mascot.png");

const INK: [u8; 3] = [20, 20, 24];
const SIZE: (u32, u32) = (1024, 576);
/// Text stays left of this x, where the background is light enough for near-black text.
const TEXT_W: f32 = 600.0;

/// The background at a point: the dashboard's orange gradient, 135 degrees.
fn bg(x: f32, y: f32) -> [u8; 3] {
    let t = ((x + y) / (SIZE.0 + SIZE.1) as f32).clamp(0.0, 1.0);
    let (a, b, c) = ([0xff, 0xc2, 0x7a], [0xf5, 0x82, 0x20], [0xd4, 0x58, 0x1a]);
    let (from, to, k) = if t < 0.55 {
        (a, b, t / 0.55)
    } else {
        (b, c, (t - 0.55) / 0.45)
    };
    let m = |i: usize| (from[i] as f32 + (to[i] as f32 - from[i] as f32) * k).round() as u8;
    [m(0), m(1), m(2)]
}

/// Four-point stars: centre x, centre y, radius. Away from the text.
const STARS: [(f32, f32, f32); 6] = [
    (700.0, 70.0, 34.0),
    (930.0, 130.0, 22.0),
    (640.0, 250.0, 20.0),
    (985.0, 235.0, 26.0),
    (760.0, 190.0, 16.0),
    (590.0, 60.0, 14.0),
];

/// Draws one four-point star (a filled astroid) with soft edges.
fn star(img: &mut RgbaImage, (cx, cy, r): (f32, f32, f32)) {
    let inside =
        |x: f32, y: f32| (x.abs() / r).powf(2.0 / 3.0) + (y.abs() / r).powf(2.0 / 3.0) <= 1.0;
    for py in (cy - r) as i64..=(cy + r) as i64 + 1 {
        for px in (cx - r) as i64..=(cx + r) as i64 + 1 {
            let mut hit = 0;
            for sy in 0..3 {
                for sx in 0..3 {
                    let (x, y) = (
                        px as f32 + (sx as f32 + 0.5) / 3.0 - cx,
                        py as f32 + (sy as f32 + 0.5) / 3.0 - cy,
                    );
                    hit += inside(x, y) as u32;
                }
            }
            if hit > 0 {
                blend(img, px, py, Rgba([255, 247, 232, 255]), hit as f32 / 9.0);
            }
        }
    }
}

/// Relative luminance (WCAG) of a colour, 0 to 1.
fn luminance([r, g, b]: [u8; 3]) -> f32 {
    let f = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
}

/// WCAG contrast ratio of two colours, 1 to 21.
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `1234567` as `1,234,567`.
pub fn grouped(n: i64) -> String {
    let s = n.max(0).to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// How far the pen moves for `c` at `px`. The font's own space is wide, so a space is narrower.
fn advance(c: char, px: f32) -> f32 {
    if c == ' ' {
        px * 0.3
    } else {
        let f = FONT.as_scaled(PxScale::from(px));
        f.h_advance(f.glyph_id(c))
    }
}

/// The width of `s` at `px`.
fn width(s: &str, px: f32) -> f32 {
    s.chars().map(|c| advance(c, px)).sum()
}

/// Draws `s` with its left end at `x` and its baseline at `y`. A text wider than `max` is drawn
/// smaller until it fits.
fn text(img: &mut RgbaImage, s: &str, x: f32, y: f32, px: f32, max: f32, color: [u8; 3]) {
    let mut px = px;
    while width(s, px) > max && px > 10.0 {
        px -= 1.0;
    }
    let scale = PxScale::from(px);
    let f = FONT.as_scaled(scale);
    let mut at = x;
    for c in s.chars() {
        let id = f.glyph_id(c);
        let g = id.with_scale_and_position(scale, ab_glyph::point(at, y));
        if let Some(o) = FONT.outline_glyph(g) {
            let b = o.px_bounds();
            o.draw(|gx, gy, cover| {
                blend(
                    img,
                    b.min.x as i64 + gx as i64,
                    b.min.y as i64 + gy as i64,
                    Rgba([color[0], color[1], color[2], 255]),
                    cover,
                )
            });
        }
        at += advance(c, px);
    }
}

/// The banner: `title` on top and one (number, what) per item, two by two. Returns the PNG, or
/// `None` when the mascot cannot be read.
pub fn draw(title: &str, items: &[(String, String)]) -> Option<Vec<u8>> {
    let mut img = RgbaImage::from_fn(SIZE.0, SIZE.1, |x, y| {
        let [r, g, b] = bg(x as f32 + 0.5, y as f32 + 0.5);
        Rgba([r, g, b, 255])
    });
    for s in STARS {
        star(&mut img, s);
    }
    let mascot = image::load_from_memory_with_format(MASCOT, image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let (ox, oy) = (
        SIZE.0 as i64 - mascot.width() as i64 - 24,
        SIZE.1 as i64 - mascot.height() as i64 - 8,
    );
    for (x, y, p) in mascot.enumerate_pixels() {
        blend(
            &mut img,
            ox + x as i64,
            oy + y as i64,
            Rgba([p[0], p[1], p[2], 255]),
            p[3] as f32 / 255.0,
        );
    }
    text(&mut img, title, 56.0, 84.0, 36.0, TEXT_W - 56.0, INK);
    let col = (TEXT_W - 56.0) / 2.0;
    for (i, (number, what)) in items.iter().take(4).enumerate() {
        let (cx, cy) = (56.0 + (i % 2) as f32 * col, 170.0 + (i / 2) as f32 * 190.0);
        text(&mut img, number, cx, cy + 62.0, 68.0, col - 20.0, INK);
        text(&mut img, what, cx, cy + 104.0, 24.0, col - 20.0, INK);
    }
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_digits() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    #[test]
    fn the_text_reads_on_the_background() {
        // Every point of the text area, by the corner and the middle of each column and row.
        for y in (0..SIZE.1).step_by(24) {
            for x in (0..TEXT_W as u32).step_by(24) {
                assert!(
                    contrast(bg(x as f32, y as f32), INK) >= 4.5,
                    "text at {x},{y}"
                );
            }
        }
    }

    #[test]
    fn draws_a_png() {
        let items = vec![
            ("12,345".to_string(), "raid accounts stopped".to_string()),
            ("678".to_string(), "spam messages removed".to_string()),
            ("40".to_string(), "links blocked".to_string()),
            ("9".to_string(), "members verified".to_string()),
        ];
        let png = draw("Protected: the last 30 days", &items).unwrap();
        let img = image::load_from_memory(&png).unwrap();
        assert_eq!((img.width(), img.height()), SIZE);
    }
}
