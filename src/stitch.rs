//! Scrolling-capture stitcher.
//!
//! Each frame is the same screen region after some scrolling. Rows are compared by a tolerant
//! signature (the row averaged into buckets), so a blinking text cursor, a hover glow or
//! anti-aliasing noise doesn't count as a change. Per pair of frames we find:
//! - rows that stayed put at the top (a sticky header) and bottom (a sticky footer, e.g. a chat's
//!   message box), which are never appended in the middle of the result;
//! - how far the content moved (dy), by matching sample rows and then verifying the whole overlap.
//!
//! Only rows that are new below what we already have are appended; the footer is added once at
//! the end.

use image::RgbaImage;

const BUCKETS: usize = 96;

/// Row signature: luminance averaged into BUCKETS columns (ignoring scrollbar-ish edges).
type Sig = [u8; BUCKETS];

fn signatures(img: &RgbaImage) -> Vec<Sig> {
    let w = img.width() as usize;
    let x0 = w * 3 / 100;
    let x1 = (w - w * 6 / 100).max(x0 + BUCKETS.min(w - x0));
    let span = (x1 - x0).max(1);
    let raw = img.as_raw();
    (0..img.height() as usize)
        .map(|y| {
            let mut sig = [0u8; BUCKETS];
            let row = &raw[y * w * 4..(y + 1) * w * 4];
            for (b, s) in sig.iter_mut().enumerate() {
                let a = x0 + span * b / BUCKETS;
                let e = (x0 + span * (b + 1) / BUCKETS).max(a + 1).min(w);
                let mut acc = 0u32;
                for x in a..e {
                    let p = &row[x * 4..x * 4 + 3];
                    acc += (p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8;
                }
                *s = (acc / (e - a) as u32) as u8;
            }
            sig
        })
        .collect()
}

/// Which signature columns take part in comparisons. Columns that don't change between two
/// frames (a fixed side panel, a toolbar, the scrollbar track) are left out, so a page that
/// scrolls next to something that doesn't can still be matched.
#[derive(Clone, Copy)]
struct Mask {
    on: [bool; BUCKETS],
    n: u32,
}

impl Mask {
    fn all() -> Mask {
        Mask { on: [true; BUCKETS], n: BUCKETS as u32 }
    }

    /// Columns that are (nearly) identical in every row of both frames are switched off.
    fn moving(prev: &[Sig], next: &[Sig]) -> Mask {
        let h = prev.len().min(next.len()).max(1);
        let mut on = [false; BUCKETS];
        for (b, o) in on.iter_mut().enumerate() {
            let changed = (0..h).filter(|&r| prev[r][b].abs_diff(next[r][b]) > 3).count();
            *o = changed * 100 > h; // more than 1% of rows differ
        }
        let n = on.iter().filter(|&&x| x).count() as u32;
        if n < 6 { Mask::all() } else { Mask { on, n } }
    }
}

/// Rows count as equal when their average difference is tiny: a caret or a few changed pixels
/// in one bucket don't break equality, a different line of text does.
fn same(m: &Mask, a: &Sig, b: &Sig) -> bool {
    let d: u32 = (0..BUCKETS).filter(|&i| m.on[i]).map(|i| a[i].abs_diff(b[i]) as u32).sum();
    d * 10 < 25 * m.n // mean diff < 2.5
}

/// A row with visible structure (not a flat background row that matches anything).
fn informative(m: &Mask, s: &Sig) -> bool {
    let (mn, mx) = (0..BUCKETS).filter(|&i| m.on[i]).fold((255u8, 0u8), |(a, b), i| (a.min(s[i]), b.max(s[i])));
    mx > mn && mx - mn > 12
}

/// Good evidence for matching: structured and different from at least one neighbour (the blank
/// inside of a chat bubble or a box repeats row after row and would match at any offset).
fn distinctive(m: &Mask, sigs: &[Sig], r: usize) -> bool {
    informative(m, &sigs[r])
        && ((r > 0 && !same(m, &sigs[r], &sigs[r - 1])) || (r + 1 < sigs.len() && !same(m, &sigs[r], &sigs[r + 1])))
}

fn all_same(a: &[Sig], b: &[Sig]) -> bool {
    let m = Mask::all();
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(&m, x, y))
}

