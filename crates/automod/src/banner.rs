//! The protection banner: a few numbers drawn on a card over one of the three banner pictures
//! (`assets/banner/giveaway-a|b|c.png`). The card covers the picture's own words, has a dark fill,
//! and the text colour is picked from the fill, so the numbers read the same on every picture.
//! Plain ASCII only (the font has no more).
use crate::captcha::{blend, FONT};
use ab_glyph::{Font, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};

static PICTURES: [&[u8]; 3] = [
    include_bytes!("../../../assets/banner/giveaway-a.png"),
    include_bytes!("../../../assets/banner/giveaway-b.png"),
    include_bytes!("../../../assets/banner/giveaway-c.png"),
];

/// Brim's orange, for the numbers when it reads on the card.
const ORANGE: [u8; 3] = [0xf5, 0x82, 0x20];

/// Where the card sits on a picture (it covers the picture's own words) and how it is laid out.
struct Look {
    card: [u8; 3],
    /// x, y, width, height.
    rect: (f32, f32, f32, f32),
    /// Numbers side by side (a wide card) or one under the other.
    row: bool,
}

fn look(picture: char) -> Look {
    match picture {
        'b' => Look {
            card: [0x24, 0x2a, 0x35],
            rect: (40.0, 56.0, 944.0, 200.0),
            row: true,
        },
        'c' => Look {
            card: [0x15, 0x17, 0x1d],
            rect: (40.0, 110.0, 580.0, 380.0),
            row: false,
        },
        _ => Look {
            card: [0x14, 0x17, 0x1e],
            rect: (40.0, 110.0, 580.0, 380.0),
            row: false,
        },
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

/// The text colour for a fill: white on a dark one, near-black on a light one.
pub fn text_on(fill: [u8; 3]) -> [u8; 3] {
    if contrast(fill, [255, 255, 255]) >= contrast(fill, [20, 20, 24]) {
        [255, 255, 255]
    } else {
        [20, 20, 24]
    }
}

/// The colour of the numbers: Brim's orange when it reads on the fill (4.5 to 1), else the text colour.
pub fn accent_on(fill: [u8; 3]) -> [u8; 3] {
    if contrast(fill, ORANGE) >= 4.5 {
        ORANGE
    } else {
        text_on(fill)
    }
}

/// `1234567` as `1,234,567`.
pub fn grouped(n: i64) -> String {
    let s = n.max(0).to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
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

/// A rounded rectangle with a thin orange border.
fn card(img: &mut RgbaImage, (x, y, w, h): (f32, f32, f32, f32), fill: [u8; 3]) {
    let r = 28.0;
    let inside = |px: f32, py: f32, grow: f32| {
        let (cx, cy) = (px.clamp(x + r, x + w - r), py.clamp(y + r, y + h - r));
        let (dx, dy) = (px - cx, py - cy);
        dx * dx + dy * dy <= (r + grow) * (r + grow)
    };
    for py in (y as i64 - 4)..(y + h) as i64 + 4 {
        for px in (x as i64 - 4)..(x + w) as i64 + 4 {
            let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
            let color = if inside(fx, fy, -4.0) {
                Rgba([fill[0], fill[1], fill[2], 255])
            } else if inside(fx, fy, 0.0) {
                Rgba([ORANGE[0], ORANGE[1], ORANGE[2], 255])
            } else {
                continue;
            };
            blend(img, px, py, color, 1.0);
        }
    }
}

/// The banner on `picture` (`a`, `b` or `c`): `title` on top and one (number, what) per item.
/// Returns the PNG, or `None` when the picture cannot be read.
pub fn draw(picture: char, title: &str, items: &[(String, String)]) -> Option<Vec<u8>> {
    let n = (picture as u8).wrapping_sub(b'a').min(2) as usize;
    let mut img = image::load_from_memory_with_format(PICTURES[n], image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let l = look(picture);
    card(&mut img, l.rect, l.card);
    let (text_c, number_c) = (text_on(l.card), accent_on(l.card));
    let (x, y, w, h) = l.rect;
    text(&mut img, title, x + 36.0, y + 52.0, 30.0, w - 72.0, text_c);
    let count = items.len().max(1) as f32;
    let (left, top) = (x + 36.0, y + 72.0);
    for (i, (number, what)) in items.iter().enumerate() {
        let i = i as f32;
        if l.row {
            let col = (w - 72.0) / count;
            let cx = left + i * col;
            text(&mut img, number, cx, top + 56.0, 60.0, col - 24.0, number_c);
            text(&mut img, what, cx, top + 92.0, 24.0, col - 24.0, text_c);
        } else {
            let row = (h - 72.0 - 24.0) / count;
            let by = top + i * row;
            let np = (row * 0.62).min(58.0);
            text(&mut img, number, left, by + np, np, w - 72.0, number_c);
            text(&mut img, what, left, by + np + (row * 0.3).min(30.0), 24.0, w - 72.0, text_c);
        }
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
    fn the_text_reads_on_every_card() {
        for p in ['a', 'b', 'c'] {
            let l = look(p);
            assert!(contrast(l.card, text_on(l.card)) >= 7.0, "text on {p}");
            assert!(contrast(l.card, accent_on(l.card)) >= 4.5, "numbers on {p}");
        }
        // A light fill gets dark text.
        assert_eq!(text_on([250, 250, 250]), [20, 20, 24]);
    }

    #[test]
    fn draws_a_png_on_each_picture() {
        let items = vec![
            ("12,345".to_string(), "raid accounts stopped".to_string()),
            ("678".to_string(), "spam messages removed".to_string()),
            ("40".to_string(), "links blocked".to_string()),
            ("9".to_string(), "members verified".to_string()),
        ];
        for p in ['a', 'b', 'c'] {
            let png = draw(p, "Protected in the last 30 days", &items).unwrap();
            let img = image::load_from_memory(&png).unwrap();
            assert_eq!((img.width(), img.height()), (1024, 576));
        }
    }
}
