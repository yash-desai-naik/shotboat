//! Annotation model and software rasterizer (tiny-skia + ab_glyph).
//! This is the single source of truth for what an exported image looks like.

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use eframe::egui::{Color32, Pos2, Rect, Vec2, pos2, vec2};
use image::RgbaImage;
use std::sync::{Arc, OnceLock};
use tiny_skia as sk;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Arrow,
    Line,
    Rect,
    Oval,
    Text,
    Marker,
    Pen,
    Counter,
    Blur,
    Pixelate,
    Erase,
    Spotlight,
    Magnifier,
    Ruler,
    Image,
}

impl Kind {
    pub fn is_rect_like(self) -> bool {
        use Kind::*;
        matches!(self, Rect | Oval | Blur | Pixelate | Erase | Spotlight | Magnifier | Image)
    }
    pub fn is_line_like(self) -> bool {
        use Kind::*;
        matches!(self, Arrow | Line | Marker | Ruler)
    }
}

#[derive(Clone)]
pub struct Ann {
    pub kind: Kind,
    pub a: Pos2,
    pub b: Pos2,
    /// Magnifier: centre of the callout circle.
    pub c: Pos2,
    pub points: Vec<Pos2>,
    pub color: Color32,
    pub width: f32,
    pub fill: bool,
    pub text: String,
    /// Text: font px. Counter: radius. Blur/Pixelate: strength. Magnifier: zoom.
    pub size: f32,
    /// Text: 0 plain, 1 outlined, 2 boxed. Arrow: 0 tapered, 1 uniform, 2 double.
    pub style: u8,
    /// Opacity of the annotation. Spotlight: shade amount.
    pub opacity: f32,
    pub image: Option<Arc<RgbaImage>>,
}

impl Ann {
    pub fn new(kind: Kind, p: Pos2) -> Self {
        Ann {
            kind,
            a: p,
            b: p,
            c: p,
            points: vec![p],
            color: Color32::from_rgb(255, 59, 48),
            width: 4.0,
            fill: false,
            text: String::new(),
            size: 12.0,
            style: 0,
            opacity: 1.0,
            image: None,
        }
    }
    pub fn rect(&self) -> Rect {
        Rect::from_two_pos(self.a, self.b)
    }
    pub fn translate(&mut self, d: Vec2) {
        self.a += d;
        self.b += d;
        self.c += d;
        for p in &mut self.points {
            *p += d;
        }
    }
    /// Magnifier callout radius.
    pub fn mag_radius(&self) -> f32 {
        let r = self.rect();
        (r.width().max(r.height()) * self.size * 0.5).max(8.0)
    }
}

// ---------------------------------------------------------------- font / text

static FONT: OnceLock<Option<FontVec>> = OnceLock::new();

pub fn font() -> Option<&'static FontVec> {
    FONT.get_or_init(|| {
        let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        for f in ["seguisb.ttf", "segoeuib.ttf", "segoeui.ttf", "arialbd.ttf", "arial.ttf"] {
            if let Ok(bytes) = std::fs::read(format!("{dir}\\Fonts\\{f}")) {
                if let Ok(font) = FontVec::try_from_vec(bytes) {
                    return Some(font);
                }
            }
        }
        None
    })
    .as_ref()
}

/// Size of a (possibly multi-line) text block at `px`.
pub fn text_size(text: &str, px: f32) -> Vec2 {
    let Some(f) = font() else {
        let lines = text.split('\n').count().max(1) as f32;
        let w = text.split('\n').map(|l| l.chars().count()).max().unwrap_or(0) as f32;
        return vec2(w * px * 0.55, lines * px * 1.25);
    };
    let sf = f.as_scaled(PxScale::from(px));
    let lh = sf.height() + sf.line_gap();
    let mut w: f32 = 0.0;
    let mut n = 0;
    for line in text.split('\n') {
        n += 1;
        let mut x = 0.0;
        let mut prev = None;
        for ch in line.chars() {
            let g = f.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, g);
            }
            x += sf.h_advance(g);
            prev = Some(g);
        }
        w = w.max(x);
    }
    vec2(w.max(px * 0.3), lh * n.max(1) as f32)
}

pub fn text_pad(ann: &Ann) -> f32 {
    if ann.style == 2 { ann.size * 0.4 } else { ann.size * 0.12 }
}

pub fn text_bounds(ann: &Ann) -> Rect {
    let t = if ann.text.is_empty() { "M" } else { ann.text.as_str() };
    let s = text_size(t, ann.size);
    let pad = text_pad(ann);
    Rect::from_min_size(ann.a, s + vec2(pad * 2.0, pad * 2.0))
}

pub fn counter_bounds(ann: &Ann) -> Rect {
    Rect::from_center_size(ann.a, vec2(ann.size * 2.0, ann.size * 2.0))
}