/// Rows at the top / bottom that are the same in both frames.
fn static_edges(m: &Mask, prev: &[Sig], next: &[Sig]) -> (usize, usize) {
    let h = prev.len();
    let top = (0..h).take_while(|&r| same(m, &prev[r], &next[r])).count().min(h / 3);
    let bottom = (0..h).take_while(|&i| same(m, &prev[h - 1 - i], &next[h - 1 - i])).count().min(h / 2);
    (top, bottom)
}

/// Best offset with content moving up (next[r] == prev[r + dy]) within the scrolling band
/// [top, end), as (dy, score). Probes first, then the whole overlap is verified.
fn best_up(m: &Mask, prev: &[Sig], next: &[Sig], top: usize, end: usize) -> Option<(usize, f32)> {
    if end <= top + 8 {
        return None;
    }
    let band: Vec<usize> = (top..end).filter(|&r| distinctive(m, next, r)).collect();
    if band.len() < 3 {
        return None;
    }
    let step = (band.len() / 96).max(1);
    let probes: Vec<usize> = band.iter().copied().step_by(step).collect();
    // score every offset on the probe rows
    let mut scores: Vec<(usize, f32)> = vec![];
    for dy in 1..(end - top) {
        let (mut seen, mut hit) = (0, 0);
        for &r in &probes {
            if r + dy < end {
                seen += 1;
                if same(m, &prev[r + dy], &next[r]) {
                    hit += 1;
                }
            }
        }
        if seen >= 3 && seen * 4 >= probes.len() {
            scores.push((dy, hit as f32 / seen as f32));
        }
    }
    let &(dy, score) = scores.iter().max_by(|a, b| a.1.partial_cmp(&b.1).unwrap().then(b.0.cmp(&a.0)))?;
    // A wrong offset matches almost nothing on real content, so half the rows agreeing is enough
    // (a playing video or animation can spoil the rest) — but only if no other offset comes close
    // (repetitive lists would make the choice a guess).
    let runner_up = scores.iter().filter(|(d, _)| d.abs_diff(dy) > 2).map(|s| s.1).fold(0.0f32, f32::max);
    if score < 0.5 || runner_up > score * 0.75 {
        return None;
    }
    let (mut seen, mut hit) = (0, 0);
    for r in top..end - dy {
        if distinctive(m, next, r) {
            seen += 1;
            if same(m, &prev[r + dy], &next[r]) {
                hit += 1;
            }
        }
    }
    (seen >= 3 && hit * 2 >= seen).then(|| (dy, hit as f32 / seen as f32))
}

/// Little detail to go on, but nothing contradicts a move of `dy`: the rows that do have
/// structure mostly agree at that offset (or there are none at all, as in a blank area).
fn consistent(m: &Mask, prev: &[Sig], next: &[Sig], top: usize, end: usize, dy: usize) -> bool {
    if end <= top + dy + 4 {
        return false;
    }
    let (mut seen, mut hit) = (0, 0);
    for r in top..end - dy {
        if informative(m, &next[r]) || informative(m, &prev[r + dy]) {
            seen += 1;
            if same(m, &prev[r + dy], &next[r]) {
                hit += 1;
            }
        }
    }
    seen == 0 || hit * 10 >= seen * 8
}

/// How far content moved between frames: positive = moved up (scrolled down), negative = moved
/// down (scrolled up). None when no offset is convincing.
fn find_offset(m: &Mask, prev: &[Sig], next: &[Sig], top: usize, end: usize) -> Option<i64> {
    let up = best_up(m, prev, next, top, end);
    let down = best_up(m, next, prev, top, end);
    match (up, down) {
        (Some((a, sa)), Some((b, sb))) => Some(if sb > sa { -(b as i64) } else { a as i64 }),
        (Some((a, _)), None) => Some(a as i64),
        (None, Some((b, _))) => Some(-(b as i64)),
        (None, None) => None,
    }
}

