//! Pixel analysis: ruler edge detection, smart selection, auto-trim, colours, contrast.

use eframe::egui::{Rect, pos2};
use image::RgbaImage;

pub fn px(img: &RgbaImage, x: u32, y: u32) -> [u8; 3] {
    let p = img.get_pixel(x, y).0;
    [p[0], p[1], p[2]]
}

pub fn diff(a: [u8; 3], b: [u8; 3]) -> u32 {
    (0..3).map(|k| (a[k] as i32 - b[k] as i32).unsigned_abs()).max().unwrap()
}

/// Uniform-colour run through (x, y) along one axis. Returns the inclusive pixel range
/// (start, end) of pixels within `tol` of the pixel at (x, y). The measured gap is end-start+1.
pub fn measure_axis(img: &RgbaImage, x: u32, y: u32, horizontal: bool, tol: u32) -> (u32, u32) {
    let refc = px(img, x, y);
    let (len, pos) = if horizontal { (img.width(), x) } else { (img.height(), y) };
    let at = |i: u32| if horizontal { px(img, i, y) } else { px(img, x, i) };
    let mut s = pos;
    while s > 0 && diff(at(s - 1), refc) <= tol {
        s -= 1;
    }
    let mut e = pos;
    while e + 1 < len && diff(at(e + 1), refc) <= tol {
        e += 1;
    }
    (s, e)
}

/// Flood-fill the region of similar colour around (x, y) and return its bounding box
/// (Shottr's Ctrl+click "select flat object").
pub fn smart_select(img: &RgbaImage, x: u32, y: u32, tol: u32) -> Rect {
    let (w, h) = (img.width(), img.height());
    let refc = px(img, x, y);
    let mut seen = vec![false; (w * h) as usize];
    let mut stack = vec![(x, y)];
    let (mut x0, mut y0, mut x1, mut y1) = (x, y, x, y);
    seen[(y * w + x) as usize] = true;
    while let Some((cx, cy)) = stack.pop() {
        x0 = x0.min(cx);
        y0 = y0.min(cy);
        x1 = x1.max(cx);
        y1 = y1.max(cy);
        let mut push = |nx: u32, ny: u32| {
            let i = (ny * w + nx) as usize;
            if !seen[i] && diff(px(img, nx, ny), refc) <= tol {
                seen[i] = true;
                stack.push((nx, ny));
            }
        };
        if cx > 0 {
            push(cx - 1, cy);
        }
        if cy > 0 {
            push(cx, cy - 1);
        }
        if cx + 1 < w {
            push(cx + 1, cy);
        }
        if cy + 1 < h {
            push(cx, cy + 1);
        }
    }
    Rect::from_min_max(pos2(x0 as f32, y0 as f32), pos2(x1 as f32 + 1.0, y1 as f32 + 1.0))
}

/// Shrink a selection while its border lines are a uniform background colour.
pub fn auto_trim(img: &RgbaImage, r: Rect, tol: u32) -> Rect {
    let mut x0 = r.min.x.round().max(0.0) as u32;
    let mut y0 = r.min.y.round().max(0.0) as u32;
    let mut x1 = (r.max.x.round() as u32).min(img.width());
    let mut y1 = (r.max.y.round() as u32).min(img.height());
    if x1 <= x0 + 1 || y1 <= y0 + 1 {
        return r;
    }
    let bg = px(img, x0, y0);
    let row_uniform = |y: u32, x0: u32, x1: u32| (x0..x1).all(|x| diff(px(img, x, y), bg) <= tol);
    let col_uniform = |x: u32, y0: u32, y1: u32| (y0..y1).all(|y| diff(px(img, x, y), bg) <= tol);
    while y1 > y0 + 1 && row_uniform(y0, x0, x1) {
        y0 += 1;
    }
    while y1 > y0 + 1 && row_uniform(y1 - 1, x0, x1) {
        y1 -= 1;
    }
    while x1 > x0 + 1 && col_uniform(x0, y0, y1) {
        x0 += 1;
    }
    while x1 > x0 + 1 && col_uniform(x1 - 1, y0, y1) {
        x1 -= 1;
    }
    Rect::from_min_max(pos2(x0 as f32, y0 as f32), pos2(x1 as f32, y1 as f32))
}

pub fn average_color(img: &RgbaImage, r: Rect) -> [u8; 3] {
    let x0 = r.min.x.max(0.0) as u32;
    let y0 = r.min.y.max(0.0) as u32;
    let x1 = (r.max.x as u32).min(img.width());
    let y1 = (r.max.y as u32).min(img.height());
    let mut acc = [0u64; 3];
    let mut n = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = px(img, x, y);
            for k in 0..3 {
                acc[k] += p[k] as u64;
            }
            n += 1;
        }
    }
    if n == 0 {
        return [0, 0, 0];
    }
    [(acc[0] / n) as u8, (acc[1] / n) as u8, (acc[2] / n) as u8]
}

/// Darkest pixel in a size×size box around (x, y) — useful for picking text colour.
pub fn darkest(img: &RgbaImage, x: u32, y: u32, size: u32) -> [u8; 3] {
    let h = size / 2;
    let mut best = px(img, x, y);
    let lum = |c: [u8; 3]| c[0] as u32 * 299 + c[1] as u32 * 587 + c[2] as u32 * 114;
    for yy in y.saturating_sub(h)..(y + h).min(img.height()) {
        for xx in x.saturating_sub(h)..(x + h).min(img.width()) {
            let c = px(img, xx, yy);
            if lum(c) < lum(best) {
                best = c;
            }
        }
    }
    best
}