/// Axis-aligned bounds of an annotation in image coordinates.
pub fn bounds(ann: &Ann) -> Rect {
    match ann.kind {
        Kind::Text => text_bounds(ann),
        Kind::Counter => counter_bounds(ann),
        Kind::Pen => {
            let mut r = Rect::NOTHING;
            for p in &ann.points {
                r.extend_with(*p);
            }
            r.expand(ann.width)
        }
        Kind::Magnifier => {
            let rad = ann.mag_radius();
            ann.rect().union(Rect::from_center_size(ann.c, vec2(rad * 2.0, rad * 2.0)))
        }
        k if k.is_line_like() => ann.rect().expand(ann.width.max(6.0) * 2.0),
        _ => ann.rect(),
    }
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let l2 = ab.length_sq();
    if l2 < 1e-6 {
        return (p - a).length();
    }
    let t = ((p - a).dot(ab) / l2).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// Hit test in image coordinates with tolerance `tol` (image px).
pub fn hit(ann: &Ann, p: Pos2, tol: f32) -> bool {
    match ann.kind {
        Kind::Arrow | Kind::Line | Kind::Ruler | Kind::Marker => {
            dist_to_segment(p, ann.a, ann.b) <= tol + ann.width * 0.5
        }
        Kind::Pen => ann
            .points
            .windows(2)
            .any(|w| dist_to_segment(p, w[0], w[1]) <= tol + ann.width * 0.5)
            || (ann.points.len() == 1 && (ann.points[0] - p).length() <= tol + ann.width),
        Kind::Rect | Kind::Oval if !ann.fill => {
            let r = ann.rect();
            r.expand(tol + ann.width).contains(p) && !r.shrink(tol + ann.width).contains(p)
        }
        Kind::Magnifier => {
            (p - ann.c).length() <= ann.mag_radius() + tol || ann.rect().expand(tol).contains(p)
        }
        _ => bounds(ann).expand(tol).contains(p),
    }
}

// ---------------------------------------------------------------- pixmap utils

pub fn to_pixmap(img: &RgbaImage) -> sk::Pixmap {
    let mut pm = sk::Pixmap::new(img.width().max(1), img.height().max(1)).unwrap();
    let dst = pm.data_mut();
    for (d, s) in dst.chunks_exact_mut(4).zip(img.as_raw().chunks_exact(4)) {
        let a = s[3] as u32;
        if a == 255 {
            d.copy_from_slice(s);
        } else {
            d[0] = (s[0] as u32 * a / 255) as u8;
            d[1] = (s[1] as u32 * a / 255) as u8;
            d[2] = (s[2] as u32 * a / 255) as u8;
            d[3] = a as u8;
        }
    }
    pm
}

pub fn from_pixmap(pm: &sk::Pixmap) -> RgbaImage {
    let mut out = Vec::with_capacity(pm.data().len());
    for s in pm.data().chunks_exact(4) {
        let a = s[3] as u32;
        if a == 255 || a == 0 {
            out.extend_from_slice(s);
        } else {
            out.push((s[0] as u32 * 255 / a).min(255) as u8);
            out.push((s[1] as u32 * 255 / a).min(255) as u8);
            out.push((s[2] as u32 * 255 / a).min(255) as u8);
            out.push(a as u8);
        }
    }
    RgbaImage::from_raw(pm.width(), pm.height(), out).unwrap()
}

fn paint(c: Color32, opacity: f32) -> sk::Paint<'static> {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    let mut p = sk::Paint::default();
    p.set_color_rgba8(r, g, b, (a as f32 * opacity.clamp(0.0, 1.0)) as u8);
    p.anti_alias = true;
    p
}

fn stroke(w: f32, cap: sk::LineCap) -> sk::Stroke {
    sk::Stroke { width: w.max(0.5), line_cap: cap, line_join: sk::LineJoin::Round, ..Default::default() }
}

fn skr(r: Rect) -> Option<sk::Rect> {
    sk::Rect::from_ltrb(r.min.x, r.min.y, r.max.x.max(r.min.x + 0.5), r.max.y.max(r.min.y + 0.5))
}

pub fn rounded_rect_path(r: Rect, rad: f32) -> Option<sk::Path> {
    let rad = rad.min(r.width() / 2.0).min(r.height() / 2.0).max(0.0);
    if rad < 0.5 {
        return Some(sk::PathBuilder::from_rect(skr(r)?));
    }
    let k = 0.5523 * rad;
    let (l, t, rr, b) = (r.min.x, r.min.y, r.max.x, r.max.y);
    let mut pb = sk::PathBuilder::new();
    pb.move_to(l + rad, t);
    pb.line_to(rr - rad, t);
    pb.cubic_to(rr - rad + k, t, rr, t + rad - k, rr, t + rad);
    pb.line_to(rr, b - rad);
    pb.cubic_to(rr, b - rad + k, rr - rad + k, b, rr - rad, b);
    pb.line_to(l + rad, b);
    pb.cubic_to(l + rad - k, b, l, b - rad + k, l, b - rad);
    pb.line_to(l, t + rad);
    pb.cubic_to(l, t + rad - k, l + rad - k, t, l + rad, t);
    pb.close();
    pb.finish()
}