/// For debugging recorded frames: static edges and the best offsets each way.
pub fn diagnose(prev: &RgbaImage, next: &RgbaImage) -> String {
    let (a, b) = (signatures(prev), signatures(next));
    let h = a.len();
    let m = Mask::moving(&a, &b);
    let (top, foot) = static_edges(&m, &a, &b);
    let inf = (top..h - foot).filter(|&r| distinctive(&m, &b, r)).count();
    let same_rows = (0..h).filter(|&r| same(&m, &a[r], &b[r])).count();
    // raw best scores without the acceptance rules
    let raw = |p: &[Sig], n: &[Sig]| {
        let mut best = (0usize, 0.0f32, 0usize);
        for dy in 1..(h - foot).saturating_sub(top) {
            let (mut seen, mut hit) = (0, 0);
            for r in top..h - foot - dy {
                if distinctive(&m, n, r) {
                    seen += 1;
                    if same(&m, &p[r + dy], &n[r]) {
                        hit += 1;
                    }
                }
            }
            if seen > 10 {
                let sc = hit as f32 / seen as f32;
                if sc > best.1 {
                    best = (dy, sc, seen);
                }
            }
        }
        best
    };
    format!(
        "moving_columns={} edges top={top} bottom={foot} distinctive={inf} identical_rows={same_rows}/{h} up={:?} down={:?} raw_up={:?} raw_down={:?}",
        m.n,
        best_up(&m, &a, &b, top, h - foot),
        best_up(&m, &b, &a, top, h - foot),
        raw(&a, &b),
        raw(&b, &a)
    )
}

#[derive(Debug, PartialEq)]
pub enum Push {
    Added(u32),
    Same,
    NoMatch,
    Full,
}

/// Builds a tall image from frames of a scrolling region. The direction is detected from the
/// first movement: scrolling up works as well as down (the image is built flipped and turned
/// back at the end). Frames that go back over content we already have are ignored.
pub struct Stitcher {
    pub out: Vec<u8>,
    pub width: u32,
    pub out_h: u32,
    pub max_h: u32,
    /// content moves down (user scrolls up): frames are flipped so the same logic applies
    flip: bool,
    first: RgbaImage,
    last: RgbaImage,
    last_sig: Vec<Sig>,
    /// rows of `last` up to here (exclusive) are already in `out`
    last_bottom: usize,
    started: bool,
    misses: u32,
    /// the last measured step (in the working orientation), used when a frame has too little
    /// detail to measure (e.g. blank page areas)
    last_dy: Option<usize>,
}

impl Stitcher {
    pub fn new(first: RgbaImage, max_h: u32) -> Self {
        let sig = signatures(&first);
        Stitcher {
            out: Vec::new(),
            width: first.width(),
            out_h: 0,
            max_h,
            flip: false,
            first: first.clone(),
            last: first,
            last_sig: sig,
            last_bottom: 0,
            started: false,
            misses: 0,
            last_dy: None,
        }
    }

    /// True once the scroll direction is known to be upwards.
    pub fn scrolling_up(&self) -> bool {
        self.flip
    }

    fn append_rows(&mut self, img: &RgbaImage, from: usize, to: usize) {
        if to > from {
            let w4 = self.width as usize * 4;
            self.out.extend_from_slice(&img.as_raw()[from * w4..to * w4]);
            self.out_h += (to - from) as u32;
        }
    }