/// Two most common (quantised) colours in a region — for the contrast readout.
pub fn dominant_two(img: &RgbaImage, r: Rect) -> Option<([u8; 3], [u8; 3])> {
    let x0 = r.min.x.max(0.0) as u32;
    let y0 = r.min.y.max(0.0) as u32;
    let x1 = (r.max.x as u32).min(img.width());
    let y1 = (r.max.y as u32).min(img.height());
    let area = (x1.saturating_sub(x0) as u64) * (y1.saturating_sub(y0) as u64);
    if area == 0 {
        return None;
    }
    let step = ((area / 40_000) as f64).sqrt().max(1.0) as u32;
    let mut counts: std::collections::HashMap<[u8; 3], (u32, [u64; 3])> = Default::default();
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let c = px(img, x, y);
            let q = [c[0] & 0xF0, c[1] & 0xF0, c[2] & 0xF0];
            let e = counts.entry(q).or_insert((0, [0; 3]));
            e.0 += 1;
            for k in 0..3 {
                e.1[k] += c[k] as u64;
            }
            x += step;
        }
        y += step;
    }
    let mut v: Vec<_> = counts.into_values().collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    let avg = |e: &(u32, [u64; 3])| [(e.1[0] / e.0 as u64) as u8, (e.1[1] / e.0 as u64) as u8, (e.1[2] / e.0 as u64) as u8];
    let first = avg(v.first()?);
    let second = v.iter().skip(1).map(avg).find(|c| diff(*c, first) > 40)?;
    Some((first, second))
}

fn lin(c: u8) -> f64 {
    let c = c as f64 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

pub fn rel_luminance(c: [u8; 3]) -> f64 {
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

/// WCAG 2.x contrast ratio (1..21).
pub fn contrast_ratio(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (la, lb) = (rel_luminance(a), rel_luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

pub const COLOR_FORMATS: [&str; 6] = ["HEX", "hex (no #)", "RGB", "HSL", "OKLCH", "0xRRGGBB"];

pub fn fmt_color(c: [u8; 3], fmt: usize) -> String {
    let [r, g, b] = c;
    match fmt % COLOR_FORMATS.len() {
        0 => format!("#{r:02X}{g:02X}{b:02X}"),
        1 => format!("{r:02X}{g:02X}{b:02X}"),
        2 => format!("rgb({r}, {g}, {b})"),
        3 => {
            let (h, s, l) = to_hsl(c);
            format!("hsl({:.0}, {:.0}%, {:.0}%)", h, s * 100.0, l * 100.0)
        }
        4 => {
            let (l, ch, h) = to_oklch(c);
            format!("oklch({:.1}% {:.3} {:.1})", l * 100.0, ch, h)
        }
        _ => format!("0x{r:02X}{g:02X}{b:02X}"),
    }
}

fn to_hsl(c: [u8; 3]) -> (f64, f64, f64) {
    let r = c[0] as f64 / 255.0;
    let g = c[1] as f64 / 255.0;
    let b = c[2] as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < 1e-9 {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn to_oklch(c: [u8; 3]) -> (f64, f64, f64) {
    let (r, g, b) = (lin(c[0]), lin(c[1]), lin(c[2]));
    let l = 0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b;
    let m = 0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b;
    let s = 0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b;
    let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
    let ll = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let bb = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    let ch = (a * a + bb * bb).sqrt();
    let mut h = bb.atan2(a).to_degrees();
    if h < 0.0 {
        h += 360.0;
    }
    (ll, ch, h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn img_with_box() -> RgbaImage {
        let mut img = RgbaImage::from_pixel(100, 60, Rgba([255, 255, 255, 255]));
        for y in 20..40 {
            for x in 30..70 {
                img.put_pixel(x, y, Rgba([0, 120, 255, 255]));
            }
        }
        img
    }

    #[test]
    fn measures_gap_and_box() {
        let img = img_with_box();
        // inside box horizontally: 30..=69 → 40 px
        assert_eq!(measure_axis(&img, 50, 30, true, 10), (30, 69));
        // background left of box: 0..=29
        assert_eq!(measure_axis(&img, 5, 30, true, 10), (0, 29));
        assert_eq!(measure_axis(&img, 50, 30, false, 10), (20, 39));
    }

    #[test]
    fn smart_select_finds_box() {
        let img = img_with_box();
        let r = smart_select(&img, 40, 25, 10);
        assert_eq!((r.min.x, r.min.y, r.max.x, r.max.y), (30.0, 20.0, 70.0, 40.0));
    }

    #[test]
    fn auto_trim_snaps_to_content() {
        let img = img_with_box();
        let r = auto_trim(&img, Rect::from_min_max(pos2(5.0, 5.0), pos2(95.0, 55.0)), 10);
        assert_eq!((r.min.x, r.min.y, r.max.x, r.max.y), (30.0, 20.0, 70.0, 40.0));
    }

    #[test]
    fn contrast_and_formats() {
        assert!((contrast_ratio([0, 0, 0], [255, 255, 255]) - 21.0).abs() < 0.01);
        assert_eq!(fmt_color([255, 0, 16], 0), "#FF0010");
        assert_eq!(fmt_color([255, 0, 16], 2), "rgb(255, 0, 16)");
        assert!(fmt_color([255, 0, 0], 3).starts_with("hsl(0, 100%, 50%"));
        assert!(fmt_color([255, 255, 255], 4).starts_with("oklch(100.0%"));
    }

    #[test]
    fn dominant_two_colors() {
        let img = img_with_box();
        let (a, b) = dominant_two(&img, Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 60.0))).unwrap();
        assert_eq!(a, [255, 255, 255]);
        assert_eq!(b, [0, 120, 255]);
    }
}