/// Blend `color` with coverage into a premultiplied pixmap.
fn blend_px(pm: &mut sk::Pixmap, x: i32, y: i32, c: [u8; 4], cov: f32) {
    if x < 0 || y < 0 || x >= pm.width() as i32 || y >= pm.height() as i32 {
        return;
    }
    let a = (c[3] as f32 / 255.0) * cov.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let w = pm.width() as usize;
    let i = (y as usize * w + x as usize) * 4;
    let d = &mut pm.data_mut()[i..i + 4];
    for k in 0..3 {
        d[k] = (c[k] as f32 * a + d[k] as f32 * (1.0 - a)).round().min(255.0) as u8;
    }
    d[3] = (255.0 * a + d[3] as f32 * (1.0 - a)).round().min(255.0) as u8;
}

pub fn draw_text(pm: &mut sk::Pixmap, text: &str, origin: Pos2, px: f32, color: [u8; 4]) {
    let Some(f) = font() else { return };
    let sf = f.as_scaled(PxScale::from(px));
    let lh = sf.height() + sf.line_gap();
    let mut y = origin.y + sf.ascent();
    for line in text.split('\n') {
        let mut x = origin.x;
        let mut prev = None;
        for ch in line.chars() {
            let g = f.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, g);
            }
            let glyph = g.with_scale_and_position(PxScale::from(px), point(x, y));
            if let Some(og) = f.outline_glyph(glyph) {
                let bb = og.px_bounds();
                let (bx, by) = (bb.min.x as i32, bb.min.y as i32);
                og.draw(|gx, gy, cov| blend_px(pm, bx + gx as i32, by + gy as i32, color, cov));
            }
            x += sf.h_advance(g);
            prev = Some(g);
        }
        y += lh;
    }
}

fn luminance(c: Color32) -> f32 {
    0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32
}

fn rgba(c: Color32, opacity: f32) -> [u8; 4] {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    [r, g, b, (a as f32 * opacity.clamp(0.0, 1.0)) as u8]
}

// ---------------------------------------------------------------- raster ops