    pub fn push(&mut self, mut frame: RgbaImage) -> Push {
        if frame.dimensions() != self.last.dimensions() {
            return Push::NoMatch;
        }
        if self.flip {
            image::imageops::flip_vertical_in_place(&mut frame);
        }
        let h = frame.height() as usize;
        let mut sig = signatures(&frame);
        if all_same(&sig, &self.last_sig) {
            return Push::Same;
        }
        let mut mask = Mask::moving(&self.last_sig, &sig);
        let (mut top, mut footer) = static_edges(&mask, &self.last_sig, &sig);
        let measured = find_offset(&mask, &self.last_sig, &sig, top, h - footer)
            .or_else(|| self.last_dy.filter(|&d| self.started && consistent(&mask, &self.last_sig, &sig, top, h - footer, d)).map(|d| d as i64));
        let Some(mut dy) = measured else {
            self.misses += 1;
            // the first frame may be stale (e.g. still showing a closing menu): start over from
            // a fresh one. Once stitching has started, unmatched frames are just skipped.
            if !self.started && self.misses >= 4 {
                self.misses = 0;
                self.first = frame.clone();
                self.last = frame;
                self.last_sig = sig;
            }
            return Push::NoMatch;
        };
        self.misses = 0;
        if dy < 0 {
            if self.started {
                return Push::Same; // going back over content we already have
            }
            // first movement is upwards: work on flipped frames from now on
            self.flip = true;
            image::imageops::flip_vertical_in_place(&mut self.first);
            image::imageops::flip_vertical_in_place(&mut self.last);
            image::imageops::flip_vertical_in_place(&mut frame);
            self.last_sig = signatures(&self.last);
            sig = signatures(&frame);
            mask = Mask::moving(&self.last_sig, &sig);
            (top, footer) = static_edges(&mask, &self.last_sig, &sig);
            dy = -dy;
        }
        let dy = dy as usize;
        self.last_dy = Some(dy);
        let end = h - footer;
        if !self.started {
            // first real scroll: everything above the footer of the first frame is content
            self.started = true;
            let first = self.first.clone();
            self.append_rows(&first, 0, end);
            self.last_bottom = end;
        }
        // the row of `last` where our content ends is now at `last_bottom - dy` in `frame`
        let from = self.last_bottom.saturating_sub(dy).max(top);
        let before = self.out_h;
        self.append_rows(&frame, from, end);
        self.last = frame;
        self.last_sig = sig;
        self.last_bottom = end;
        if self.out_h >= self.max_h { Push::Full } else { Push::Added(self.out_h - before) }
    }