#[derive(Clone, Copy)]
struct IRect {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

fn irect(r: Rect, w: u32, h: u32) -> Option<IRect> {
    let x0 = r.min.x.round().clamp(0.0, w as f32) as usize;
    let y0 = r.min.y.round().clamp(0.0, h as f32) as usize;
    let x1 = r.max.x.round().clamp(0.0, w as f32) as usize;
    let y1 = r.max.y.round().clamp(0.0, h as f32) as usize;
    (x1 > x0 && y1 > y0).then_some(IRect { x0, y0, x1, y1 })
}

/// Separable box blur (3 passes ≈ gaussian) over a region of an RGBA buffer.
pub fn box_blur(data: &mut [u8], w: usize, r: (usize, usize, usize, usize), radius: usize) {
    let (x0, y0, x1, y1) = r;
    let (rw, rh) = (x1 - x0, y1 - y0);
    if rw == 0 || rh == 0 || radius == 0 {
        return;
    }
    let mut buf = vec![0f32; rw.max(rh) * 4];
    for _ in 0..3 {
        // horizontal
        for y in y0..y1 {
            for x in 0..rw {
                let i = (y * w + x0 + x) * 4;
                for k in 0..4 {
                    buf[x * 4 + k] = data[i + k] as f32;
                }
            }
            blur_line(&mut buf, rw, radius);
            for x in 0..rw {
                let i = (y * w + x0 + x) * 4;
                for k in 0..4 {
                    data[i + k] = buf[x * 4 + k].round() as u8;
                }
            }
        }
        // vertical
        for x in x0..x1 {
            for y in 0..rh {
                let i = ((y0 + y) * w + x) * 4;
                for k in 0..4 {
                    buf[y * 4 + k] = data[i + k] as f32;
                }
            }
            blur_line(&mut buf, rh, radius);
            for y in 0..rh {
                let i = ((y0 + y) * w + x) * 4;
                for k in 0..4 {
                    data[i + k] = buf[y * 4 + k].round() as u8;
                }
            }
        }
    }
}

fn blur_line(buf: &mut [f32], n: usize, radius: usize) {
    let src: Vec<f32> = buf[..n * 4].to_vec();
    let r = radius as isize;
    let norm = 1.0 / (2 * r + 1) as f32;
    let at = |i: isize, k: usize| src[(i.clamp(0, n as isize - 1) as usize) * 4 + k];
    for k in 0..4 {
        let mut acc = 0.0;
        for i in -r..=r {
            acc += at(i, k);
        }
        for x in 0..n as isize {
            buf[x as usize * 4 + k] = acc * norm;
            acc += at(x + r + 1, k) - at(x - r, k);
        }
    }
}

pub fn pixelate(data: &mut [u8], w: usize, r: (usize, usize, usize, usize), block: usize) {
    let (x0, y0, x1, y1) = r;
    let block = block.max(2);
    let mut by = y0;
    while by < y1 {
        let ey = (by + block).min(y1);
        let mut bx = x0;
        while bx < x1 {
            let ex = (bx + block).min(x1);
            let mut acc = [0u64; 4];
            let n = ((ex - bx) * (ey - by)) as u64;
            for y in by..ey {
                for x in bx..ex {
                    let i = (y * w + x) * 4;
                    for k in 0..4 {
                        acc[k] += data[i + k] as u64;
                    }
                }
            }
            for y in by..ey {
                for x in bx..ex {
                    let i = (y * w + x) * 4;
                    for k in 0..4 {
                        data[i + k] = (acc[k] / n) as u8;
                    }
                }
            }
            bx = ex;
        }
        by = ey;
    }
}

/// "Smart erase": fill the region by interpolating the colours just outside its border,
/// so text/objects on flat or gradient backgrounds disappear.
pub fn smart_erase(data: &mut [u8], w: usize, h: usize, r: (usize, usize, usize, usize)) {
    let (x0, y0, x1, y1) = r;
    let px = |d: &[u8], x: usize, y: usize| -> [f32; 4] {
        let i = (y * w + x) * 4;
        [d[i] as f32, d[i + 1] as f32, d[i + 2] as f32, d[i + 3] as f32]
    };
    let lx = x0.saturating_sub(1);
    let rx = x1.min(w - 1);
    let ty = y0.saturating_sub(1);
    let byy = y1.min(h - 1);
    let left: Vec<[f32; 4]> = (y0..y1).map(|y| px(data, lx, y)).collect();
    let right: Vec<[f32; 4]> = (y0..y1).map(|y| px(data, rx, y)).collect();
    let top: Vec<[f32; 4]> = (x0..x1).map(|x| px(data, x, ty)).collect();
    let bot: Vec<[f32; 4]> = (x0..x1).map(|x| px(data, x, byy)).collect();
    let (rw, rh) = ((x1 - x0) as f32, (y1 - y0) as f32);
    for y in y0..y1 {
        let s = (y - y0) as f32 + 1.0;
        for x in x0..x1 {
            let t = (x - x0) as f32 + 1.0;
            let (l, rr) = (left[y - y0], right[y - y0]);
            let (tp, bt) = (top[x - x0], bot[x - x0]);
            let i = (y * w + x) * 4;
            for k in 0..4 {
                let hz = l[k] + (rr[k] - l[k]) * t / (rw + 1.0);
                let vt = tp[k] + (bt[k] - tp[k]) * s / (rh + 1.0);
                data[i + k] = ((hz + vt) * 0.5).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

// ---------------------------------------------------------------- rendering

fn render_one(pm: &mut sk::Pixmap, ann: &Ann) {
    let id = sk::Transform::identity();
    let (w, h) = (pm.width(), pm.height());
    match ann.kind {
        Kind::Arrow => draw_arrow(pm, ann),
        Kind::Line => {
            let mut pb = sk::PathBuilder::new();
            pb.move_to(ann.a.x, ann.a.y);
            pb.line_to(ann.b.x, ann.b.y);
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint(ann.color, ann.opacity), &stroke(ann.width, sk::LineCap::Round), id, None);
            }
        }
        Kind::Rect | Kind::Oval => {
            let r = ann.rect();
            let path = if ann.kind == Kind::Rect {
                rounded_rect_path(r, ann.width * 1.2)
            } else {
                skr(r).and_then(sk::PathBuilder::from_oval)
            };
            if let Some(p) = path {
                if ann.fill {
                    pm.fill_path(&p, &paint(ann.color, ann.opacity), sk::FillRule::Winding, id, None);
                } else {
                    pm.stroke_path(&p, &paint(ann.color, ann.opacity), &stroke(ann.width, sk::LineCap::Round), id, None);
                }
            }
        }
        Kind::Marker => {
            let mut pb = sk::PathBuilder::new();
            pb.move_to(ann.a.x, ann.a.y);
            pb.line_to(ann.b.x, ann.b.y);
            if let Some(p) = pb.finish() {
                let mut pt = paint(ann.color, ann.opacity);
                pt.blend_mode = sk::BlendMode::Multiply;
                pm.stroke_path(&p, &pt, &stroke(ann.width, sk::LineCap::Butt), id, None);
            }
        }
        Kind::Pen => {
            let mut pb = sk::PathBuilder::new();
            if ann.points.len() == 1 {
                let p = ann.points[0];
                pb.push_circle(p.x, p.y, ann.width * 0.5);
                if let Some(p) = pb.finish() {
                    pm.fill_path(&p, &paint(ann.color, ann.opacity), sk::FillRule::Winding, id, None);
                }
                return;
            }
            let pts = &ann.points;
            pb.move_to(pts[0].x, pts[0].y);
            // midpoint quadratic smoothing
            for i in 1..pts.len() {
                let mid = pts[i - 1] + (pts[i] - pts[i - 1]) * 0.5;
                pb.quad_to(pts[i - 1].x, pts[i - 1].y, mid.x, mid.y);
            }
            let l = pts[pts.len() - 1];
            pb.line_to(l.x, l.y);
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint(ann.color, ann.opacity), &stroke(ann.width, sk::LineCap::Round), id, None);
            }
        }
        Kind::Counter => {
            let r = ann.size;
            let mut pb = sk::PathBuilder::new();
            pb.push_circle(ann.a.x, ann.a.y, r);
            if let Some(p) = pb.finish() {
                pm.fill_path(&p, &paint(ann.color, ann.opacity), sk::FillRule::Winding, id, None);
                pm.stroke_path(&p, &paint(Color32::WHITE, ann.opacity), &stroke((r * 0.12).max(1.5), sk::LineCap::Round), id, None);
            }
            let px = r * if ann.text.len() > 1 { 1.0 } else { 1.25 };
            let ts = text_size(&ann.text, px);
            let tc = if luminance(ann.color) > 170.0 { Color32::BLACK } else { Color32::WHITE };
            draw_text(pm, &ann.text, ann.a - ts * 0.5, px, rgba(tc, ann.opacity));
        }
        Kind::Text => {
            let pad = text_pad(ann);
            let o = ann.a + vec2(pad, pad);
            match ann.style {
                2 => {
                    let b = text_bounds(ann);
                    if let Some(p) = rounded_rect_path(b, ann.size * 0.3) {
                        pm.fill_path(&p, &paint(ann.color, ann.opacity), sk::FillRule::Winding, id, None);
                    }
                    let tc = if luminance(ann.color) > 170.0 { Color32::BLACK } else { Color32::WHITE };
                    draw_text(pm, &ann.text, o, ann.size, rgba(tc, ann.opacity));
                }
                1 => {
                    let halo = if luminance(ann.color) > 170.0 { Color32::BLACK } else { Color32::WHITE };
                    let r = (ann.size * 0.09).max(1.5);
                    for i in 0..12 {
                        let t = i as f32 / 12.0 * std::f32::consts::TAU;
                        draw_text(pm, &ann.text, o + vec2(t.cos() * r, t.sin() * r), ann.size, rgba(halo, ann.opacity));
                    }
                    draw_text(pm, &ann.text, o, ann.size, rgba(ann.color, ann.opacity));
                }
                _ => draw_text(pm, &ann.text, o, ann.size, rgba(ann.color, ann.opacity)),
            }
        }
        Kind::Ruler => draw_ruler(pm, ann),
        Kind::Blur | Kind::Pixelate | Kind::Erase => {
            if let Some(r) = irect(ann.rect(), w, h) {
                let t = (r.x0, r.y0, r.x1, r.y1);
                let data = pm.data_mut();
                match ann.kind {
                    Kind::Blur => box_blur(data, w as usize, t, ann.size.max(1.0) as usize),
                    Kind::Pixelate => pixelate(data, w as usize, t, ann.size.max(2.0) as usize),
                    _ => smart_erase(data, w as usize, h as usize, t),
                }
            }
        }
        Kind::Magnifier => draw_magnifier(pm, ann),
        Kind::Image => {
            if let (Some(img), Some(r)) = (&ann.image, skr(ann.rect())) {
                let src = to_pixmap(img);
                let sx = r.width() / img.width() as f32;
                let sy = r.height() / img.height() as f32;
                let tf = sk::Transform::from_row(sx, 0.0, 0.0, sy, r.left(), r.top());
                let mut p = sk::Paint::default();
                p.shader = sk::Pattern::new(src.as_ref(), sk::SpreadMode::Pad, sk::FilterQuality::Bilinear, ann.opacity, tf);
                pm.fill_rect(r, &p, id, None);
            }
        }
        Kind::Spotlight => {} // handled as a group in render()
    }
}

fn draw_arrow(pm: &mut sk::Pixmap, ann: &Ann) {
    let id = sk::Transform::identity();
    let (a, b) = (ann.a, ann.b);
    let d = b - a;
    let len = d.length();
    if len < 1.0 {
        return;
    }
    let dir = d / len;
    let perp = vec2(-dir.y, dir.x);
    let w = ann.width.max(1.0);
    let head_len = (w * 4.5 + 6.0).min(len * 0.8);
    let hw = head_len * 0.55;
    let pt = paint(ann.color, ann.opacity);
    let head = |pm: &mut sk::Pixmap, tip: Pos2, dir: Vec2| {
        let base = tip - dir * head_len;
        let perp = vec2(-dir.y, dir.x);
        let mut pb = sk::PathBuilder::new();
        pb.move_to(tip.x, tip.y);
        let l = base + perp * hw;
        let r = base - perp * hw;
        let notch = tip - dir * head_len * 0.8;
        pb.line_to(l.x, l.y);
        pb.line_to(notch.x, notch.y);
        pb.line_to(r.x, r.y);
        pb.close();
        if let Some(p) = pb.finish() {
            pm.fill_path(&p, &pt, sk::FillRule::Winding, id, None);
            pm.stroke_path(&p, &pt, &stroke(w * 0.3, sk::LineCap::Round), id, None);
        }
    };
    let base = b - dir * head_len * 0.7;
    match ann.style {
        0 => {
            // tapered shaft
            let tw = w * 0.2;
            let mut pb = sk::PathBuilder::new();
            let p1 = a + perp * tw;
            let p2 = base + perp * w * 0.6;
            let p3 = base - perp * w * 0.6;
            let p4 = a - perp * tw;
            pb.move_to(p1.x, p1.y);
            pb.line_to(p2.x, p2.y);
            pb.line_to(p3.x, p3.y);
            pb.line_to(p4.x, p4.y);
            pb.close();
            pb.push_circle(a.x, a.y, tw);
            if let Some(p) = pb.finish() {
                pm.fill_path(&p, &pt, sk::FillRule::Winding, id, None);
            }
            head(pm, b, dir);
        }
        _ => {
            let start = if ann.style == 2 { a + dir * head_len * 0.7 } else { a };
            let mut pb = sk::PathBuilder::new();
            pb.move_to(start.x, start.y);
            pb.line_to(base.x, base.y);
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &pt, &stroke(w, sk::LineCap::Round), id, None);
            }
            head(pm, b, dir);
            if ann.style == 2 {
                head(pm, a, -dir);
            }
        }
    }
}