    pub fn finish(mut self) -> RgbaImage {
        if !self.started {
            let mut f = self.first;
            if self.flip {
                image::imageops::flip_vertical_in_place(&mut f);
            }
            return f;
        }
        // the footer (and anything below our content) from the final frame
        let h = self.last.height() as usize;
        let last = std::mem::replace(&mut self.last, RgbaImage::new(1, 1));
        self.append_rows(&last, self.last_bottom, h);
        let mut img = RgbaImage::from_raw(self.width, self.out_h, self.out).unwrap();
        if self.flip {
            image::imageops::flip_vertical_in_place(&mut img);
        }
        img
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tall "document" with text-like rows: every row distinct, some blank gaps.
    fn tall(w: u32, h: u32) -> RgbaImage {
        let mut seed = 12345u32;
        let mut img = RgbaImage::from_pixel(w, h, image::Rgba([250, 250, 250, 255]));
        for y in 0..h {
            if y % 23 < 3 {
                continue; // blank line gap
            }
            for x in 0..w {
                seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
                if (seed >> 16) % 3 == 0 {
                    let v = ((seed >> 8) % 200) as u8;
                    img.put_pixel(x, y, image::Rgba([v, v / 2, (y % 251) as u8, 255]));
                }
            }
        }
        img
    }

    fn view(doc: &RgbaImage, top: u32, vh: u32) -> RgbaImage {
        image::imageops::crop_imm(doc, 0, top, doc.width(), vh).to_image()
    }

    /// A chat-like viewport: fixed header, scrolling content, fixed footer whose caret blinks.
    fn chat_view(doc: &RgbaImage, top: u32, header: &RgbaImage, footer: &RgbaImage, caret: bool) -> RgbaImage {
        let ch = 160;
        let mut v = RgbaImage::new(doc.width(), header.height() + ch + footer.height());
        image::imageops::replace(&mut v, header, 0, 0);
        image::imageops::replace(&mut v, &view(doc, top, ch), 0, header.height() as i64);
        let mut f = footer.clone();
        if caret {
            for y in 8..28 {
                for x in 30..32 {
                    f.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
                }
            }
        }
        image::imageops::replace(&mut v, &f, 0, (header.height() + ch) as i64);
        v
    }

    #[test]
    fn stitches_scrolled_frames() {
        let doc = tall(200, 500);
        let vh = 120;
        let mut s = Stitcher::new(view(&doc, 0, vh), 10_000);
        assert_eq!(s.push(view(&doc, 0, vh)), Push::Same);
        for top in [37, 80, 150, 220, 300, 380] {
            assert!(matches!(s.push(view(&doc, top, vh)), Push::Added(_)), "top {top}");
        }
        let out = s.finish();
        assert_eq!(out.height(), 500);
        assert_eq!(out.as_raw(), doc.as_raw());
    }

    #[test]
    fn chat_with_sticky_header_and_blinking_footer() {
        let doc = tall(240, 700);
        let header = RgbaImage::from_fn(240, 30, |x, _| image::Rgba([40, (x % 200) as u8, 90, 255]));
        let footer = RgbaImage::from_fn(240, 40, |x, y| {
            if y < 2 { image::Rgba([90, 90, 90, 255]) } else { image::Rgba([30, 30, 30 + (x % 3) as u8, 255]) }
        });
        let tops = [0u32, 45, 90, 140, 200, 260, 330, 400, 470, 540];
        let mut s = Stitcher::new(chat_view(&doc, 0, &header, &footer, false), 10_000);
        for (i, &t) in tops.iter().enumerate().skip(1) {
            let r = s.push(chat_view(&doc, t, &header, &footer, i % 2 == 1));
            assert!(matches!(r, Push::Added(_)), "top {t}: {r:?}");
        }
        let out = s.finish();
        // header once, the content from 0 to the last view's bottom, footer once
        let last_bottom = 540 + 160;
        assert_eq!(out.height(), 30 + last_bottom + 40, "no repeated footer");
        let content = image::imageops::crop_imm(&out, 0, 30, 240, last_bottom).to_image();
        assert_eq!(content.as_raw(), view(&doc, 0, last_bottom).as_raw());
        let tail = image::imageops::crop_imm(&out, 0, 30 + last_bottom, 240, 40).to_image();
        assert_eq!(tail.dimensions(), (240, 40));
    }

    #[test]
    fn tolerates_a_bad_frame() {
        let doc = tall(200, 500);
        let vh = 120;
        let junk = RgbaImage::from_fn(200, 120, |x, y| image::Rgba([(x * 3) as u8, (y * 7) as u8, 1, 255]));
        let mut s = Stitcher::new(view(&doc, 0, vh), 10_000);
        assert!(matches!(s.push(view(&doc, 40, vh)), Push::Added(_)));
        assert_eq!(s.push(junk), Push::NoMatch);
        // keeps comparing with the last good frame, so nothing is lost
        assert!(matches!(s.push(view(&doc, 100, vh)), Push::Added(_)));
        assert!(matches!(s.push(view(&doc, 170, vh)), Push::Added(_)));
        let out = s.finish();
        assert_eq!(out.as_raw(), view(&doc, 0, 290).as_raw());
    }

    #[test]
    fn rejects_unrelated_frame() {
        let a = tall(200, 120);
        let b = RgbaImage::from_fn(200, 120, |x, y| image::Rgba([(x * 3) as u8, (y * 7) as u8, 1, 255]));
        let mut s = Stitcher::new(a, 10_000);
        assert_eq!(s.push(b), Push::NoMatch);
    }

    #[test]
    fn chat_scrolled_up_from_the_bottom() {
        // start at the newest messages and scroll up through history
        let doc = tall(240, 700);
        let header = RgbaImage::from_fn(240, 30, |x, _| image::Rgba([40, (x % 200) as u8, 90, 255]));
        let footer = RgbaImage::from_fn(240, 40, |x, y| {
            if y < 2 { image::Rgba([90, 90, 90, 255]) } else { image::Rgba([30, 30, 30 + (x % 3) as u8, 255]) }
        });
        let tops = [540u32, 490, 430, 360, 300, 220, 150, 80, 20, 0];
        let mut s = Stitcher::new(chat_view(&doc, tops[0], &header, &footer, false), 10_000);
        for (i, &t) in tops.iter().enumerate().skip(1) {
            let r = s.push(chat_view(&doc, t, &header, &footer, i % 2 == 1));
            assert!(matches!(r, Push::Added(_)), "top {t}: {r:?}");
        }
        assert!(s.scrolling_up());
        let out = s.finish();
        // header, every content row from 0 down to where we started, footer — in reading order
        assert_eq!(out.height(), 30 + 700 + 40);
        let head = image::imageops::crop_imm(&out, 0, 0, 240, 30).to_image();
        assert_eq!(head.as_raw(), header.as_raw());
        let content = image::imageops::crop_imm(&out, 0, 30, 240, 700).to_image();
        assert_eq!(content.as_raw(), doc.as_raw(), "starting view must be kept");
    }

    #[test]
    fn back_and_forth_doesnt_lose_or_repeat() {
        let doc = tall(200, 500);
        let vh = 120;
        let mut s = Stitcher::new(view(&doc, 0, vh), 10_000);
        for (top, expect_added) in [(60, true), (120, true), (70, false), (20, false), (90, false), (180, true), (260, true)] {
            let r = s.push(view(&doc, top, vh));
            assert_eq!(matches!(r, Push::Added(_)), expect_added, "top {top}: {r:?}");
        }
        let out = s.finish();
        assert_eq!(out.as_raw(), view(&doc, 0, 380).as_raw());
    }

    #[test]
    fn tolerates_an_animated_block() {
        // a playing video covers part of the view and changes every frame
        let doc = tall(240, 600);
        let vh = 200u32;
        // the video sits at rows 170..230 of the page (it scrolls with it) and its picture
        // changes on every frame
        let frame = |top: u32, n: u32| {
            let mut v = view(&doc, top, vh);
            for dy in 170u32..230 {
                if dy < top || dy >= top + vh {
                    continue;
                }
                let y = dy - top;
                for x in 20..200 {
                    let k = (x * 7 + dy * 13 + n * 101) % 251;
                    v.put_pixel(x, y, image::Rgba([k as u8, (k * 3 % 256) as u8, 40, 255]));
                }
            }
            v
        };
        let mut s = Stitcher::new(frame(0, 0), 10_000);
        let mut added = 0;
        for (i, top) in [40u32, 90, 150, 210, 280, 350, 400].iter().enumerate() {
            if matches!(s.push(frame(*top, i as u32 + 1)), Push::Added(_)) {
                added += 1;
            }
        }
        assert_eq!(added, 7, "only {added} of 7 frames stitched");
        let out = s.finish();
        assert_eq!(out.height(), 600);
        // everything outside the video is exactly the page
        let top_part = image::imageops::crop_imm(&out, 0, 0, 240, 170).to_image();
        assert_eq!(top_part.as_raw(), view(&doc, 0, 170).as_raw());
        let bottom_part = image::imageops::crop_imm(&out, 0, 230, 240, 370).to_image();
        assert_eq!(bottom_part.as_raw(), view(&doc, 230, 370).as_raw());
    }

    #[test]
    fn page_next_to_a_fixed_side_panel() {
        // left 60%: a page that scrolls; right 40%: a panel that never moves
        let doc = tall(150, 600);
        let panel = tall(100, 160);
        let frame = |top: u32| {
            let mut v = RgbaImage::new(250, 160);
            image::imageops::replace(&mut v, &view(&doc, top, 160), 0, 0);
            image::imageops::replace(&mut v, &panel, 150, 0);
            v
        };
        let mut s = Stitcher::new(frame(0), 10_000);
        for top in [50u32, 110, 180, 260, 330, 400, 440] {
            let r = s.push(frame(top));
            assert!(matches!(r, Push::Added(_)), "top {top}: {r:?}");
        }
        let out = s.finish();
        assert_eq!(out.height(), 600);
        let left = image::imageops::crop_imm(&out, 0, 0, 150, 600).to_image();
        assert_eq!(left.as_raw(), doc.as_raw());
    }

    #[test]
    fn stops_at_max_height() {
        let doc = tall(200, 500);
        let mut s = Stitcher::new(view(&doc, 0, 120), 200);
        assert!(matches!(s.push(view(&doc, 50, 120)), Push::Added(_)));
        assert_eq!(s.push(view(&doc, 100, 120)), Push::Full);
    }
}