pub fn ruler_label(ann: &Ann) -> String {
    if !ann.text.is_empty() {
        return ann.text.clone();
    }
    let d = ann.b - ann.a;
    format!("{}", d.length().round() as i64)
}

fn draw_ruler(pm: &mut sk::Pixmap, ann: &Ann) {
    let id = sk::Transform::identity();
    let (a, b) = (ann.a, ann.b);
    let d = b - a;
    let len = d.length().max(0.001);
    let dir = d / len;
    let perp = vec2(-dir.y, dir.x);
    let w = ann.width.clamp(1.0, 4.0);
    let tick = 6.0 + w * 2.0;
    let pt = paint(ann.color, ann.opacity);
    let mut pb = sk::PathBuilder::new();
    pb.move_to(a.x, a.y);
    pb.line_to(b.x, b.y);
    for p in [a, b] {
        let t1 = p + perp * tick;
        let t2 = p - perp * tick;
        pb.move_to(t1.x, t1.y);
        pb.line_to(t2.x, t2.y);
    }
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &pt, &stroke(w, sk::LineCap::Butt), id, None);
    }
    let label = ruler_label(ann);
    let px = 13.0 + w * 1.5;
    let ts = text_size(&label, px);
    let mid = a + d * 0.5;
    let off = if dir.x.abs() > dir.y.abs() { vec2(0.0, -(ts.y * 0.5 + tick + 2.0)) } else { vec2(ts.x * 0.5 + tick + 6.0, 0.0) };
    let box_r = Rect::from_center_size(mid + off, ts + vec2(px * 0.7, px * 0.2));
    if let Some(p) = rounded_rect_path(box_r, px * 0.35) {
        pm.fill_path(&p, &paint(ann.color, ann.opacity), sk::FillRule::Winding, id, None);
    }
    let tc = if luminance(ann.color) > 170.0 { Color32::BLACK } else { Color32::WHITE };
    draw_text(pm, &label, box_r.center() - ts * 0.5, px, rgba(tc, ann.opacity));
}

fn draw_magnifier(pm: &mut sk::Pixmap, ann: &Ann) {
    let id = sk::Transform::identity();
    let s = ann.rect();
    if s.width() < 2.0 || s.height() < 2.0 {
        return;
    }
    let z = ann.size.clamp(1.0, 16.0);
    let rad = ann.mag_radius();
    let snap = pm.clone();
    let tf = sk::Transform::from_row(z, 0.0, 0.0, z, ann.c.x - s.center().x * z, ann.c.y - s.center().y * z);
    let pt = paint(ann.color, ann.opacity);
    let w = ann.width.max(1.0);
    // connector + source outline
    let dir = ann.c - s.center();
    if dir.length() > rad {
        let n = dir.normalized();
        let from = s.center() + n * (s.width().max(s.height()) * 0.5);
        let to = ann.c - n * rad;
        let mut pb = sk::PathBuilder::new();
        pb.move_to(from.x, from.y);
        pb.line_to(to.x, to.y);
        if let Some(p) = pb.finish() {
            pm.stroke_path(&p, &pt, &stroke(w * 0.6, sk::LineCap::Round), id, None);
        }
    }
    if let Some(p) = rounded_rect_path(s, 2.0) {
        pm.stroke_path(&p, &pt, &stroke(w * 0.6, sk::LineCap::Round), id, None);
    }
    let mut pb = sk::PathBuilder::new();
    pb.push_circle(ann.c.x, ann.c.y, rad);
    if let Some(p) = pb.finish() {
        let mut fp = sk::Paint::default();
        fp.anti_alias = true;
        fp.shader = sk::Pattern::new(snap.as_ref(), sk::SpreadMode::Pad, sk::FilterQuality::Nearest, 1.0, tf);
        pm.fill_path(&p, &fp, sk::FillRule::Winding, id, None);
        pm.stroke_path(&p, &pt, &stroke(w, sk::LineCap::Round), id, None);
    }
}

fn render_spotlights(pm: &mut sk::Pixmap, spots: &[&Ann]) {
    let (w, h) = (pm.width(), pm.height());
    let Some(mut mask) = sk::Mask::new(w, h) else { return };
    let mut pb = sk::PathBuilder::new();
    for s in spots {
        if let Some(r) = skr(s.rect()) {
            pb.push_rect(r);
        }
    }
    if let Some(p) = pb.finish() {
        mask.fill_path(&p, sk::FillRule::Winding, true, sk::Transform::identity());
    }
    mask.invert();
    let shade = spots[0].opacity.clamp(0.05, 0.95);
    let mut p = sk::Paint::default();
    p.set_color_rgba8(0, 0, 0, (shade * 255.0) as u8);
    if let Some(r) = sk::Rect::from_xywh(0.0, 0.0, w as f32, h as f32) {
        pm.fill_rect(r, &p, sk::Transform::identity(), Some(&mask));
    }
}

/// Render the base image with all annotations except those in `skip`.
pub fn render(base: &RgbaImage, anns: &[Ann], skip: &[usize]) -> RgbaImage {
    let mut pm = to_pixmap(base);
    let spots: Vec<&Ann> = anns
        .iter()
        .enumerate()
        .filter(|(i, a)| a.kind == Kind::Spotlight && !skip.contains(i))
        .map(|(_, a)| a)
        .collect();
    let mut spot_done = false;
    for (i, a) in anns.iter().enumerate() {
        if skip.contains(&i) {
            continue;
        }
        if a.kind == Kind::Spotlight {
            if !spot_done {
                render_spotlights(&mut pm, &spots);
                spot_done = true;
            }
            continue;
        }
        render_one(&mut pm, a);
    }
    from_pixmap(&pm)
}

pub fn crop(img: &RgbaImage, r: Rect) -> RgbaImage {
    let x0 = r.min.x.round().clamp(0.0, img.width() as f32) as u32;
    let y0 = r.min.y.round().clamp(0.0, img.height() as f32) as u32;
    let x1 = r.max.x.round().clamp(0.0, img.width() as f32) as u32;
    let y1 = r.max.y.round().clamp(0.0, img.height() as f32) as u32;
    image::imageops::crop_imm(img, x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)).to_image()
}

// ---------------------------------------------------------------- backdrop

#[derive(Clone, PartialEq, Debug)]
pub struct Backdrop {
    pub on: bool,
    pub preset: usize,
    pub padding: f32,
    pub radius: f32,
    pub shadow: f32,
}

impl Default for Backdrop {
    fn default() -> Self {
        Backdrop { on: false, preset: 0, padding: 64.0, radius: 12.0, shadow: 24.0 }
    }
}

pub const PRESETS: [([u8; 3], [u8; 3]); 10] = [
    ([255, 154, 158], [250, 208, 196]),
    ([161, 140, 209], [251, 194, 235]),
    ([132, 250, 176], [143, 211, 244]),
    ([102, 126, 234], [118, 75, 162]),
    ([246, 211, 101], [253, 160, 133]),
    ([67, 233, 123], [56, 249, 215]),
    ([48, 207, 208], [51, 8, 103]),
    ([30, 30, 36], [70, 70, 84]),
    ([238, 238, 242], [212, 214, 222]),
    ([255, 255, 255], [255, 255, 255]),
];

pub fn apply_backdrop(img: &RgbaImage, bd: &Backdrop) -> RgbaImage {
    if !bd.on {
        return img.clone();
    }
    let pad = bd.padding.max(0.0).round();
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let (w, h) = ((iw + pad * 2.0) as u32, (ih + pad * 2.0) as u32);
    let mut pm = sk::Pixmap::new(w, h).unwrap();
    let id = sk::Transform::identity();
    let (c1, c2) = PRESETS[bd.preset % PRESETS.len()];
    let mut p = sk::Paint::default();
    p.shader = sk::LinearGradient::new(
        sk::Point::from_xy(0.0, 0.0),
        sk::Point::from_xy(w as f32, h as f32),
        vec![
            sk::GradientStop::new(0.0, sk::Color::from_rgba8(c1[0], c1[1], c1[2], 255)),
            sk::GradientStop::new(1.0, sk::Color::from_rgba8(c2[0], c2[1], c2[2], 255)),
        ],
        sk::SpreadMode::Pad,
        id,
    )
    .unwrap_or(sk::Shader::SolidColor(sk::Color::WHITE));
    pm.fill_rect(sk::Rect::from_xywh(0.0, 0.0, w as f32, h as f32).unwrap(), &p, id, None);
    let rect = Rect::from_min_size(pos2(pad, pad), vec2(iw, ih));
    if bd.shadow > 0.5 {
        let mut sp = sk::Pixmap::new(w, h).unwrap();
        let off = (bd.shadow * 0.35).round();
        if let Some(path) = rounded_rect_path(rect.translate(vec2(0.0, off)), bd.radius) {
            let mut pp = sk::Paint::default();
            pp.set_color_rgba8(0, 0, 0, 110);
            pp.anti_alias = true;
            sp.fill_path(&path, &pp, sk::FillRule::Winding, id, None);
        }
        let rad = (bd.shadow / 3.0).max(1.0) as usize;
        let (sw, sh) = (w as usize, h as usize);
        box_blur(sp.data_mut(), sw, (0, 0, sw, sh), rad);
        pm.draw_pixmap(0, 0, sp.as_ref(), &sk::PixmapPaint::default(), id, None);
    }
    let src = to_pixmap(img);
    if let Some(path) = rounded_rect_path(rect, bd.radius) {
        let mut ip = sk::Paint::default();
        ip.anti_alias = true;
        ip.shader = sk::Pattern::new(src.as_ref(), sk::SpreadMode::Pad, sk::FilterQuality::Nearest, 1.0, sk::Transform::from_translate(pad, pad));
        pm.fill_path(&path, &ip, sk::FillRule::Winding, id, None);
    }
    from_pixmap(&pm)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(w, h, image::Rgba(c))
    }

    #[test]
    fn render_rect_draws_color() {
        let base = solid(100, 100, [255, 255, 255, 255]);
        let mut a = Ann::new(Kind::Rect, pos2(10.0, 10.0));
        a.b = pos2(90.0, 90.0);
        a.fill = true;
        a.color = Color32::from_rgb(0, 0, 255);
        let out = render(&base, &[a], &[]);
        assert_eq!(out.get_pixel(50, 50).0, [0, 0, 255, 255]);
        assert_eq!(out.get_pixel(2, 2).0, [255, 255, 255, 255]);
    }

    #[test]
    fn skip_excludes_annotation() {
        let base = solid(20, 20, [255, 255, 255, 255]);
        let mut a = Ann::new(Kind::Rect, pos2(0.0, 0.0));
        a.b = pos2(20.0, 20.0);
        a.fill = true;
        let out = render(&base, &[a], &[0]);
        assert_eq!(out.get_pixel(10, 10).0, [255, 255, 255, 255]);
    }

    #[test]
    fn smart_erase_removes_object_on_flat_bg() {
        let mut base = solid(50, 50, [200, 100, 50, 255]);
        for y in 20..30 {
            for x in 20..30 {
                base.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
        let mut a = Ann::new(Kind::Erase, pos2(18.0, 18.0));
        a.b = pos2(32.0, 32.0);
        let out = render(&base, &[a], &[]);
        assert_eq!(out.get_pixel(25, 25).0, [200, 100, 50, 255]);
    }

    #[test]
    fn pixelate_and_blur_change_pixels() {
        let mut base = solid(40, 40, [255, 255, 255, 255]);
        base.put_pixel(20, 20, image::Rgba([0, 0, 0, 255]));
        for k in [Kind::Blur, Kind::Pixelate] {
            let mut a = Ann::new(k, pos2(0.0, 0.0));
            a.b = pos2(40.0, 40.0);
            a.size = 6.0;
            let out = render(&base, &[a], &[]);
            assert_ne!(out.get_pixel(20, 20).0, [0, 0, 0, 255], "{k:?}");
        }
    }

    #[test]
    fn spotlight_dims_outside_only() {
        let base = solid(40, 40, [200, 200, 200, 255]);
        let mut a = Ann::new(Kind::Spotlight, pos2(10.0, 10.0));
        a.b = pos2(30.0, 30.0);
        a.opacity = 0.5;
        let out = render(&base, &[a], &[]);
        assert_eq!(out.get_pixel(20, 20).0, [200, 200, 200, 255]);
        assert!(out.get_pixel(2, 2).0[0] < 120);
    }

    #[test]
    fn backdrop_adds_padding() {
        let img = solid(30, 20, [0, 0, 0, 255]);
        let bd = Backdrop { on: true, padding: 10.0, ..Default::default() };
        let out = apply_backdrop(&img, &bd);
        assert_eq!((out.width(), out.height()), (50, 40));
        assert_eq!(out.get_pixel(25, 20).0, [0, 0, 0, 255]);
    }

    #[test]
    fn text_renders_some_pixels() {
        if font().is_none() {
            return;
        }
        let base = solid(200, 60, [255, 255, 255, 255]);
        let mut a = Ann::new(Kind::Text, pos2(5.0, 5.0));
        a.text = "Hello".into();
        a.size = 30.0;
        a.color = Color32::BLACK;
        let out = render(&base, &[a], &[]);
        assert!(out.pixels().any(|p| p.0[0] < 50));
        assert!(text_size("Hello", 30.0).x > 40.0);
    }

    #[test]
    fn hit_tests() {
        let mut a = Ann::new(Kind::Line, pos2(0.0, 0.0));
        a.b = pos2(100.0, 0.0);
        assert!(hit(&a, pos2(50.0, 3.0), 2.0));
        assert!(!hit(&a, pos2(50.0, 30.0), 2.0));
    }
}
